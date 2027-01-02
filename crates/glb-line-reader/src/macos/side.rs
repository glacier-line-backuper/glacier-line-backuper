//! The small window in which LINE for Mac shows the albums and the notes of a chat.
//!
//! It is a window of its own, one for every chat, beside the one with the chats. LINE tells
//! where its rows are, and of most of them nothing else: what they say is read from pictures.
//! Every click goes to LINE's process alone, names this window, and is not made at all where the
//! window is not, or another one of LINE's lies over the place.

use super::behind::{frame_of, put_at};
use super::{
    AX_VALUE_SIZE, AXUIElementPerformAction, Cf, MacLine, NARROWEST, Pair, attribute, elements,
    pair_attribute, text_attribute, window_png, windows_on_screen,
};
use crate::line::shelf::{Block, CommentButton, Counted, Shelf, Tab, View};
use crate::ocr::{Recognizer as _, TextLine};
use crate::ui::{Frame, Role, Screen};
use crate::vlm::Picture;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What the button over the messages is called that opens the window.
const NOTES: [&str; 5] = ["記事本", "Notes", "Note", "ノート", "โน้ต"];

/// Where the button that saves an item can be, from the right and the upper edge of the window:
/// with a button for more beside it, and without.
const SAVE_FROM_RIGHT: [f64; 2] = [56.0, 22.0];
const SAVE_FROM_TOP: f64 = 60.0;

/// Whether the button at a place is an arrow down into a tray. The one that shares has the same
/// tray, and its arrow goes up.
fn is_save_button(picture: &Picture, at: (f64, f64), scale: f64) -> bool {
    /// As bright as the drawing of a button is, of 255.
    const BRIGHT: u32 = 190;
    let bright = |x: f64, y: f64| {
        let (left, top) = ((at.0 + x) * scale, (at.1 + y) * scale);
        let side = scale.round().max(1.0) as u32;
        let (mut sum, mut count) = (0, 0);
        for (dx, dy) in (0..side).flat_map(|dx| (0..side).map(move |dy| (dx, dy))) {
            let (x, y) = (left.round() as u32 + dx, top.round() as u32 + dy);
            if x < picture.width && y < picture.height {
                let [red, green, blue] = picture.dot(x, y);
                sum += u32::from(red) + u32::from(green) + u32::from(blue);
                count += 3;
            }
        }
        count > 0 && sum / count > BRIGHT
    };
    let among = |from: i32, to: i32, rows: std::ops::Range<i32>| {
        rows.flat_map(|y| (from..to).map(move |x| (x, y)))
            .filter(|(x, y)| bright(f64::from(*x), f64::from(*y)))
            .count()
    };
    // The head of the arrow, where it is for saving and where for sharing; both sides of the
    // tray; and nothing around the drawing, as it is over a bright photo.
    let (below, above) = (among(-4, 5, -3..1), among(-4, 5, -8..-4));
    let (left, right) = (among(-8, -5, 3..7), among(7, 10, 3..7));
    let around = among(-12, 12, -13..-10) + among(-12, 12, 9..12);
    (8..=20).contains(&below)
        && (3..=6).contains(&above)
        && (3..=8).contains(&left)
        && (3..=8).contains(&right)
        && around == 0
}

/// The window, as it stands.
pub struct Side {
    window: Cf,
    pub frame: Frame,
    number: i64,
}

impl MacLine {
    /// The window with the albums and notes, if one is open. A notice of LINE's is lower, the
    /// window with the chats is wider.
    pub fn side(&self) -> Option<Side> {
        let windows = attribute(self.app.0, "AXWindows")?;
        let on_screen = windows_on_screen();
        elements(&windows).into_iter().find_map(|window| {
            let size = pair_attribute(window.0, "AXSize", AX_VALUE_SIZE);
            if !(250.0..NARROWEST).contains(&size.a) || size.b < 320.0 {
                return None;
            }
            let frame = frame_of(window.0);
            let number = on_screen.iter().find(|one| {
                one.process == self.pid
                    && one.layer == 0
                    && (one.frame.x - frame.x).abs() < 1.5
                    && (one.frame.y - frame.y).abs() < 1.5
                    && (one.frame.width - frame.width).abs() < 1.5
            })?;
            Some(Side {
                number: number.number,
                window,
                frame,
            })
        })
    }

    /// Open it for the chat on screen. `false` where the chat has no button for it, as that of
    /// an official account. One that is open already is the user's, who may be writing in it.
    pub fn open_side(&mut self, title: &str) -> Result<bool> {
        if self.side().is_some() {
            bail!("a window with albums and notes is open in LINE already; close it first");
        }
        let root = self.read()?;
        let button = (root.walk().into_iter())
            .filter(|node| node.role == Role::Button && NOTES.contains(&node.text()))
            .map(|node| node.handle)
            .next();
        let Some(button) = button else {
            return Ok(false);
        };
        self.press(button)?;
        let begun = Instant::now();
        let side = loop {
            std::thread::sleep(Duration::from_millis(200));
            if let Some(side) = self.side()
                && !self.side_texts(&side).is_empty()
            {
                break side;
            }
            if begun.elapsed() > Duration::from_secs(12) {
                bail!("LINE did not open the window with the albums and notes");
            }
        };
        if !self.side_texts(&side).iter().any(|text| text == title) {
            self.close_side()?;
            bail!("LINE opened the albums and notes of another chat");
        }
        Ok(true)
    }

    /// What LINE tells of texts that are in the window and in no row.
    pub fn side_texts(&self, side: &Side) -> Vec<String> {
        children(&side.window)
            .iter()
            .filter(|part| text_attribute(part.0, "AXRole") == "AXStaticText")
            .map(|part| text_attribute(part.0, "AXValue"))
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// Where the list in the window is, and its rows, from the top down, those out of view too.
    pub fn side_rows(&self, side: &Side) -> Option<(Frame, Vec<Frame>)> {
        let list = (children(&side.window).into_iter())
            .find(|part| text_attribute(part.0, "AXRole") == "AXList")?;
        let rows = (children(&list).iter())
            .filter(|row| text_attribute(row.0, "AXRole") == "AXRow")
            .map(|row| frame_of(row.0))
            .collect();
        Some((frame_of(list.0), rows))
    }

    /// Click a place of the window, counted from its upper left corner.
    pub fn click_side(&self, x: f64, y: f64) -> Result<()> {
        let side = self.side().context("the window is not open any more")?;
        self.click_in(&side, x, y)
    }

    /// Turn the wheel over the window; negative: further down.
    pub fn turn_side(&self, pixels: i32) -> Result<()> {
        let side = self.side().context("the window is not open any more")?;
        let middle = Pair {
            a: side.frame.x + side.frame.width / 2.0,
            b: side.frame.y + side.frame.height / 2.0,
        };
        let window = (self.uppermost(middle)).filter(|window| window.number == side.number);
        let window = window.context("another window of LINE's lies over the list")?;
        self.turn_in(&window, middle, pixels)
    }

    /// A picture of the window alone, as a PNG.
    pub fn side_shown(&self) -> Result<Vec<u8>> {
        let side = self.side().context("the window is not open any more")?;
        window_png(side.number)
    }

    /// The window that shows an item of an album or a note, with what its title tells: the name
    /// of the album, which item it is, and of how many.
    pub fn item_shown(&self) -> Option<(Side, Counted)> {
        let windows = attribute(self.app.0, "AXWindows")?;
        let on_screen = windows_on_screen();
        elements(&windows).into_iter().find_map(|window| {
            let counted = Counted::told(&text_attribute(window.0, "AXTitle"))?;
            let frame = frame_of(window.0);
            let number = on_screen.iter().find(|one| {
                one.process == self.pid
                    && one.layer == 0
                    && (one.frame.x - frame.x).abs() < 1.5
                    && (one.frame.y - frame.y).abs() < 1.5
                    && (one.frame.width - frame.width).abs() < 1.5
            })?;
            let number = number.number;
            Some((
                Side {
                    window,
                    frame,
                    number,
                },
                counted,
            ))
        })
    }

    /// Click a place of that window, counted from its upper left corner.
    pub fn click_item(&self, x: f64, y: f64) -> Result<()> {
        let (side, _) = self
            .item_shown()
            .context("the item is not shown any more")?;
        self.click_in(&side, x, y)
    }

    fn click_in(&self, side: &Side, x: f64, y: f64) -> Result<()> {
        if x < 0.0 || y < 0.0 || x > side.frame.width || y > side.frame.height {
            bail!("that place is not in the window");
        }
        let at = Pair {
            a: side.frame.x + x,
            b: side.frame.y + y,
        };
        // (The panel to save a file takes a moment to go.)
        let mut window = None;
        for _ in 0..30 {
            window = self.uppermost(at);
            if window.as_ref().is_none_or(|one| one.number == side.number) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let window = window.context("the window is not where LINE says it is")?;
        if window.number != side.number {
            bail!(
                "another window of LINE's lies over the place, {:.0} by {:.0} on layer {}",
                window.frame.width,
                window.frame.height,
                window.layer
            );
        }
        self.post_click(&window, at, 1, false)
    }

    /// Have LINE save the item that is shown, as `name` in `folder`. The button for it has no
    /// name, and where it is in the window of an album, the one that shares is in that of a note:
    /// it is clicked only where a picture taken just now shows its drawing. `None` where none
    /// does, as over a white photo.
    pub fn save_item(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        self.dismiss_sheets();
        let (side, _) = self
            .item_shown()
            .context("the item is not shown any more")?;
        let picture = Picture::decode(&window_png(side.number)?)?;
        let scale = f64::from(picture.width) / side.frame.width.max(1.0);
        let places = SAVE_FROM_RIGHT.map(|right| (side.frame.width - right, SAVE_FROM_TOP));
        let Some((x, y)) = (places.into_iter()).find(|at| is_save_button(&picture, *at, scale))
        else {
            return Ok(None);
        };
        let front = self.others_stay_in_front()?;
        self.click_in(&side, x, y)?;
        let saved = self.save_through_panel_behind(folder, name);
        drop(front);
        if saved.is_err() {
            self.dismiss_sheets();
        }
        Ok(saved?.into_iter().next())
    }

    /// Show the next item, or the one before. `false` where LINE shows none.
    pub fn step_item(&self, forward: bool) -> Result<bool> {
        let (side, now) = self
            .item_shown()
            .context("the item is not shown any more")?;
        if now.at == if forward { now.of } else { 1 } {
            return Ok(false);
        }
        let (width, height) = (side.frame.width, side.frame.height);
        let x = if forward { width - 27.0 } else { 27.0 };
        for _ in 0..2 {
            self.click_in(&side, x, height / 2.0 - 1.0)?;
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(100));
                match self.item_shown() {
                    Some((_, then)) if then.at != now.at => return Ok(true),
                    _ => {}
                }
            }
        }
        Ok(false)
    }

    /// A picture of that window alone, as a PNG.
    pub fn item_picture(&self) -> Result<Vec<u8>> {
        let (side, _) = self
            .item_shown()
            .context("the item is not shown any more")?;
        window_png(side.number)
    }

    /// Close it by its own button.
    pub fn close_item(&self) -> Result<()> {
        let Some((side, _)) = self.item_shown() else {
            return Ok(());
        };
        let button = attribute(side.window.0, "AXCloseButton").context("no button to close it")?;
        let press = Cf::string("AXPress");
        // SAFETY: both objects are live.
        unsafe { AXUIElementPerformAction(button.0, press.0) };
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if self.item_shown().is_none() {
                return Ok(());
            }
        }
        bail!("the window of an item did not close")
    }

    /// Close it by its own button. Only for a window this program has opened.
    pub fn close_side(&self) -> Result<()> {
        let Some(side) = self.side() else {
            return Ok(());
        };
        let button = attribute(side.window.0, "AXCloseButton").context("no button to close it")?;
        let press = Cf::string("AXPress");
        // SAFETY: both objects are live.
        unsafe { AXUIElementPerformAction(button.0, press.0) };
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if self.side().is_none() {
                return Ok(());
            }
        }
        bail!("the window with the albums and notes did not close")
    }
}

fn children(of: &Cf) -> Vec<Cf> {
    attribute(of.0, "AXChildren")
        .map(|array| elements(&array))
        .unwrap_or_default()
}

/// What is known of the window while it is read.
#[derive(Default)]
pub(super) struct ShelfState {
    eyes: Option<crate::macocr::Vision>,
    picture: Option<Picture>,
    /// The list did not go any further.
    at_end: bool,
    /// The window was opened by this program.
    opened: bool,
}

/// Where the two tabs are, and the line under the one that is shown.
const TAB: [(f64, f64); 2] = [(81.0, 86.0), (245.0, 86.0)];
const LINE_UNDER_TAB: f64 = 102.0;
/// The button to add something lies over the list, its left and upper edge from the right and
/// the lower edge of the window.
const OVER_LIST: f64 = 84.0;
/// Between these the notes stand.
const LEFT: f64 = 17.0;
const RIGHT: f64 = 310.0;
/// A photo is higher than the card of a link.
const LEAST_PHOTO: f64 = 120.0;

/// Dots of a picture, counted in the points of the window.
struct Seen<'a> {
    picture: &'a Picture,
    scale: f64,
}

impl Seen<'_> {
    fn at(&self, x: f64, y: f64) -> [i32; 3] {
        let place = |at: f64, most: u32| ((at * self.scale) as u32).min(most.saturating_sub(1));
        let (x, y) = (place(x, self.picture.width), place(y, self.picture.height));
        self.picture.dot(x, y).map(i32::from)
    }

    fn far(a: [i32; 3], b: [i32; 3]) -> i32 {
        (0..3).map(|at| (a[at] - b[at]).abs()).max().unwrap_or(0)
    }

    /// Which tab is shown, by the line under it.
    fn tab(&self) -> Option<Tab> {
        let [albums, notes] = TAB.map(|(x, _)| {
            // (Left and right of it there is none.)
            Self::far(
                self.at(x, LINE_UNDER_TAB),
                self.at(163.0, LINE_UNDER_TAB - 8.0),
            ) > 60
        });
        match (albums, notes) {
            (true, false) => Some(Tab::Albums),
            (false, true) => Some(Tab::Notes),
            _ => None,
        }
    }

    /// The photos and the cards of links between two heights: what fills the whole width.
    fn blocks(&self, top: f64, bottom: f64) -> Vec<Block> {
        let ground = self.at(6.0, (top + bottom) / 2.0);
        let filled = |y: f64| {
            let all = (LEFT as i32..RIGHT as i32).step_by(3);
            let on = (all.clone()).filter(|x| Self::far(self.at(f64::from(*x), y), ground) > 4);
            on.count() * 10 > all.count() * 9
        };
        let (mut blocks, mut open) = (Vec::new(), None::<f64>);
        let mut y = top;
        while y <= bottom {
            let on = y < bottom && filled(y);
            match open {
                None if on => open = Some(y),
                Some(from) if !on => {
                    open = None;
                    if y - from > 12.0 {
                        let frame = Frame {
                            x: LEFT,
                            y: from,
                            width: RIGHT - LEFT,
                            height: y - from,
                        };
                        blocks.push(Block {
                            frame,
                            photos: !self.is_card(frame),
                        });
                    }
                }
                _ => {}
            }
            y += 1.0;
        }
        blocks
    }

    /// The fields to write a comment, by the green button at their right.
    fn fields(&self, top: f64, bottom: f64) -> Vec<Frame> {
        let green = |x: f64, y: f64| {
            let [red, green, blue] = self.at(x, y);
            green > red + 30 && green > blue + 20
        };
        let (mut fields, mut open) = (Vec::new(), None::<f64>);
        let mut y = top;
        while y <= bottom {
            // (The round button over the list is not as wide for long.)
            let on = y < bottom && [264.0, 307.0].into_iter().all(|x| green(x, y));
            match open {
                None if on => open = Some(y),
                Some(from) if !on => {
                    open = None;
                    if (26.0..60.0).contains(&(y - from)) {
                        fields.push(Frame {
                            x: LEFT,
                            y: from,
                            width: RIGHT - LEFT,
                            height: y - from,
                        });
                    }
                }
                _ => {}
            }
            y += 1.0;
        }
        fields
    }

    /// Whether it is the card of a link: lower than a photo, or of one colour along its lower
    /// and its right edge. A click on one would open a browser.
    fn is_card(&self, frame: Frame) -> bool {
        let paper = self.at(frame.x + frame.width - 6.0, frame.bottom() - 6.0);
        let plain = |mut dots: Box<dyn Iterator<Item = (f64, f64)>>| {
            dots.all(|(x, y)| Self::far(self.at(x, y), paper) < 3)
        };
        let below =
            (0..40).map(move |n| (frame.x + 6.0 + f64::from(n) * 7.0, frame.bottom() - 6.0));
        let beside = (1..20).map(move |n| {
            let y = frame.y + frame.height * f64::from(n) / 20.0;
            (frame.x + frame.width - 6.0, y)
        });
        frame.height < LEAST_PHOTO || (plain(Box::new(below)) && plain(Box::new(beside)))
    }

    /// The button for the comments in the row of buttons at this height, if a number stands
    /// beside it. The row is a face, perhaps with a number, the comments, and the button that
    /// shares: where these are not three, nothing is told.
    fn comments(&self, middle: f64) -> Option<CommentButton> {
        let ground = self.at(6.0, middle);
        let on = |x: f64, y: f64| Self::far(self.at(x, y), ground) > 50;
        // Drawings and digits, each from where to where, and how high.
        let mut parts: Vec<(f64, f64, f64)> = Vec::new();
        let (mut x, mut free) = (12.0, 99.0);
        while x < 220.0 {
            let rows: Vec<f64> = (-22..=22)
                .map(|half| f64::from(half) / 2.0)
                .filter(|y| on(x, middle + y))
                .collect();
            if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
                match parts.last_mut().filter(|_| free < 3.0) {
                    Some(part) => {
                        part.1 = x;
                        part.2 = part.2.max(last - first);
                    }
                    None => parts.push((x, x, last - first)),
                }
                free = 0.0;
            } else {
                free += 0.5;
            }
            x += 0.5;
        }
        let drawn = |part: &(f64, f64, f64)| part.1 - part.0 > 11.0 && part.2 > 11.5;
        let drawings: Vec<usize> = (0..parts.len()).filter(|at| drawn(&parts[*at])).collect();
        let [_, comments, shares] = drawings[..] else {
            return None;
        };
        if shares - comments < 2 {
            return None;
        }
        let (from, to) = (parts[comments].1 + 1.0, parts[shares].0 - 1.0);
        let mut count: u64 = 0xcbf2_9ce4_8422_2325;
        for (x, y) in (0..((to - from) * 2.0) as i32).flat_map(|x| (-14..14).map(move |y| (x, y))) {
            let dot = on(from + f64::from(x) / 2.0, middle + f64::from(y) / 2.0);
            count = (count ^ u64::from(dot)).wrapping_mul(0x0100_0000_01b3);
        }
        Some(CommentButton {
            x: (parts[comments].0 + parts[comments].1) / 2.0,
            y: middle,
            count,
        })
    }
}

/// Whether two pictures are the same but for the cursor that blinks in a field.
fn is_still(a: &Picture, b: &Picture) -> bool {
    const OF_A_CURSOR: usize = 900;
    a.pixels.len() == b.pixels.len()
        && (a.pixels.iter().zip(&b.pixels))
            .filter(|(a, b)| a != b)
            .take(OF_A_CURSOR)
            .count()
            < OF_A_CURSOR
}

/// How many dots further up the same rows of dots stand in a second picture. `None` if they do
/// not agree.
fn went_up(before: &Picture, after: &Picture, rows: std::ops::Range<u32>, to: u32) -> Option<i64> {
    use std::collections::HashMap;
    use std::hash::{Hash as _, Hasher as _};
    let told = |picture: &Picture| -> Vec<u64> {
        rows.clone()
            .map(|y| {
                let from = (y as usize * picture.width as usize) * 3;
                let row = &picture.pixels[from + 24..from + to as usize * 3];
                if row.as_chunks::<3>().0.iter().all(|dot| dot == &row[..3]) {
                    return 0;
                }
                let mut sum = std::collections::hash_map::DefaultHasher::new();
                row.hash(&mut sum);
                sum.finish()
            })
            .collect()
    };
    let (before, after) = (told(before), told(after));
    let mut places: HashMap<u64, Vec<i64>> = HashMap::new();
    for (at, row) in before.iter().enumerate().filter(|(_, row)| **row != 0) {
        places.entry(*row).or_default().push(at as i64);
    }
    let mut ways: HashMap<i64, usize> = HashMap::new();
    for (at, row) in after.iter().enumerate() {
        // (Rows that are there many times tell nothing.)
        for from in places
            .get(row)
            .filter(|all| all.len() < 4)
            .into_iter()
            .flatten()
        {
            *ways.entry(from - at as i64).or_default() += 1;
        }
    }
    let (way, times) = ways.into_iter().max_by_key(|(_, times)| *times)?;
    (times >= 16).then_some(way)
}

impl MacLine {
    /// Put a window LINE has opened where its own lies while it is read unseen.
    fn beside(&self, side: &Side) {
        if let Some(to) = self.place_aside() {
            put_at(side.window.0, to);
        }
    }

    fn side_picture(&self) -> Result<(Side, Picture)> {
        let side = self.side().context("the window is not open any more")?;
        let picture = Picture::decode(&window_png(side.number)?)?;
        Ok((side, picture))
    }

    /// The picture once nothing moves in it any more.
    fn side_at_rest(&self) -> Result<(Side, Picture)> {
        let mut last = self.side_picture()?;
        for _ in 0..24 {
            std::thread::sleep(Duration::from_millis(160));
            let now = self.side_picture()?;
            if is_still(&now.1, &last.1) {
                return Ok(now);
            }
            last = now;
        }
        Ok(last)
    }

    fn is_tab(&self, tab: Tab) -> Result<bool> {
        let (side, picture) = self.side_picture()?;
        let scale = f64::from(picture.width) / side.frame.width.max(1.0);
        let picture = &picture;
        Ok(Seen { picture, scale }.tab() == Some(tab))
    }
}

impl Shelf for MacLine {
    fn open(&mut self, title: &str) -> Result<bool> {
        self.shelf = ShelfState::default();
        let front = self.others_stay_in_front()?;
        let opened = self.open_side(title)?;
        if let Some(side) = self.side().filter(|_| opened) {
            self.beside(&side);
        }
        self.shelf.opened = opened;
        drop(front);
        Ok(opened)
    }

    fn close(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.shelf.opened) {
            return Ok(());
        }
        self.dismiss_sheets();
        self.close_item()?;
        self.close_side()
    }

    fn show(&mut self, tab: Tab) -> Result<()> {
        let (x, y) = TAB[usize::from(tab == Tab::Notes)];
        for _ in 0..3 {
            self.click_side(x, y)?;
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(250));
                if self.is_tab(tab)? {
                    // The list comes a little later.
                    self.side_at_rest()?;
                    std::thread::sleep(Duration::from_millis(900));
                    self.side_at_rest()?;
                    self.shelf.picture = None;
                    self.shelf.at_end = false;
                    return Ok(());
                }
            }
        }
        bail!("LINE did not show the albums and notes of a chat")
    }

    fn albums(&mut self) -> Result<(Frame, Vec<Frame>)> {
        // On the other tab a click where photos are expected may open a link.
        if !self.is_tab(Tab::Albums)? {
            bail!("LINE shows the albums no more");
        }
        let begun = Instant::now();
        loop {
            let side = self.side().context("the window is not open any more")?;
            let told = self.side_rows(&side).filter(|(_, rows)| !rows.is_empty());
            if let Some((list, rows)) = told {
                let own = |frame: Frame| Frame {
                    x: frame.x - side.frame.x,
                    y: frame.y - side.frame.y,
                    ..frame
                };
                let rows = (rows.into_iter().map(own))
                    .filter(|row| row.height > 1.0)
                    .collect();
                return Ok((own(list), rows));
            }
            if begun.elapsed() > Duration::from_secs(10) {
                bail!("LINE tells nothing of the albums of a chat");
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn look(&mut self) -> Result<View> {
        let (side, picture) = self.side_at_rest()?;
        let scale = f64::from(picture.width) / side.frame.width.max(1.0);
        let seen = Seen {
            picture: &picture,
            scale,
        };
        if seen.tab() != Some(Tab::Notes) {
            bail!("LINE shows the notes no more");
        }
        let (width, height) = (side.frame.width, side.frame.height);
        let top = LINE_UNDER_TAB + 4.0;
        let bottom = height - if self.shelf.at_end { 6.0 } else { OVER_LIST };
        let blocks = seen.blocks(top, height - 4.0);
        let fields = seen.fields(top, height - 4.0);
        let field = children(&side.window)
            .into_iter()
            .find(|part| text_attribute(part.0, "AXRole") == "AXTextField")
            .map(|field| frame_of(field.0))
            .map(|field| (field.y - side.frame.y, field.bottom() - side.frame.y));
        if self.shelf.eyes.is_none() {
            self.shelf.eyes = Some(crate::macocr::Vision::new("chi_tra+eng+jpn")?);
        }
        let eyes = self.shelf.eyes.as_mut().expect("made just now");
        let png = crate::vlm::encode(&picture.pixels, picture.width, picture.height)?;
        let lines = (eyes.lines(&png)?.into_iter())
            .map(|line| TextLine {
                text: line.text,
                frame: Frame {
                    x: line.frame.x / scale,
                    y: line.frame.y / scale,
                    width: line.frame.width / scale,
                    height: line.frame.height / scale,
                },
            })
            .filter(|line| {
                let middle = line.frame.y + line.frame.height / 2.0;
                // (The field that searches, and what lies under the button to add a note.)
                let searches = field.is_some_and(|(from, to)| middle > from && middle < to);
                let under = line.frame.x + line.frame.width > width - OVER_LIST
                    && middle > height - OVER_LIST;
                !searches && !under
            })
            .collect();
        self.shelf.picture = Some(picture);
        Ok(View {
            top,
            bottom,
            lines,
            blocks,
            fields,
        })
    }

    fn turn(&mut self, down: f64) -> Result<Option<f64>> {
        let (side, before) = self.side_at_rest()?;
        let scale = f64::from(before.width) / side.frame.width.max(1.0);
        // (LINE goes a little further than it is told.)
        self.turn_side(-(down * 0.85).round() as i32)?;
        std::thread::sleep(Duration::from_millis(350));
        let (_, after) = self.side_at_rest()?;
        self.shelf.picture = None;
        let dots = |at: f64| (at * scale) as u32;
        let rows = dots(LINE_UNDER_TAB + 4.0)..dots(side.frame.height - 4.0);
        // (Not as far as the button that lies over the list.)
        let moved = if is_still(&before, &after) {
            Some(0)
        } else {
            went_up(
                &before,
                &after,
                rows,
                dots(side.frame.width - OVER_LIST - 4.0),
            )
        };
        self.shelf.at_end = moved == Some(0);
        Ok(moved.map(|moved| moved as f64 / scale))
    }

    fn click(&mut self, x: f64, y: f64) -> Result<()> {
        let front = self.others_stay_in_front()?;
        self.click_side(x, y)?;
        std::thread::sleep(Duration::from_millis(250));
        drop(front);
        Ok(())
    }

    fn comments_at(&mut self, date: f64) -> Option<CommentButton> {
        /// So far over the upper edge of the date the middle of the buttons is.
        const OVER_DATE: f64 = 18.0;
        let side = self.side()?;
        let picture = self.shelf.picture.as_ref()?;
        let scale = f64::from(picture.width) / side.frame.width.max(1.0);
        Seen { picture, scale }.comments(date - OVER_DATE)
    }

    fn item(&mut self) -> Option<Counted> {
        let (side, item) = self.item_shown()?;
        self.beside(&side);
        Some(item)
    }

    fn step(&mut self, forward: bool) -> Result<bool> {
        self.step_item(forward)
    }

    fn save(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        // (A photo that was not fetched yet has no buttons for a moment.)
        for _ in 0..4 {
            if let Some(saved) = self.save_item(folder, name)? {
                return Ok(Some(saved));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(None)
    }

    fn close_item(&mut self) -> Result<()> {
        MacLine::close_item(self)
    }

    fn opens_comments(&self) -> bool {
        // In front the user's keys would go into the field to write one.
        self.behind.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: [u8; 3] = [45, 46, 48];

    fn paper(width: u32, height: u32) -> Picture {
        Picture {
            width,
            height,
            pixels: GROUND.repeat((width * height) as usize),
        }
    }

    fn fill(picture: &mut Picture, x: u32, y: u32, width: u32, height: u32, with: [u8; 3]) {
        for (x, y) in (y..y + height).flat_map(|y| (x..x + width).map(move |x| (x, y))) {
            let at = ((y * picture.width + x) * 3) as usize;
            picture.pixels[at..at + 3].copy_from_slice(&with);
        }
    }

    /// The drawings of LINE's buttons, 26 points each way.
    const SAVES: [&str; 16] = [
        ".............#............",
        ".............#............",
        ".............#............",
        ".............#............",
        ".............#............",
        "..........#..#...#........",
        "...........#.#..#.........",
        "............####..........",
        ".............##...........",
        "..........................",
        "..........................",
        "......#..............#....",
        "......#..............#....",
        "......#..............#....",
        "......#..............#....",
        ".......##############.....",
    ];
    const SHARES: [&str; 15] = [
        ".............##...........",
        "............####..........",
        "...........#.#.##.........",
        "..........#..#............",
        ".............#............",
        ".............#............",
        ".............#............",
        "......#......#......#.....",
        "......#......#......#.....",
        "......#......#......#.....",
        "......#.............#.....",
        "......#.............#.....",
        "......#.............#.....",
        "......#.............#.....",
        "......##............#.....",
    ];

    fn draw(picture: &mut Picture, rows: &[&str], middle: (u32, u32)) {
        for (y, row) in (0..).zip(rows) {
            for (x, _) in (0..).zip(row.chars()).filter(|(_, dot)| *dot == '#') {
                let at = (middle.0 + x - 13, middle.1 + y - 8);
                fill(picture, at.0 * 2, at.1 * 2, 2, 2, [255; 3]);
            }
        }
    }

    #[test]
    fn the_button_that_shares_is_never_taken_for_the_one_that_saves() {
        // In an album the one that saves is where in a note the one that shares is.
        let mut of_album = paper(1280, 200);
        draw(&mut of_album, &SHARES, (552, 60));
        draw(&mut of_album, &SAVES, (584, 60));
        let mut of_note = paper(1280, 200);
        draw(&mut of_note, &SHARES, (584, 60));
        draw(&mut of_note, &SAVES, (618, 60));
        let told = |picture: &Picture| {
            SAVE_FROM_RIGHT.map(|right| is_save_button(picture, (640.0 - right, 60.0), 2.0))
        };
        assert_eq!(told(&of_album), [true, false]);
        assert_eq!(told(&of_note), [false, true]);
        assert_eq!(told(&paper(1280, 200)), [false, false]);
        // Over a white photo nothing is certain.
        let mut white = paper(1280, 200);
        fill(&mut white, 0, 0, 1280, 200, [250; 3]);
        draw(&mut white, &SAVES, (584, 60));
        assert_eq!(told(&white), [false, false]);
    }

    #[test]
    fn a_photo_is_told_from_the_card_of_a_link() {
        let mut picture = paper(654, 1286);
        // A card with a small picture at its left.
        fill(&mut picture, 32, 300, 590, 186, [56; 3]);
        fill(&mut picture, 32, 300, 186, 186, [200, 90, 30]);
        // A large card: a picture, and the address below it.
        fill(&mut picture, 32, 520, 590, 300, [56; 3]);
        fill(&mut picture, 32, 520, 480, 200, [20, 90, 130]);
        // Two photos beside each other.
        fill(&mut picture, 32, 880, 290, 300, [200, 90, 30]);
        for y in 880..1180 {
            fill(&mut picture, 326, y, 296, 1, [(y % 200) as u8, 90, 130]);
        }
        let seen = Seen {
            picture: &picture,
            scale: 2.0,
        };
        let told: Vec<(f64, bool)> = (seen.blocks(106.0, 640.0).iter())
            .map(|block| (block.frame.y, block.photos))
            .collect();
        assert_eq!(told, [(150.0, false), (260.0, false), (440.0, true)]);
    }

    #[test]
    fn the_field_to_write_a_comment_is_told_by_its_button() {
        let mut picture = paper(654, 1286);
        fill(&mut picture, 522, 552, 100, 76, [67, 141, 84]);
        // The round button over the list.
        for y in 0..96u32 {
            let half = (48.0f64.powi(2) - (f64::from(y) - 48.0).powi(2)).sqrt() as u32;
            fill(
                &mut picture,
                568 - half,
                1152 + y,
                2 * half,
                1,
                [6, 185, 65],
            );
        }
        let seen = Seen {
            picture: &picture,
            scale: 2.0,
        };
        let told: Vec<(f64, f64)> = (seen.fields(106.0, 640.0).iter())
            .map(|field| (field.y, field.height))
            .collect();
        assert_eq!(told, [(276.0, 38.0)]);
    }

    #[test]
    fn comments_are_opened_only_where_a_number_stands_beside_them() {
        let row = |likes: bool, comments: bool| {
            let mut picture = paper(654, 200);
            let mut x = 38;
            for number in [likes, comments, false] {
                fill(&mut picture, x, 84, 32, 32, [230; 3]);
                fill(&mut picture, x + 6, 90, 20, 20, GROUND);
                x += 54;
                if number {
                    fill(&mut picture, x - 12, 90, 8, 20, [230; 3]);
                    x += 24;
                }
            }
            let seen = Seen {
                picture: &picture,
                scale: 2.0,
            };
            seen.comments(50.0).map(|button| button.x.round())
        };
        assert_eq!(row(false, false), None);
        assert_eq!(row(true, false), None);
        assert_eq!(row(false, true), Some(54.0));
        assert_eq!(row(true, true), Some(66.0));
    }

    #[test]
    fn how_far_a_list_went_is_told_by_its_dots() {
        let page = |from: u32| {
            let mut picture = paper(400, 600);
            for y in 0..600 {
                let line = y + from;
                if line % 40 < 20 {
                    let shade = (line.wrapping_mul(2_654_435_761) >> 24) as u8;
                    fill(
                        &mut picture,
                        20 + line % 40,
                        y,
                        100 + line % 97,
                        1,
                        [shade | 64, 200, 7],
                    );
                }
            }
            picture
        };
        assert_eq!(went_up(&page(0), &page(222), 50..590, 380), Some(222));
        assert_eq!(went_up(&page(222), &page(0), 50..590, 380), Some(-222));
        // Nothing of the one is in the other.
        assert_eq!(went_up(&page(0), &page(5000), 50..590, 380), None);
        assert_eq!(
            went_up(&paper(400, 600), &paper(400, 600), 50..590, 380),
            None
        );
    }
}
