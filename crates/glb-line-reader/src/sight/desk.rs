//! The chat of LINE's window on a computer, as a picture of the window shows it.
//!
//! The window has the list of chats at its left and the open chat at its right, with a line
//! between them; the chat has the title over it and the field a message is written in under
//! it, each behind a line of its own. Those lines are found in the picture, and what lies
//! between them is taken apart like the screen of a phone, by another set of lengths.

use super::{Colour, Glass, Measures, Metrics, Rect, commonest, near, pixel};
use crate::ui::Frame;
use crate::vlm::Picture;
use anyhow::{Context, Result};
use chrono::NaiveDate;
use std::path::PathBuf;

/// Where the open chat is in a picture of LINE's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Desk {
    /// The first column of the chat, right of the line between it and the list of chats.
    pub left: usize,
    /// The row of the line under the title of the window, which the header of the chat
    /// hangs under.
    pub line: usize,
    /// The row of the line over the field a message is written in: where the list ends.
    pub bottom: usize,
}

impl Desk {
    /// Find the chat in a picture of the window. `None` where the window shows none.
    pub fn of(picture: &Picture) -> Option<Self> {
        let (w, h) = (picture.width as usize, picture.height as usize);
        if w < 300 || h < 300 {
            return None;
        }
        // The colour of LINE's own parts: what the foot of the window is filled with.
        let own = commonest(
            picture,
            Rect {
                x0: w / 2,
                y0: h - 30,
                x1: w,
                y1: h - 4,
            },
        );
        let is_own = |x: usize, y: usize| near(pixel(picture, x, y), own, 2);
        // The line between the list of chats and the chat: one colour from top to bottom
        // beside the field a message is written in, with LINE's own colour right of it.
        let rows = h - 40..h - 8;
        let left = (w * 8 / 100..w * 6 / 10).rev().find(|x| {
            let line = pixel(picture, *x, h - 40);
            !near(line, own, 4)
                && rows.clone().all(|y| pixel(picture, *x, y) == line)
                && rows.clone().filter(|y| is_own(x + 2, *y)).count() * 2 > rows.len()
        })? + 1;
        let (x0, x1) = (left + 4, w - 4);
        if x1 <= x0 + 100 {
            return None;
        }
        // A line across the chat: a row of one colour that is not LINE's own.
        let across = |y: usize| -> Option<Colour> {
            let line = pixel(picture, x0, y);
            (!near(line, own, 4) && (x0..x1).all(|x| pixel(picture, x, y) == line)).then_some(line)
        };
        let mostly_own =
            |y: usize| (x0..x1).filter(|x| is_own(*x, y)).count() * 100 >= (x1 - x0) * 95;
        let bottom = (h / 2..h - 20)
            .rev()
            .find(|y| across(*y).is_some() && mostly_own(y + 1) && mostly_own(y + 3))?;
        // A message being answered stands in a bar of LINE's own colour over that line, with
        // a line of its own over it: the list ends there, and the bar is no part of it.
        let own_share = |y: usize| (x0..x1).filter(|x| is_own(*x, y)).count() * 100 / (x1 - x0);
        let bar = (bottom.saturating_sub(h / 6)..bottom)
            .rev()
            .take_while(|y| own_share(*y) >= 60)
            .count();
        let bottom = if bar >= 16 && across(bottom - bar - 1).is_some() {
            bottom - bar - 1
        } else {
            bottom
        };
        let line = (8..h / 3).find(|y| across(*y).is_some() && mostly_own(y + 2))?;
        (line + 100 < bottom).then_some(Self { left, line, bottom })
    }

    /// The chat alone: the picture without what is left of it.
    pub fn cut(&self, picture: &Picture) -> Picture {
        let (w, h) = (picture.width as usize, picture.height as usize);
        let left = self.left.min(w);
        let mut pixels = Vec::with_capacity((w - left) * h * 3);
        for y in 0..h {
            pixels.extend_from_slice(&picture.pixels[(y * w + left) * 3..(y + 1) * w * 3]);
        }
        Picture {
            width: (w - left) as u32,
            height: picture.height,
            pixels,
        }
    }
}

/// What the pictures of a [`Replay`] are of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// The screen of a phone.
    Phone(Metrics),
    /// LINE's window on a computer, drawn this much larger than at 100 %.
    Desk(f64),
}

impl Kind {
    /// As it is written: `desk` or `desk:1.25` (how much larger than at 100 % the window is
    /// drawn), or `phone:420:128` (dots to the inch, and the height of the bar at the top).
    pub fn told(kind: &str) -> Result<Self> {
        let mut parts = kind.trim().split(':');
        let number = |part: Option<&str>, or: f64| -> Result<f64> {
            Ok(match part {
                Some(part) => part.trim().parse()?,
                None => or,
            })
        };
        match parts.next() {
            Some("desk") => Ok(Self::Desk(number(parts.next(), 1.0)?)),
            Some("phone") => Ok(Self::Phone(Metrics {
                density: number(parts.next(), 420.0)?,
                status_bar: number(parts.next(), 63.0)? as usize,
            })),
            _ => anyhow::bail!("pictures are of `desk` or of `phone`, not of `{kind}`"),
        }
    }
}

/// Pictures kept in files, shown one after another as if they were being taken: each move
/// of the list towards what is older brings the next. For reading again what was seen
/// before, and for measuring the reading on pictures whose chat is known.
pub struct Replay {
    files: Vec<PathBuf>,
    at: usize,
    kind: Kind,
    today: NaiveDate,
    desk: Option<Desk>,
    shows: bool,
    /// Whether the pictures are every look of one reading, in the order they were taken.
    taken: bool,
}

impl Replay {
    /// The pictures in the order the list was moved through them, the newest end first.
    pub fn new(files: Vec<PathBuf>, kind: Kind, today: NaiveDate) -> Self {
        Self {
            files,
            at: 0,
            kind,
            today,
            desk: None,
            shows: true,
            taken: false,
        }
    }

    /// The pictures are every look one reading took, in the order it took them, with the
    /// looks it took after moving the list back towards the newer messages among them
    /// (what `GLB_READER_SIGHT_KEEP` keeps): then every move of the list, whichever way,
    /// brings the next picture, since that is what was seen after it. How far the list had
    /// gone is told by the pictures themselves.
    pub fn in_the_order_taken(mut self) -> Self {
        self.taken = true;
        self
    }
}

/// Where the chat is in a picture that is the chat already, cut out of its window when it
/// was kept (`GLB_READER_SIGHT_KEEP`): `GLB_READER_REPLAY_DESK` tells the row of the line the
/// header hangs under and the row the list ends at, as `45:659`.
fn cut_before(picture: &Picture) -> Option<Desk> {
    let told = std::env::var("GLB_READER_REPLAY_DESK").ok()?;
    let (line, bottom) = told.trim().split_once(':')?;
    let (line, bottom) = (line.parse().ok()?, bottom.parse().ok()?);
    (line < bottom && bottom <= picture.height as usize).then_some(Desk {
        left: 0,
        line,
        bottom,
    })
}

impl Glass for Replay {
    fn today(&self) -> NaiveDate {
        self.today
    }

    fn picture(&mut self) -> Result<Picture> {
        let file = self.files.get(self.at).context("no picture is kept")?;
        let whole = Picture::decode(&std::fs::read(file)?)?;
        match self.kind {
            Kind::Phone(_) => Ok(whole),
            Kind::Desk(_) => {
                self.desk = Desk::of(&whole).or_else(|| cut_before(&whole));
                self.shows = self.desk.is_some();
                Ok(match &self.desk {
                    Some(desk) => desk.cut(&whole),
                    None => whole,
                })
            }
        }
    }

    fn shows_chat(&mut self) -> bool {
        self.shows
    }

    fn measures(&mut self, picture: &Picture) -> Measures {
        match self.kind {
            Kind::Phone(metrics) => Measures::phone(metrics),
            Kind::Desk(scale) => Measures::desk(
                &self.desk.unwrap_or(Desk {
                    left: 0,
                    line: 0,
                    bottom: picture.height as usize,
                }),
                scale,
            ),
        }
    }

    fn tap(&mut self, _x: f64, _y: f64) -> Result<()> {
        Ok(())
    }

    fn scroll(&mut self, _list: Frame, distance: f64) -> Result<bool> {
        if distance > 0.0 || self.taken {
            self.at = (self.at + 1).min(self.files.len().saturating_sub(1));
        } else {
            self.at = self.at.saturating_sub(1);
        }
        Ok(true)
    }

    fn rewind(&mut self, _list: Frame, moves: usize) -> Result<()> {
        self.at = self.at.saturating_sub(moves);
        Ok(())
    }

    fn describe(&self) -> String {
        "pictures kept in files".to_string()
    }
}

/// Turn the wheel over a list until the list has gone about `want` rows of the picture
/// (to older messages if positive), and never so far that two looks share nothing: how far a
/// notch moves a list is the app's own matter, so every turn is measured on the pictures
/// (`look` tells the marks of the list as it stands, `wheel` turns by so many 120ths of a
/// notch). A turn after which nothing of the look before is found again is taken back and
/// tried at half its size. Tells how far the list went, and the size of turn that worked.
pub fn turn_wheel(
    want: f64,
    mut turn: i32,
    mut wheel: impl FnMut(i32) -> Result<()>,
    mut look: impl FnMut() -> Result<Vec<u64>>,
) -> Result<(f64, i32)> {
    let towards = if want < 0.0 { -1 } else { 1 };
    let want = want.abs();
    let mut gone = 0.0;
    let mut before = look()?;
    let mut idle = 0;
    for _ in 0..60 {
        wheel(towards * turn)?;
        let now = look()?;
        match super::moved_by(&before, &now) {
            // The list stands: it is at its end. After less than a notch it may be that the
            // app waits for the rest of the notch.
            Some(0.0) if turn >= 120 || idle + turn >= 120 => break,
            Some(0.0) => idle += turn,
            Some(by) => {
                idle = 0;
                gone += by.abs();
                before = now;
                // Stop where one more turn would overshoot by more than is lacking now.
                if gone + by.abs() / 2.0 >= want {
                    break;
                }
            }
            None if turn > 15 => {
                wheel(-towards * turn)?;
                turn /= 2;
                before = look()?;
            }
            None => {
                gone += want;
                break;
            }
        }
    }
    Ok((gone * f64::from(towards), turn))
}

#[cfg(test)]
mod tests {
    use super::super::{Found, Layout, NotPlain, Side};
    use super::*;

    const OWN: Colour = [45, 46, 48];
    const LINE: Colour = [56, 57, 59];

    fn window() -> Picture {
        let (w, h) = (900usize, 700usize);
        let mut pixels = OWN.repeat(w * h);
        let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, colour: Colour| {
            for y in y0..y1 {
                for x in x0..x1 {
                    pixels[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&colour);
                }
            }
        };
        // The line under the title, the one beside the list of chats, the wallpaper of the
        // chat and the line over the field a message is written in.
        fill(0, 45, w, 46, LINE);
        fill(300, 46, 301, h, [74, 74, 74]);
        fill(301, 108, w, 600, [10, 12, 30]);
        fill(301, 600, w, 601, LINE);
        Picture {
            width: w as u32,
            height: h as u32,
            pixels,
        }
    }

    #[test]
    fn kept_looks_come_in_the_order_they_were_taken_whichever_way_the_list_is_moved() {
        let list = Frame {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let files: Vec<PathBuf> = (0..4).map(|n| PathBuf::from(n.to_string())).collect();
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        // As a list: back is the look before.
        let mut replay = Replay::new(files.clone(), Kind::Desk(1.0), today);
        for distance in [5.0, 5.0, -3.0] {
            replay.scroll(list, distance).unwrap();
        }
        assert_eq!(replay.at, 1);
        // As what one reading saw: the look after a move back is the next one kept.
        let mut replay = Replay::new(files, Kind::Desk(1.0), today).in_the_order_taken();
        for distance in [5.0, 5.0, -3.0] {
            replay.scroll(list, distance).unwrap();
        }
        assert_eq!(replay.at, 3);
        replay.scroll(list, 5.0).unwrap();
        assert_eq!(replay.at, 3);
    }

    #[test]
    fn the_chat_is_found_between_the_lines_of_the_window() {
        let picture = window();
        let desk = Desk::of(&picture).unwrap();
        assert_eq!(
            desk,
            Desk {
                left: 301,
                line: 45,
                bottom: 600
            }
        );
        let chat = desk.cut(&picture);
        assert_eq!((chat.width, chat.height), (599, 700));
        assert_eq!(pixel(&chat, 0, 300), [10, 12, 30]);
        let measures = Measures::desk(&desk, 1.0);
        let px = |length: f64| (length * measures.unit).round() as usize;
        assert_eq!(measures.above + px(measures.head), 108);
        assert_eq!((px(measures.left), px(measures.right)), (60, 19));
    }

    #[test]
    fn the_bar_of_a_message_being_answered_is_not_part_of_the_list() {
        let mut picture = window();
        let w = picture.width as usize;
        let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, colour: Colour| {
            for y in y0..y1 {
                for x in x0..x1 {
                    picture.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&colour);
                }
            }
        };
        // The bar: a line, LINE's own colour under it, a face and a name at its left and
        // a small picture with a cross at its right.
        fill(301, 545, w, 546, [63, 63, 63]);
        fill(301, 546, w, 600, OWN);
        fill(312, 561, 336, 585, [150, 120, 90]);
        fill(344, 567, 384, 579, [247, 247, 247]);
        fill(820, 553, 858, 593, [223, 223, 223]);
        fill(872, 566, 882, 576, [163, 164, 166]);
        let desk = Desk::of(&picture).unwrap();
        assert_eq!((desk.left, desk.line, desk.bottom), (301, 45, 545));
    }

    #[test]
    fn a_window_with_no_chat_open_shows_none() {
        let mut picture = window();
        // Nothing right of the list of chats but LINE's own colour.
        for y in 46..700 {
            for x in 301..900 {
                picture.pixels[(y * 900 + x) * 3..(y * 900 + x) * 3 + 3].copy_from_slice(&OWN);
            }
        }
        assert_eq!(Desk::of(&picture), None);
    }

    const BUBBLE: Colour = [85, 85, 85];
    const MINE: Colour = [134, 217, 123];
    const WORDS: Colour = [223, 223, 223];

    /// LINE's window in its dark colours, a chat open on a wallpaper of LINE's own colour.
    struct Window {
        picture: Picture,
        w: usize,
    }

    impl Window {
        fn new() -> Self {
            let (w, h) = (1092usize, 781usize);
            let mut window = Window {
                picture: Picture {
                    width: w as u32,
                    height: h as u32,
                    pixels: OWN.repeat(w * h),
                },
                w,
            };
            window.fill(0, 45, w, 46, LINE);
            window.fill(364, 46, 365, h, [74, 74, 74]);
            window.fill(365, 659, w, 660, LINE);
            window
        }

        fn fill(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, colour: Colour) {
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = (y * self.w + x) * 3;
                    self.picture.pixels[at..at + 3].copy_from_slice(&colour);
                }
            }
        }

        /// A bubble with round corners, in the places of the chat (left of it cut away),
        /// with a line of words in it.
        fn bubble(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, colour: Colour) {
            let (x0, x1) = (x0 + 365, x1 + 365);
            self.fill(x0, y0, x1, y1, colour);
            for (x, y) in [(x0, y0), (x1 - 4, y0), (x0, y1 - 4), (x1 - 4, y1 - 4)] {
                self.fill(x, y, x + 4, y + 4, OWN);
            }
            self.fill(x0 + 12, y1 - 22, x1 - 12, y1 - 10, WORDS);
        }

        /// Something written beside a bubble: a time, or that the message was read.
        fn words(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
            self.fill(x0 + 365, y0, x1 + 365, y1, [140, 140, 140]);
        }

        fn layout(&self) -> (Desk, Layout) {
            let desk = Desk::of(&self.picture).unwrap();
            let chat = desk.cut(&self.picture);
            let layout = Layout::by(&chat, &Measures::desk(&desk, 1.0), None);
            (desk, layout)
        }
    }

    fn messages(layout: &Layout) -> Vec<&super::super::Message> {
        layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Message(message) => Some(message),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bubbles_of_a_chat_on_a_computer_are_found_with_what_stands_beside_them() {
        let mut window = Window::new();
        // A day: a field a little darker than the wallpaper, its words lighter.
        window.fill(365 + 326, 120, 365 + 400, 146, [38, 39, 41]);
        for x in (340..386).step_by(6) {
            window.fill(365 + x, 127, 365 + x + 2, 139, WORDS);
        }
        // Somebody else's, the time to its right at its foot.
        window.bubble(63, 170, 263, 202, BUBBLE);
        window.words(270, 189, 315, 199);
        // One's own, ending near the right edge: the time to its left, over it that it was
        // read.
        window.bubble(511, 230, 711, 262, MINE);
        window.words(459, 249, 504, 259);
        window.words(476, 235, 504, 245);

        let (desk, layout) = window.layout();
        assert_eq!((desk.left, desk.line, desk.bottom), (365, 45, 659));
        assert_eq!(
            (layout.top, layout.bottom, layout.free_from),
            (108, 659, 108)
        );
        assert!(layout.plain > 0.99);
        assert!(
            matches!(layout.found[0], Found::Label { .. }),
            "{:#?}",
            layout.found
        );
        let found = messages(&layout);
        assert_eq!(found.len(), 2, "{:#?}", layout.found);
        assert_eq!((found[0].side, found[1].side), (Side::Left, Side::Right));
        assert!(found[0].time.is_some() && found[0].read.is_none());
        assert!(found[1].time.is_some() && found[1].read.is_some());
    }

    #[test]
    fn an_answer_is_one_bubble_and_its_text_is_under_the_line() {
        let mut window = Window::new();
        // The first bubble of a run has a tip that points at who wrote it; the line under
        // the message that is answered goes right across the bubble.
        window.bubble(63, 170, 263, 254, BUBBLE);
        window.fill(365 + 56, 174, 365 + 63, 180, BUBBLE);
        window.fill(365 + 63, 221, 365 + 263, 222, [102, 102, 102]);
        window.fill(365 + 75, 190, 365 + 200, 200, WORDS);
        window.words(270, 241, 315, 251);
        // The next message of the same minute stands five rows under it.
        window.bubble(63, 259, 163, 291, BUBBLE);
        window.words(170, 278, 215, 288);

        let (_, layout) = window.layout();
        let found = messages(&layout);
        assert_eq!(found.len(), 2, "{:#?}", layout.found);
        assert_eq!((found[0].frame.y0, found[0].frame.y1), (170, 254));
        assert_eq!(found[0].parts.len(), 1);
        assert_eq!(found[0].parts[0].text_from, 222);
        assert_eq!((found[1].frame.y0, found[1].frame.y1), (259, 291));
    }

    #[test]
    fn ones_own_bubble_with_a_tip_towards_the_edge_is_ones_own() {
        let mut window = Window::new();
        // The first bubble of one's own run: its tip reaches further right than a bubble
        // without one ends (as LINE for Mac draws it).
        window.bubble(511, 230, 711, 262, MINE);
        window.fill(365 + 711, 232, 365 + 719, 238, MINE);
        window.words(459, 249, 504, 259);

        let (_, layout) = window.layout();
        let found = messages(&layout);
        assert_eq!(found.len(), 1, "{:#?}", layout.found);
        assert_eq!(found[0].side, Side::Right);
        assert!(found[0].parts.iter().any(|part| part.text));
    }

    #[test]
    fn the_button_to_the_newest_message_is_told_by_its_face() {
        let mut window = Window::new();
        window.bubble(511, 590, 711, 622, MINE);
        // A disc of one colour with a light arrow down its middle, over the bubble's corner.
        window.fill(365 + 677, 613, 365 + 713, 649, [96, 98, 99]);
        window.fill(365 + 695, 625, 365 + 696, 636, [200, 200, 200]);

        let (_, layout) = window.layout();
        let button = layout.to_newest.expect("the button");
        assert_eq!(
            (button.x0, button.y0, button.x1, button.y1),
            (677, 613, 713, 649)
        );
        let found = messages(&layout);
        assert_eq!(found.len(), 1, "{:#?}", layout.found);
        assert_eq!(found[0].side, Side::Right);
    }

    #[test]
    fn a_field_with_square_corners_is_no_bubble() {
        let mut window = Window::new();
        // A patch of one colour in a sticker, where bubbles of others begin.
        window.fill(365 + 63, 300, 365 + 223, 360, [242, 222, 98]);
        let (_, layout) = window.layout();
        assert!(
            messages(&layout)
                .iter()
                .all(|m| m.parts.iter().all(|p| !p.text)),
            "{:#?}",
            layout.found
        );
    }

    /// Reads nothing: what is asked here is told before any text is read.
    struct Blind;

    impl crate::ocr::Recognizer for Blind {
        fn lines(&mut self, _png: &[u8]) -> Result<Vec<crate::ocr::TextLine>> {
            Ok(Vec::new())
        }

        fn texts_at(&mut self, _png: &[u8], frames: &[Frame]) -> Result<Option<Vec<String>>> {
            Ok(Some(vec![String::new(); frames.len()]))
        }

        fn texts_of(
            &mut self,
            _picture: &Picture,
            frames: &[Frame],
            _room: u32,
        ) -> Result<Option<Vec<String>>> {
            Ok(Some(vec![String::new(); frames.len()]))
        }

        fn describe(&self) -> String {
            "nothing".to_string()
        }
    }

    /// Ten pictures of a chat whose list moves, kept in files, and what reading it says.
    fn read_kept(name: &str, pictured: bool, fades: bool) -> Result<()> {
        let folder = std::env::temp_dir().join(format!("glb-line-{}-{name}", std::process::id()));
        let files = kept(&folder, pictured, fades)?;
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let outcome = judged(Replay::new(files, Kind::Desk(1.0), today));
        let _ = std::fs::remove_dir_all(&folder);
        outcome
    }

    /// What judging the chat a glass shows comes to.
    fn judged<G: Glass>(glass: G) -> Result<()> {
        use crate::ui::{Role, Screen};
        let mut sight = super::super::Sight::new(glass, Box::new(Blind));
        let window = sight.read()?;
        let list = window
            .walk()
            .into_iter()
            .find(|node| node.role == Role::List)
            .context("no list")?
            .frame;
        sight.rows_in_view(list).map(|_| ())
    }

    fn kept(folder: &std::path::Path, pictured: bool, fades: bool) -> Result<Vec<PathBuf>> {
        std::fs::create_dir_all(folder)?;
        let mut files = Vec::new();
        for shot in 0..10usize {
            let mut window = Window::new();
            if fades {
                // One colour at the top that goes over into another towards the bottom.
                for y in 110..655usize {
                    let colour = [(20 + y / 8) as u8, (30 + y / 10) as u8, (60 + y / 6) as u8];
                    window.fill(366, y, 1092, y + 1, colour);
                }
            }
            if pictured {
                // Something drawn in the wallpaper, in the middle, where messages pass.
                for y in 0..160 {
                    for x in 0..200 {
                        let colour = [(x + 40) as u8, (y + 60) as u8, ((x * y) % 200) as u8];
                        window.fill(365 + 260 + x, 300 + y, 365 + 261 + x, 301 + y, colour);
                    }
                }
            }
            // Messages 90 rows apart, the list a little further on in each picture.
            for row in 0..8usize {
                let y = 120 + (row * 90 + shot * 37) % 500;
                if row % 2 == 0 {
                    window.bubble(63, y, 203 + row * 20, y + 32, BUBBLE);
                    window.words(210 + row * 20, y + 19, 255 + row * 20, y + 29);
                } else {
                    window.bubble(571 - row * 20, y, 711, y + 32, MINE);
                    window.words(519 - row * 20, y + 19, 564 - row * 20, y + 29);
                }
            }
            let file = folder.join(format!("s{shot:02}.png"));
            let picture = &window.picture;
            std::fs::write(
                &file,
                crate::vlm::encode(&picture.pixels, picture.width, picture.height)?,
            )?;
            files.push(file);
        }
        Ok(files)
    }

    /// A chat on a wallpaper with a picture that can be given one colour: the same chat
    /// kept both ways, and how often a colour was asked for.
    struct Settable {
        pictured: Replay,
        plain: Replay,
        /// Whether giving a colour works; `None`: it was not asked for.
        can: Option<bool>,
        asked: usize,
    }

    impl Settable {
        fn now(&mut self) -> &mut Replay {
            if self.asked > 0 && self.can == Some(true) {
                &mut self.plain
            } else {
                &mut self.pictured
            }
        }
    }

    impl Glass for Settable {
        fn today(&self) -> NaiveDate {
            self.pictured.today()
        }

        fn picture(&mut self) -> Result<Picture> {
            self.now().picture()
        }

        fn shows_chat(&mut self) -> bool {
            self.now().shows_chat()
        }

        fn measures(&mut self, picture: &Picture) -> Measures {
            self.now().measures(picture)
        }

        fn tap(&mut self, x: f64, y: f64) -> Result<()> {
            self.now().tap(x, y)
        }

        fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
            self.now().scroll(list, distance)
        }

        fn rewind(&mut self, list: Frame, moves: usize) -> Result<()> {
            self.now().rewind(list, moves)
        }

        fn make_plain(&mut self, _reader: &mut dyn crate::ocr::Recognizer) -> Result<bool> {
            self.asked += 1;
            match self.can {
                None => Ok(false),
                Some(true) => Ok(true),
                Some(false) => anyhow::bail!("the chat's menu did not open: nothing was changed"),
            }
        }

        fn describe(&self) -> String {
            "a chat that can be given a colour".to_string()
        }
    }

    fn settable(name: &str, can: Option<bool>) -> (Result<()>, usize) {
        let folder = std::env::temp_dir().join(format!("glb-line-{}-{name}", std::process::id()));
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let both = (|| {
            Ok::<_, anyhow::Error>((
                kept(&folder.join("pictured"), true, false)?,
                kept(&folder.join("plain"), false, false)?,
            ))
        })();
        let outcome = both.map(|(pictured, plain)| {
            let mut sight = super::super::Sight::new(
                Settable {
                    pictured: Replay::new(pictured, Kind::Desk(1.0), today),
                    plain: Replay::new(plain, Kind::Desk(1.0), today),
                    can,
                    asked: 0,
                },
                Box::new(Blind),
            );
            let outcome = (|| {
                use crate::ui::{Role, Screen};
                let window = sight.read()?;
                let list = window
                    .walk()
                    .into_iter()
                    .find(|node| node.role == Role::List)
                    .context("no list")?
                    .frame;
                sight.rows_in_view(list).map(|_| ())
            })();
            (outcome, sight.glass().asked)
        });
        let _ = std::fs::remove_dir_all(&folder);
        match outcome {
            Ok(outcome) => outcome,
            Err(error) => (Err(error), 0),
        }
    }

    #[test]
    fn a_chat_given_one_colour_where_that_was_asked_for_is_read() {
        let (outcome, asked) = settable("set", Some(true));
        outcome.unwrap();
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_chat_that_could_not_be_given_a_colour_is_left_out_with_the_reason() {
        let (outcome, asked) = settable("unset", Some(false));
        let said = format!("{:#}", outcome.unwrap_err());
        assert!(said.contains("nothing was changed"), "{said}");
        assert_eq!(asked, 1);
    }

    #[test]
    fn without_asking_for_it_no_colour_is_given_and_the_chat_is_refused() {
        let (outcome, asked) = settable("refused", None);
        let refused = outcome.unwrap_err();
        assert!(refused.downcast_ref::<NotPlain>().is_some(), "{refused}");
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_chat_on_a_wallpaper_with_a_picture_is_not_read_on_a_computer() {
        let refused = read_kept("pictured", true, false).unwrap_err();
        assert!(refused.downcast_ref::<NotPlain>().is_some(), "{refused}");
    }

    #[test]
    fn a_chat_on_a_wallpaper_that_fades_from_one_colour_to_another_is_not_read_either() {
        let refused = read_kept("fades", false, true).unwrap_err();
        assert!(refused.downcast_ref::<NotPlain>().is_some(), "{refused}");
    }

    #[test]
    fn a_chat_on_a_plain_wallpaper_is_read_on_a_computer() {
        read_kept("plain", false, false).unwrap();
    }

    /// A list of rows that each look their own, moved by a wheel of which one notch goes
    /// `per_notch` rows of the picture, and the marks of the 500 rows in view.
    fn wheel_over(per_notch: i32, want: f64) -> (f64, i32, i32) {
        let at = std::cell::Cell::new(3000i32);
        let (gone, turn) = turn_wheel(
            want,
            120,
            |turn| {
                at.set(at.get() - turn * per_notch / 120);
                Ok(())
            },
            || {
                Ok((0..500)
                    .map(|y| {
                        let row = (at.get() + y) as u64;
                        // Every third row is bare wallpaper.
                        if row.is_multiple_of(3) {
                            0
                        } else {
                            row.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1
                        }
                    })
                    .collect())
            },
        )
        .unwrap();
        (gone, turn, 3000 - at.get())
    }

    #[test]
    fn the_wheel_is_turned_until_the_list_went_as_far_as_asked() {
        // A notch of 80 rows: three of them are nearest to 250.
        let (gone, turn, moved) = wheel_over(80, 250.0);
        assert_eq!((gone, turn, moved), (240.0, 120, 240));
        // And back.
        let (gone, _, moved) = wheel_over(80, -150.0);
        assert_eq!((gone, moved), (-160.0, -160));
    }

    #[test]
    fn a_turn_that_loses_sight_of_the_list_is_taken_back_and_halved() {
        // A notch of 600 rows moves everything out of a list 500 high: half of one does not.
        let (gone, turn, moved) = wheel_over(600, 250.0);
        assert_eq!((turn, moved), (60, 300));
        assert_eq!(gone, 300.0);
    }
}
