//! A chat of LINE for Android read from pictures of the screen alone.
//!
//! Nothing the app tells about its screen is asked for here. A picture is taken apart by what
//! a chat looks like: a message stands on a bubble of one colour, the bubbles of the others
//! begin at one distance from the left edge and the user's own end at one distance from the
//! right, a time stands beside the foot of each bubble and a name over the first of a sender.
//! The lines of a bubble are cut where its rows are blank, and each line is read by a model
//! that reads one line at a time.
//!
//! What is found is handed on as the same tree of elements the app would tell
//! ([`crate::line::phone`] takes it apart), so that going through a chat and joining what
//! was seen is the same code for both ways of reading.

use crate::android::AndroidLine;
use crate::line::parse;
use crate::ocr::Recognizer;
use crate::ui::{Frame, Node, Role, Screen};
use crate::vlm::Picture;
use anyhow::{Result, bail};
use chrono::NaiveDate;
use std::time::{Duration, Instant};

mod blocks;
mod desk;
pub use desk::{Desk, Kind, Replay, turn_wheel};

/// A part of a picture: from (`x0`, `y0`) up to, not including, (`x1`, `y1`).
#[derive(Debug, Clone, serde::Serialize, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Rect {
    pub fn width(&self) -> usize {
        self.x1.saturating_sub(self.x0)
    }

    pub fn height(&self) -> usize {
        self.y1.saturating_sub(self.y0)
    }

    fn overlaps(&self, other: &Rect) -> bool {
        self.x0.max(other.x0) < self.x1.min(other.x1)
            && self.y0.max(other.y0) < self.y1.min(other.y1)
    }

    fn frame(&self) -> Frame {
        Frame {
            x: self.x0 as f64,
            y: self.y0 as f64,
            width: self.width() as f64,
            height: self.height() as f64,
        }
    }
}

type Colour = [u8; 3];

fn near(a: Colour, b: Colour, by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
}

/// Whether a square of a picture shows a disc of one colour with a light arrow down its
/// middle: the button that goes to the newest message, as LINE draws it on a computer.
fn is_disc(picture: &Picture, at: &Rect) -> bool {
    let size = at.width() as f64;
    let (cx, cy) = ((at.x0 + at.x1) / 2, (at.y0 + at.y1) / 2);
    let off = |x: f64, y: f64| {
        pixel(
            picture,
            (cx as f64 + x * size).round() as usize,
            (cy as f64 + y * size).round() as usize,
        )
    };
    let face = off(-0.28, 0.0);
    let round = [
        (0.28, 0.0),
        (0.0, -0.38),
        (0.0, 0.38),
        (-0.25, -0.25),
        (0.25, -0.25),
        (-0.25, 0.25),
        (0.25, 0.25),
    ];
    let lighter = |c: Colour| (0..3).all(|k| c[k] as usize >= face[k] as usize + 50);
    // The arrow reaches from a sixth above the middle to a ninth below it, and no further.
    round.iter().all(|(x, y)| near(off(*x, *y), face, 10))
        && lighter(off(0.0, -0.11))
        && lighter(off(0.0, 0.055))
        && near(off(0.0, -0.23), face, 10)
        && near(off(0.0, 0.18), face, 10)
        // Its lowest row is of its colour, and the row under that is not.
        && near(pixel(picture, cx, at.y1 - 1), face, 10)
        && ((at.y1 as u32) >= picture.height || !near(pixel(picture, cx, at.y1), face, 10))
}

/// The row at which a thin upright bar of one colour begins near the left edge of a field:
/// a column that is of one colour other than the field's for `high` rows on end.
fn bar_in(
    picture: &Picture,
    field: Rect,
    fill: Colour,
    within: usize,
    high: usize,
) -> Option<usize> {
    (field.x0..(field.x0 + within).min(field.x1))
        .filter_map(|x| {
            let mut run: Option<(usize, Colour)> = None;
            for y in field.y0..field.y1 {
                let c = pixel(picture, x, y);
                match run {
                    Some((from, of)) if c == of => {
                        if y + 1 - from >= high.max(8) {
                            return Some(from);
                        }
                    }
                    _ if near(c, fill, 6) => run = None,
                    _ => run = Some((y, c)),
                }
            }
            None
        })
        .min()
}

fn key(c: Colour) -> usize {
    ((c[0] as usize >> 2) << 12) | ((c[1] as usize >> 2) << 6) | (c[2] as usize >> 2)
}

fn colour(key: usize) -> Colour {
    let part = |n: usize| (n & 63) as u8 * 4 + 2;
    [part(key >> 12), part(key >> 6), part(key)]
}

fn pixel(picture: &Picture, x: usize, y: usize) -> Colour {
    let at = (y * picture.width as usize + x) * 3;
    [
        picture.pixels[at],
        picture.pixels[at + 1],
        picture.pixels[at + 2],
    ]
}

/// The commonest colour of a part of a picture, to within four.
fn commonest(picture: &Picture, part: Rect) -> Colour {
    let mut counts = vec![0u32; 1 << 18];
    for y in part.y0..part.y1 {
        for x in part.x0..part.x1 {
            counts[key(pixel(picture, x, y))] += 1;
        }
    }
    let best = (0..counts.len()).max_by_key(|k| counts[*k]).unwrap_or(0);
    colour(best)
}

/// The stretches of true in a row of flags, as (start, end); stretches no further apart than
/// `gap` are one.
fn runs(flags: impl Iterator<Item = bool>, gap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    let mut length = 0;
    for (at, flag) in flags.enumerate() {
        length = at + 1;
        match (flag, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                push_run(&mut out, (from, at), gap);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        push_run(&mut out, (from, length), gap);
    }
    out
}

fn push_run(out: &mut Vec<(usize, usize)>, run: (usize, usize), gap: usize) {
    match out.last_mut() {
        Some(last) if run.0 - last.1 <= gap => last.1 = run.1,
        _ => out.push(run),
    }
}

/// Which pixels of a picture are marked.
struct Mask {
    width: usize,
    height: usize,
    bits: Vec<bool>,
}

impl Mask {
    fn of(picture: &Picture, marked: impl Fn(Colour) -> bool) -> Self {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let bits = picture
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| marked(*p))
            .collect();
        Self {
            width,
            height,
            bits,
        }
    }

    /// As [`Mask::of`], for a test that also wants to know where the pixel is.
    fn by(picture: &Picture, marked: impl Fn(usize, usize, Colour) -> bool) -> Self {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let mut bits = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                bits.push(marked(x, y, pixel(picture, x, y)));
            }
        }
        Self {
            width,
            height,
            bits,
        }
    }

    fn inside(&self, part: Rect) -> Rect {
        Rect {
            x0: part.x0.min(self.width),
            y0: part.y0.min(self.height),
            x1: part.x1.min(self.width),
            y1: part.y1.min(self.height),
        }
    }

    fn row(&self, y: usize, x0: usize, x1: usize) -> &[bool] {
        &self.bits[y * self.width + x0..y * self.width + x1]
    }

    fn row_any(&self, y: usize, x0: usize, x1: usize) -> bool {
        self.row(y, x0, x1).iter().any(|b| *b)
    }

    fn column_any(&self, x: usize, y0: usize, y1: usize) -> bool {
        (y0..y1).any(|y| self.bits[y * self.width + x])
    }

    fn clear(&mut self, part: Rect) {
        let part = self.inside(part);
        for y in part.y0..part.y1 {
            let from = y * self.width;
            self.bits[from + part.x0..from + part.x1].fill(false);
        }
    }

    /// How much of a part is marked.
    fn share(&self, part: Rect) -> f64 {
        let part = self.inside(part);
        let all = part.width() * part.height();
        if all == 0 {
            return 0.0;
        }
        let marked: usize = (part.y0..part.y1)
            .map(|y| self.row(y, part.x0, part.x1).iter().filter(|b| **b).count())
            .sum();
        marked as f64 / all as f64
    }

    /// The box of what is marked in a part.
    /// Unmark, between two rows, what has fewer than `least` marked pixels among itself and
    /// the eight around it.
    fn without_specks(&mut self, top: usize, bottom: usize, least: usize) {
        let before = self.bits.clone();
        let at = |x: usize, y: usize| before[y * self.width + x];
        for y in top.max(1)..bottom.min(self.height.saturating_sub(1)) {
            for x in 1..self.width.saturating_sub(1) {
                if !at(x, y) {
                    continue;
                }
                let around = (y - 1..=y + 1)
                    .flat_map(|row| (x - 1..=x + 1).map(move |column| (column, row)))
                    .filter(|(column, row)| at(*column, *row))
                    .count();
                if around < least {
                    self.bits[y * self.width + x] = false;
                }
            }
        }
    }

    fn marked_box(&self, part: Rect) -> Option<Rect> {
        let part = self.inside(part);
        if part.width() == 0 {
            return None;
        }
        let y0 = (part.y0..part.y1).find(|y| self.row_any(*y, part.x0, part.x1))?;
        let y1 = (part.y0..part.y1).rfind(|y| self.row_any(*y, part.x0, part.x1))? + 1;
        let x0 = (part.x0..part.x1).find(|x| self.column_any(*x, y0, y1))?;
        let x1 = (part.x0..part.x1).rfind(|x| self.column_any(*x, y0, y1))? + 1;
        Some(Rect { x0, y0, x1, y1 })
    }
}

/// The fields between two rows of a picture: every stretch of pixels that pass a test (are
/// of one colour, say) and hang together, with its box and how many pixels it has.
fn fields(
    width: usize,
    top: usize,
    bottom: usize,
    least: usize,
    of: impl Fn(usize, usize) -> bool,
) -> Vec<(Rect, usize)> {
    // Each stretch in a row is a field of its own until it touches one of the row above.
    let mut parent: Vec<usize> = Vec::new();
    let mut boxes: Vec<(Rect, usize)> = Vec::new();
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    let mut above: Vec<(usize, usize, usize)> = Vec::new();
    for y in top..bottom {
        let mut found = runs((0..width).map(|x| of(x, y)), 0);
        found.retain(|(from, to)| to - from >= least);
        let mut now = Vec::with_capacity(found.len());
        let mut first = 0;
        for (x0, x1) in found {
            let label = parent.len();
            parent.push(label);
            boxes.push((
                Rect {
                    x0,
                    y0: y,
                    x1,
                    y1: y + 1,
                },
                x1 - x0,
            ));
            while first < above.len() && above[first].1 < x0 {
                first += 1;
            }
            let mut at = first;
            while at < above.len() && above[at].0 <= x1 {
                let (a, b) = (root(&mut parent, above[at].2), root(&mut parent, label));
                if a != b {
                    parent[b] = a;
                }
                at += 1;
            }
            now.push((x0, x1, label));
        }
        above = now;
    }
    let mut whole: std::collections::HashMap<usize, (Rect, usize)> =
        std::collections::HashMap::new();
    for (label, (part, size)) in boxes.into_iter().enumerate() {
        let of = root(&mut parent, label);
        whole
            .entry(of)
            .and_modify(|(all, sum)| {
                all.x0 = all.x0.min(part.x0);
                all.y0 = all.y0.min(part.y0);
                all.x1 = all.x1.max(part.x1);
                all.y1 = all.y1.max(part.y1);
                *sum += size;
            })
            .or_insert((part, size));
    }
    let mut all: Vec<_> = whole.into_values().collect();
    all.sort_by_key(|(part, _)| (part.y0, part.x0));
    all
}

/// The wallpaper of a chat, pixel by pixel.
///
/// A wallpaper with a pattern or a photo is not one colour, so what is drawn on it cannot be
/// told by colour alone. But it stands still while the messages move over it: of pictures taken
/// with the list at different places, what a pixel shows in most of them is the wallpaper.
#[derive(Default)]
pub struct Wallpaper {
    width: usize,
    top: usize,
    bottom: usize,
    /// The colour at the edge of the list, and whether the edge was of that colour alone in
    /// every picture: then the wallpaper is of that colour but for a picture in it.
    wall: Colour,
    edge: bool,
    /// The pictures learned from: the rows of the list, and what each pixel may show.
    shots: Vec<(Vec<u8>, Vec<u8>)>,
    /// The fields found on each of them.
    fields: Vec<Vec<Rect>>,
    colours: Vec<u8>,
    known: Vec<bool>,
    /// The colours of the fields found: of bubbles, which are of one colour to the dot.
    fills: Vec<Colour>,
    /// What a label makes of the wallpaper under it.
    shade: Option<[usize; 2]>,
    /// How many pixels of the list were under something that stays over it in every picture:
    /// nothing is read there, and the wallpaper need not be known.
    hidden: usize,
}

/// The most pictures a wallpaper is learned from.
const SHOTS: usize = 12;
/// A label between messages is the wallpaper darkened to this, in hundredths.
const SHADE: [usize; 2] = [85, 0];
/// What a pixel of a picture may show: the wallpaper, a field of one colour over it (a
/// bubble, a label), or something that stays in its place over the list (the button that goes
/// to the newest message).
const OPEN: u8 = 0;
const FIELD: u8 = 1;
const FIXED: u8 = 2;
/// Beside a message, where its sender and its time are written.
const BESIDE: u8 = 3;

fn shaded(wall: Colour) -> Colour {
    shaded_by(wall, SHADE)
}

/// A colour as it shows under a veil: so many hundredths of itself, and so much lighter.
fn shaded_by(wall: Colour, [hundredths, plus]: [usize; 2]) -> Colour {
    wall.map(|c| ((c as usize * hundredths + 50) / 100 + plus).min(255) as u8)
}

impl Wallpaper {
    /// How many pictures were taken in.
    pub fn shots(&self) -> usize {
        self.shots.len()
    }

    /// Take in a picture of the chat, with what was found on it by colour alone. `false`: it
    /// does not fit the others, or shows the same as the one before (the list has not moved),
    /// and was left out.
    pub fn add(&mut self, picture: &Picture, flat: &Layout) -> bool {
        let width = picture.width as usize;
        if self.shots.is_empty() {
            (self.width, self.top, self.bottom) = (width, flat.top, flat.bottom);
            (self.wall, self.edge) = (flat.wall, true);
            self.shade = Some(flat.shade);
        }
        if !self.fits(width, flat.top, flat.bottom) || self.shots.len() >= SHOTS {
            return false;
        }
        if picture.pixels.len() < self.bottom * width * 3 {
            return false;
        }
        let rows = &picture.pixels[self.top * width * 3..self.bottom * width * 3];
        if let Some((before, _)) = self.shots.last() {
            let (pixels, _) = rows.as_chunks::<3>();
            let (others, _) = before.as_chunks::<3>();
            let differ = pixels
                .iter()
                .zip(others)
                .step_by(4)
                .filter(|(a, b)| !near(**a, **b, 8))
                .count();
            if differ * 4 * 200 < pixels.len() {
                return false;
            }
        }
        self.edge &= flat.plain >= 0.9 && near(flat.wall, self.wall, 8);
        let mut shows = vec![OPEN; (self.bottom - self.top) * width];
        let mut cover = |frame: &Rect, with: u8| {
            for y in frame.y0.saturating_sub(2).max(self.top)..(frame.y1 + 2).min(self.bottom) {
                let from = (y - self.top) * width;
                shows[from + frame.x0.saturating_sub(2)..from + (frame.x1 + 2).min(width)]
                    .fill(with);
            }
        };
        // Around a message stand its sender, its time and the face of who sent it: words and
        // pictures, not the wallpaper, though no field is under them.
        let px = |length: f64| (length * flat.unit).round() as usize;
        for one in &flat.found {
            if let Found::Message(message) = one {
                let (x0, x1) = match message.side {
                    Side::Left => (0, message.frame.x1 + px(150.0)),
                    Side::Right => (message.frame.x0.saturating_sub(px(150.0)), width),
                };
                let about = Rect {
                    x0,
                    y0: message.frame.y0.saturating_sub(px(62.0)),
                    x1,
                    y1: message.frame.y1 + px(14.0),
                };
                cover(&about, BESIDE);
            }
        }
        // What a message is drawn as is not the wallpaper, whatever it shows.
        for one in &flat.found {
            if let Found::Message(message) = one {
                for part in &message.parts {
                    cover(&part.frame, FIELD);
                }
            }
        }
        for field in &flat.fields {
            cover(field, FIELD);
            let fill = commonest(picture, *field);
            if !self.fills.iter().any(|known| near(*known, fill, 2)) {
                self.fills.push(fill);
            }
        }
        if let Some(button) = &flat.to_newest {
            cover(button, FIXED);
        }
        // What lies over the top of the list in this picture is not the wallpaper either.
        if flat.free_from > self.top {
            let over = Rect {
                x0: 0,
                y0: self.top,
                x1: width,
                y1: flat.free_from,
            };
            cover(&over, FIXED);
        }
        self.shots.push((rows.to_vec(), shows));
        self.fields.push(flat.fields.clone());
        true
    }

    /// Make up the wallpaper from the pictures taken in.
    pub fn settle(&mut self) {
        let all = (self.bottom - self.top) * self.width;
        self.colours = vec![0; all * 3];
        self.known = vec![false; all];
        let colour =
            |pixels: &[u8], at: usize| [pixels[at * 3], pixels[at * 3 + 1], pixels[at * 3 + 2]];
        let mut seen: Vec<Colour> = Vec::with_capacity(SHOTS);
        let mut beside: Vec<Colour> = Vec::with_capacity(SHOTS);
        // A field that is in the same place in most pictures is no bubble and no label,
        // which move with the list: it is a part of the wallpaper that looks like one.
        let mut still = vec![false; all];
        if self.shots.len() >= 4 {
            let alike = |a: &Rect, b: &Rect| {
                a.x0.abs_diff(b.x0) <= 3
                    && a.x1.abs_diff(b.x1) <= 3
                    && a.y0.abs_diff(b.y0) <= 3
                    && a.y1.abs_diff(b.y1) <= 3
            };
            for field in &self.fields[0] {
                let same = self
                    .fields
                    .iter()
                    .filter(|fields| fields.iter().any(|other| alike(field, other)))
                    .count();
                if same >= 4 && same * 3 >= self.shots.len() * 2 {
                    for y in field.y0.max(self.top)..field.y1.min(self.bottom) {
                        let from = (y - self.top) * self.width;
                        still[from + field.x0.min(self.width)..from + field.x1.min(self.width)]
                            .fill(true);
                    }
                }
            }
        }
        // Where no two pictures agree, what one of them shows is weighed by what is beside it.
        let mut open: Vec<usize> = Vec::new();
        for at in 0..all {
            seen.clear();
            let mut fixed = 0;
            beside.clear();
            for (pixels, shows) in &self.shots {
                match shows[at] {
                    OPEN => seen.push(colour(pixels, at)),
                    BESIDE => beside.push(colour(pixels, at)),
                    FIXED => fixed += 1,
                    _ => {}
                }
            }
            if fixed == self.shots.len() {
                self.hidden += 1;
            }
            if fixed > 0 {
                continue;
            }
            if seen.is_empty() && beside.is_empty() {
                if still[at] {
                    let found = colour(&self.shots[0].0, at);
                    self.colours[at * 3..at * 3 + 3].copy_from_slice(&found);
                    self.known[at] = true;
                }
                continue;
            }
            // What is seen clear of messages and what is seen beside them, where a name or a
            // time may stand in one picture and the wallpaper shows in the others: names and
            // times are thin strokes that do not fall on the same dot twice, a photo that was
            // not found shows another part of itself in every picture, and the wallpaper
            // shows the same in all. So the wallpaper is what the most pictures agree on.
            let agree = |one: Colour| {
                seen.iter()
                    .chain(beside.iter())
                    .filter(|other| near(one, **other, 8))
                    .count()
            };
            let light = |one: Colour| one.iter().map(|c| *c as usize).sum::<usize>();
            let sights = seen.len() + beside.len();
            // On a wallpaper that is plain at its edge, nothing but the wallpaper has its
            // colour: what shows it once is it.
            let found = if let Some(wall) = seen
                .iter()
                .chain(beside.iter())
                .copied()
                .find(|one| self.edge && near(*one, self.wall, 8))
            {
                Some(wall)
            } else if let Some(best) = seen
                .iter()
                .chain(beside.iter())
                .copied()
                // A bubble that was not found as one shows its colour in the same place in
                // several pictures, too: that colour is the wallpaper only where most of
                // the pictures show it.
                .filter(|one| {
                    !self.fills.iter().any(|fill| near(*one, *fill, 3))
                        || agree(*one) * 3 >= self.shots.len() * 2
                })
                .max_by_key(|one| (agree(*one), light(*one)))
                .filter(|one| {
                    let votes = agree(*one);
                    votes >= 2 && (votes * 2 >= sights || votes >= 4)
                })
            {
                // A label lies over the same pixel in several pictures, too, and is the
                // wallpaper darkened: of the two the lighter one is the wallpaper.
                let lighter = seen
                    .iter()
                    .chain(beside.iter())
                    .copied()
                    .find(|one| light(*one) > light(best) && near(shaded(*one), best, 4));
                Some(lighter.unwrap_or(best))
            } else {
                open.push(at);
                None
            };
            if let Some(found) = found {
                self.colours[at * 3..at * 3 + 3].copy_from_slice(&found);
                self.known[at] = true;
            }
        }
        // A wallpaper changes little from one pixel to the next, and what is written on it
        // is of another colour: of what one picture shows, that is the wallpaper which is
        // like the wallpaper beside it. Once forwards and once backwards, so that what was
        // found reaches on.
        for back in [false, true] {
            let order: Box<dyn Iterator<Item = &usize>> = if back {
                Box::new(open.iter().rev())
            } else {
                Box::new(open.iter())
            };
            for at in order {
                let at = *at;
                if self.known[at] {
                    continue;
                }
                let x = at % self.width;
                let beside = if back {
                    [
                        (x + 1 < self.width).then_some(at + 1),
                        at.checked_add(self.width).filter(|b| *b < all),
                    ]
                } else {
                    [(x > 0).then(|| at - 1), at.checked_sub(self.width)]
                };
                let like = beside
                    .into_iter()
                    .flatten()
                    .filter(|b| self.known[*b])
                    .find_map(|b| {
                        let under = colour(&self.colours, b);
                        self.shots
                            .iter()
                            .filter(|(_, shows)| shows[at] == OPEN || shows[at] == BESIDE)
                            .map(|(pixels, _)| colour(pixels, at))
                            .find(|one| near(*one, under, 10))
                    });
                if let Some(like) = like {
                    self.colours[at * 3..at * 3 + 3].copy_from_slice(&like);
                    self.known[at] = true;
                }
            }
        }
    }

    /// Whether a picture with the list in these rows shows the chat the wallpaper was learned
    /// from. Where the list ends is found a few rows apart from look to look (the field under
    /// it has an edge of its own colour): that is the same list.
    fn fits(&self, width: usize, top: usize, bottom: usize) -> bool {
        (self.width, self.top) == (width, top) && self.bottom.abs_diff(bottom) <= 8
    }

    /// The wallpaper at a pixel, where it is known.
    pub fn at(&self, x: usize, y: usize) -> Option<Colour> {
        if y < self.top || y >= self.bottom || x >= self.width {
            return None;
        }
        let at = (y - self.top) * self.width + x;
        (*self.known.get(at)?).then(|| {
            [
                self.colours[at * 3],
                self.colours[at * 3 + 1],
                self.colours[at * 3 + 2],
            ]
        })
    }

    /// The wallpaper as a picture (PPM), what is not known in magenta: for study.
    pub fn as_ppm(&self) -> Vec<u8> {
        let rows = self.bottom - self.top;
        let mut ppm = format!("P6\n{} {}\n255\n", self.width, rows).into_bytes();
        let (pixels, _) = self.colours.as_chunks::<3>();
        for (pixel, known) in pixels.iter().zip(&self.known) {
            ppm.extend_from_slice(if *known { pixel } else { &[255, 0, 255] });
        }
        ppm
    }

    /// How much of the list the wallpaper is known for.
    pub fn known(&self) -> f64 {
        let known = self.known.iter().filter(|k| **k).count();
        known as f64 / self.known.len().saturating_sub(self.hidden).max(1) as f64
    }

    /// How much of the known wallpaper is of one colour.
    pub fn like(&self, colour: Colour, by: u8) -> f64 {
        let (pixels, _) = self.colours.as_chunks::<3>();
        let like = pixels
            .iter()
            .zip(&self.known)
            .filter(|(pixel, known)| **known && near(**pixel, colour, by))
            .count();
        like as f64 / self.known.iter().filter(|k| **k).count().max(1) as f64
    }

    /// Whether the wallpaper is plain: of the one colour `wall` nearly all over.
    pub fn plain(&self, wall: Colour) -> bool {
        self.known() >= 0.5 && self.like(wall, 12) >= 0.995
    }
}

/// What the device says of its screen that a picture does not show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Dots to the inch. The lengths of LINE's screen are known at 420 and grow with it.
    pub density: f64,
    /// How high the bar at the top of the screen is, in pixels.
    pub status_bar: usize,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            density: 420.0,
            status_bar: 63,
        }
    }
}

/// The lengths a chat of LINE is laid out by: where its list is, where the bubbles of each
/// side begin and end, where a time, a name and a face stand by a bubble. One set of them for
/// each look LINE has (a phone, a window on a computer); the taking apart is the same.
///
/// All but `above` and `foot` are in units: a length of one is `unit` pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Measures {
    /// How many pixels a length of one is. Lengths that only say how small a thing is (the
    /// least width of a bubble, the height of a line of small writing) are not in here and
    /// grow with it alone.
    pub unit: f64,
    /// The row all that is above the list is measured from, in pixels: the foot of the bar
    /// at the top of a phone's screen, the line under the title of a window.
    pub above: usize,
    /// How far under `above` the list begins.
    pub head: f64,
    /// The row the list ends at, in pixels, where that is known beforehand. Where it is not,
    /// it is found by the field a message is written in.
    pub foot: Option<usize>,
    /// Where the bubbles of the others begin, from the left edge, and where one's own end,
    /// from the right; and how far off that a bubble may be.
    pub left: f64,
    pub right: f64,
    pub within: f64,
    /// The strip at the left the faces of the senders stand in.
    pub beside: f64,
    /// The box of a face: from and to at the left edge, and how far over and under the top
    /// of the first bubble of its message.
    pub face: [f64; 4],
    /// The round rim of a face: its middle from the left edge and over the top of the
    /// bubble, and a distance from the middle inside and outside of it.
    pub rim: [f64; 4],
    /// Where a name begins from the left edge, and the rows it stands in, over the top of
    /// the bubble: where it is looked for, and the rows it is read from on a wallpaper with
    /// a picture.
    pub name: [f64; 5],
    /// A time beside a bubble: how far over the foot of the bubble its rows end, how many
    /// rows it may have upwards and downwards from there, and how near and how far from the
    /// side of the bubble it stands.
    pub time: [f64; 5],
    /// How many rows over those of the time the mark of having been read stands in.
    pub read: f64,
    /// The round button that goes to the newest message: how wide it is, how far from the
    /// right edge it ends, and how far over the foot of the list at most.
    pub button: [f64; 3],
    /// The strip at the right edge in which that button lies over the list.
    pub button_strip: f64,
    /// How far left of where one's own bubbles end the bar that shows how far the list is
    /// scrolled may reach, and how wide the strip at the right edge is in which it fades.
    pub bar: f64,
    pub fades: f64,
    /// How far under the top of the list the day may float that LINE shows while the list
    /// moves and a while after.
    pub floats: f64,
    /// Whether the day of the topmost message floats there while the list moves even with
    /// nothing lying over the top of the list: it is no divider.
    pub day_floats: bool,
    /// A bubble with one line of text: how high at least, at most, and as a rule.
    pub one_line: [f64; 3],
    /// How far under the top of the list a message of somebody else must begin for the name
    /// over it to be in view: over a bubble, and over a sticker.
    pub name_room: [f64; 2],
    /// How wide a bubble is at most, as a share of the width: one that wide had its text
    /// wrapped.
    pub widest: f64,
    /// The header's title: from and to across, and from and to under `above`.
    pub title: [f64; 4],
    /// An advertisement laid over the top of the list in a box of its own, which does not
    /// reach the edges: how far from each side and from the top of the list it is, and how
    /// high.
    pub advert: Option<[f64; 3]>,
    /// A small field hanging right under a bubble that leads to the answers it has in a
    /// thread of their own: how high at most.
    pub thread: Option<f64>,
    /// How far beside it the tip of a bubble reaches that points at who wrote it: the first
    /// bubble of a run has one, and is that much wider at its top than at its foot.
    pub tail: f64,
    /// How far apart two things drawn on one side may be and still be parts of one message:
    /// whatever they are, and where the upper one is a text with no time beside it.
    pub joins: [f64; 2],
    /// Whether, of messages one sender wrote within a minute, only the last has the time
    /// beside it: then one without a time is of the time of the next.
    pub time_last: bool,
    /// What a label between messages makes of a wallpaper that is not of one colour: each of
    /// red, green and blue so many hundredths of itself, and so much lighter.
    pub shade: [usize; 2],
    /// A thin upright bar inside a bubble, beside what lies behind an address in the text:
    /// how far from the left edge of the bubble it stands at most, and how high it is at
    /// least.
    pub preview: Option<[f64; 2]>,
    /// On a wallpaper learned from pictures, how many marked pixels a pixel has among itself
    /// and the eight around it where something is drawn: fewer is a speck (1: none is).
    pub specks: usize,
    /// How many of the commonest colours are tried as those of bubbles and labels. A
    /// wallpaper with a picture has many colours that are commoner than that of a bubble.
    pub colours: usize,
    /// Whether the button to the newest message is a disc of one colour with a light arrow
    /// down its middle, which is told on any wallpaper.
    pub disc: bool,
    /// Whether a field of one colour is a bubble only with round corners: a sticker or a
    /// photo has such fields too, with square ones.
    pub round: bool,
    /// Whether the bubbles of two messages may stand nearer to each other than the parts of
    /// one message do: then two texts are one message only where one hangs under the other.
    pub texts_apart: bool,
    /// Whether a label between messages stands on a field of its own that may be too like
    /// the wallpaper to be told from it: then its words are weighed against what is around
    /// them, not against the wallpaper.
    pub pill: bool,
    /// How much lighter than their ground the words of such a label are at least, in one of
    /// red, green and blue. Letters drawn with coloured edges are less so than plain ones.
    pub lighter: usize,
    /// Whether a chat on a wallpaper with a picture in it is read, the picture learned from
    /// the list moving over it. Where not, such a chat is not read at all.
    pub pictures: bool,
    /// Whether the rows only ever go the way the list was turned. On a phone they also go the
    /// other way: a card or a photo that is laid out late moves what is beside it.
    pub one_way: bool,
}

impl Measures {
    /// LINE for Android, by what the device says of its screen.
    pub fn phone(metrics: Metrics) -> Self {
        Self {
            unit: metrics.density / 420.0,
            above: metrics.status_bar,
            head: 142.0,
            foot: None,
            left: 114.0,
            right: 21.0,
            within: 4.0,
            beside: 108.0,
            face: [25.0, 96.0, 49.0, 20.0],
            rim: [60.5, 14.5, 29.0, 42.0],
            name: [110.0, 55.0, 11.0, 52.0, 12.0],
            time: [11.0, 34.0, 3.0, 9.0, 138.0],
            read: 36.0,
            button: [95.0, 21.0, 60.0],
            button_strip: 130.0,
            bar: 8.0,
            fades: 34.0,
            floats: FLOATS,
            day_floats: false,
            one_line: [84.0, 140.0, 93.0],
            name_room: [62.0, 152.0],
            widest: 0.6695,
            title: [121.0, 650.0, 30.0, 112.0],
            advert: None,
            thread: None,
            tail: 0.0,
            joins: [16.0, 26.0],
            time_last: false,
            shade: SHADE,
            preview: None,
            specks: 1,
            colours: 32,
            disc: false,
            round: false,
            texts_apart: false,
            pill: false,
            lighter: 30,
            pictures: true,
            one_way: false,
        }
    }

    /// The chat of LINE's window on a computer, cut out of a picture of the window (see
    /// [`Desk`]), in a dark theme: measured on Windows at the size Windows calls 100 %.
    /// `scale` is how much larger than that the window is drawn.
    pub fn desk(desk: &Desk, scale: f64) -> Self {
        // What only says how small a thing is was measured on a phone, whose writing is
        // this much larger.
        let unit = 0.36 * scale;
        let of = |pixels: f64| pixels * scale / unit;
        Self {
            unit,
            above: desk.line,
            head: of(63.0),
            foot: Some(desk.bottom),
            left: of(60.0),
            right: of(19.0),
            within: of(6.0),
            beside: of(52.0),
            face: [of(12.0), of(50.0), of(21.0), of(17.0)],
            rim: [of(31.0), of(2.0), of(15.0), of(23.0)],
            name: [of(56.0), of(22.0), of(5.0), of(22.0), of(5.0)],
            time: [of(3.0), of(12.0), of(2.0), of(4.0), of(64.0)],
            read: of(14.0),
            button: [of(36.0), of(14.0), of(16.0)],
            button_strip: of(60.0),
            bar: of(4.0),
            fades: of(14.0),
            floats: of(40.0),
            day_floats: true,
            one_line: [of(28.0), of(40.0), of(32.0)],
            name_room: [of(24.0), of(60.0)],
            widest: 0.6,
            title: [of(12.0), of(430.0), of(18.0), of(52.0)],
            advert: Some([of(10.0), of(10.0), of(80.0)]),
            thread: Some(of(28.0)),
            tail: of(8.0),
            joins: [of(4.0), 0.0],
            time_last: true,
            shade: [80, 50],
            preview: Some([of(24.0), of(30.0)]),
            specks: 3,
            colours: 96,
            disc: true,
            round: true,
            texts_apart: true,
            pill: true,
            lighter: 18,
            pictures: false,
            one_way: true,
        }
    }
}

impl From<Metrics> for Measures {
    fn from(metrics: Metrics) -> Self {
        Self::phone(metrics)
    }
}

#[derive(Debug, Clone, serde::Serialize, Copy, PartialEq, Eq)]
pub enum Side {
    /// A message of somebody else.
    Left,
    /// One of the user's own.
    Right,
}

impl Side {
    /// What stands in a row for it: see [`crate::line::phone::OWN`].
    fn told(self) -> &'static str {
        match self {
            Self::Left => crate::line::phone::THEIRS,
            Self::Right => crate::line::phone::OWN,
        }
    }
}

/// One thing a message is drawn as: a bubble with text, or a picture, a sticker, a card.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Part {
    pub frame: Rect,
    /// On a bubble of one colour, which holds text.
    pub text: bool,
    pub fill: Colour,
    /// Where the text of the message begins: under the line below what it answers.
    pub text_from: usize,
    /// Hangs under the message (who reacted to it), and is no part of what it says.
    pub under: bool,
    /// How much of the box is drawn on: a photo fills it, a sticker does not.
    pub solid: f64,
    /// Stands free of the edge its side begins at (a sticker): its box is what is drawn of
    /// it, and the box LINE gives it, which its time and its sender stand by, is not seen.
    pub loose: bool,
    /// The card of a file: its sign at the left, and beside it its name, until when it can
    /// be fetched and how large it is, a line each.
    pub file: bool,
}

/// How far from the left edge of the card of a file its words begin.
const FILE_WORDS: f64 = 190.0;

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Message {
    pub side: Side,
    pub frame: Rect,
    pub parts: Vec<Part>,
    pub time: Option<Rect>,
    /// Whether something was seen where the time is. If not, `time` is only where a time
    /// would stand, and it is one if what is read there is a time.
    pub time_sure: bool,
    /// What stands over the time of a message of one's own: how many have read it.
    pub read: Option<Rect>,
    /// Whether the picture of the sender stands beside it.
    pub avatar: bool,
    pub sender: Option<Rect>,
}

/// What a label between messages is written on.
#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
pub enum Ground {
    /// A field of the one colour `fill`.
    Field,
    /// A field that darkens the wallpaper under it, which is not of one colour there.
    Shade,
    /// The wallpaper itself, or a field too like it to be told from it: only the words are
    /// seen. So it is on a wallpaper with a picture, and on a dark one.
    Bare,
}

/// What is written where the chat holds something that was not made out.
pub const UNREAD: &str = "[未能讀出的內容]";

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub enum Found {
    /// What stands in the middle between messages: a day, or a notice.
    Label {
        frame: Rect,
        fill: Colour,
        ground: Ground,
    },
    Message(Message),
    /// Something drawn in the list that is none of the above as far as could be told: it is
    /// said to be there, not passed over.
    Unread {
        frame: Rect,
    },
}

impl Found {
    pub fn frame(&self) -> Rect {
        match self {
            Found::Unread { frame } => *frame,
            Found::Label { frame, .. } => *frame,
            Found::Message(message) => message.frame,
        }
    }
}

/// A chat screen taken apart.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Layout {
    /// The colour behind the messages.
    pub wall: Colour,
    /// How much of the left edge of the list is of that colour: a wallpaper that is a
    /// picture is not, and nothing is found on it by colour.
    pub plain: f64,
    /// How much of the list is drawn on and belongs to nothing that was found.
    pub stray: f64,
    /// What is drawn on no bubble and no label, square by square: a number for what each
    /// square shows, 0 where nothing is.
    #[serde(skip)]
    pub strays: Vec<u64>,
    /// The rows of the list of messages: under the header, over the field a message is
    /// written in.
    pub top: usize,
    pub bottom: usize,
    /// The first row of the list nothing lies over (an announcement pinned to its top does).
    pub free_from: usize,
    /// Every field of one colour that was found, whatever it is: where the wallpaper is not
    /// to be seen.
    #[serde(skip)]
    pub fields: Vec<Rect>,
    /// How many pixels a length of one is on a screen of 420 dots an inch.
    #[serde(skip)]
    pub unit: f64,
    /// How wide the strip at the right edge is in which the button to the newest message
    /// lies over the list, in pixels.
    #[serde(skip)]
    pub strip: usize,
    /// What a label makes of a wallpaper that is not of one colour, as [`Measures::shade`].
    #[serde(skip)]
    pub shade: [usize; 2],
    /// The button that goes to the newest message, when it is shown.
    pub to_newest: Option<Rect>,
    pub found: Vec<Found>,
}

impl Layout {
    /// Take a picture apart. With no `wallpaper`, the wallpaper is taken to be of one colour;
    /// with one, what is drawn is what differs from it.
    pub fn of(picture: &Picture, metrics: Metrics, wallpaper: Option<&Wallpaper>) -> Self {
        Self::by(picture, &Measures::phone(metrics), wallpaper)
    }

    /// As [`Layout::of`], by any set of measures.
    pub fn by(picture: &Picture, m: &Measures, wallpaper: Option<&Wallpaper>) -> Self {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let u = m.unit;
        let px = |length: f64| (length * u).round() as usize;
        let strip = px(10.0).max(4).min(width);
        let top = (m.above + px(m.head)).min(height);

        let wall = commonest(
            picture,
            Rect {
                x0: 0,
                y0: top,
                x1: strip,
                y1: (height * 6 / 10).max(top),
            },
        );
        // The field a message is written in lies under the list, right across, in one colour.
        let foot = Rect {
            x0: 0,
            y0: height.saturating_sub(px(40.0)),
            x1: width,
            y1: height.saturating_sub(px(20.0)),
        };
        let bar = commonest(picture, foot);
        let mut bottom = height.saturating_sub(px(197.0)).max(top);
        if let Some(foot) = m.foot {
            bottom = foot.clamp(top, height);
        } else if !near(bar, wall, 12) {
            for y in height / 2..height.saturating_sub(px(60.0)) {
                let same = (0..width)
                    .filter(|x| near(pixel(picture, *x, y), bar, 6))
                    .count();
                if same * 100 >= width * 99 {
                    bottom = y.max(top);
                    break;
                }
            }
        }

        if m.foot.is_none() {
            bottom = under_a_shade(picture, wall, strip, bottom, u).unwrap_or(bottom);
        }

        let model = wallpaper.filter(|model| model.fits(width, top, bottom));
        // What lies over the top of the list (an announcement, an advertisement) reaches
        // across it, all but a narrow margin; the list itself draws nothing left of the
        // faces of the senders.
        let off_wall = |x0: usize, x1: usize, y: usize| {
            let off = (x0..x1)
                .filter(|x| !near(pixel(picture, *x, y), wall, 12))
                .count();
            off as f64 / (x1 - x0).max(1) as f64
        };
        let covered = |y: usize| off_wall(px(12.0), px(20.0).max(px(12.0) + 1), y) > 0.5;
        let mut free_from = top;
        if let Some(begins) = (top..(top + px(40.0)).min(bottom)).find(|y| covered(*y)) {
            free_from = begins;
            while free_from < bottom && covered(free_from) {
                free_from += 1;
            }
        }
        let plain = if bottom - free_from < px(200.0) {
            0.0
        } else {
            let off: f64 = (free_from..bottom).map(|y| off_wall(0, strip, y)).sum();
            // A background that runs from one colour into another is not of one colour.
            // Where it runs so far that rows are taken for something drawn (what is
            // within 12 of the commonest colour is the background; the default light
            // one of LINE drifts by 9), the list would be misread: a stretch of rows at
            // the edge that leaves the commonest colour step by step, with no sudden
            // edge as a bar across the list has, and gets further from it than that.
            let from_wall = |y: usize| {
                let c = pixel(picture, strip / 2, y);
                (0..3).map(|i| c[i].abs_diff(wall[i])).max().unwrap_or(0)
            };
            let mut drifted = 0;
            let mut run: Option<(usize, bool)> = None;
            let mut before = 0u8;
            for y in free_from..bottom {
                let now = from_wall(y);
                if now == 0 {
                    run = None;
                } else if now.abs_diff(before) <= 2 {
                    // Begun gently, from the commonest colour or next to it.
                    let (far, gentle) = run.unwrap_or((0, before <= 2));
                    let far = far + usize::from(now > 10);
                    if gentle && now > 10 {
                        drifted += 1;
                    }
                    run = Some((far, gentle));
                } else {
                    run = Some((0, false));
                }
                before = now;
            }
            if drifted * 100 >= bottom - free_from {
                0.0
            } else {
                1.0 - off / (bottom - free_from) as f64
            }
        };
        // An advertisement and an announcement are fields of one colour, one under the other,
        // and reach to the right edge, where the list draws nothing: so they are told on any
        // wallpaper.
        if plain < 0.9 {
            free_from = top;
        }
        let (x0, x1) = (
            width.saturating_sub(px(20.0)),
            width.saturating_sub(px(12.0)),
        );
        let first = Rect {
            x0,
            y0: top,
            x1,
            y1: (top + px(6.0)).min(bottom),
        };
        // Its colour is not always that of the bar (a dark theme has several greys): it is
        // what the first rows of the list show right across.
        let cover = commonest(picture, first);
        let begins = (top..(top + px(4.0)).min(bottom)).all(|y| {
            let same = (0..width)
                .filter(|x| near(pixel(picture, *x, y), cover, 8))
                .count();
            same * 100 >= width * 95
        });
        // On a wallpaper that is not quite of one colour, rows of one colour to the dot are no
        // wallpaper, however like it their colour is.
        let flat = plain < 0.995
            && !near(cover, wall, 2)
            && (top..(top + px(4.0)).min(bottom)).all(|y| {
                let same = (0..width)
                    .filter(|x| near(pixel(picture, *x, y), cover, 1))
                    .count();
                same * 100 >= width * 99
            });
        if begins && (plain < 0.9 || !near(cover, wall, 12) || flat) {
            let carded = |y: usize| {
                let same = (x0..x1)
                    .filter(|x| near(pixel(picture, *x, y), cover, 8))
                    .count();
                same * 10 >= (x1 - x0) * 9 && x1 > x0
            };
            let mut until = free_from;
            let mut gap = 0;
            for y in free_from..bottom {
                if carded(y) {
                    until = y + 1;
                    gap = 0;
                } else {
                    gap += 1;
                    let most = if until == free_from { 40.0 } else { 20.0 };
                    if gap > px(most) {
                        break;
                    }
                }
            }
            // Far down the list, it is no cover but a wallpaper of that colour.
            if (until - top) * 100 <= (bottom - top) * 45 {
                free_from = until;
            }
        }
        // An announcement under an advertisement may be of another colour than it (a dark
        // theme has several greys): a low field of one colour at both edges of the list.
        if free_from > top {
            let (l0, l1) = (px(12.0), px(20.0).max(px(12.0) + 1));
            let sided = |y: usize, of: Colour| {
                let same = (x0..x1)
                    .chain(l0..l1)
                    .filter(|x| near(pixel(picture, *x, y), of, 8))
                    .count();
                same * 10 >= (x1 - x0 + l1 - l0) * 9
            };
            let card = (free_from..(free_from + px(24.0)).min(bottom)).find_map(|y| {
                let of = pixel(picture, (x0 + x1) / 2, y);
                let ends = (y..bottom).find(|row| !sided(*row, of)).unwrap_or(bottom);
                // Its first and last rows hold no words: they are of its colour right across.
                let across = |row: usize| {
                    let same = (l1..x0)
                        .filter(|x| near(pixel(picture, *x, row), of, 8))
                        .count();
                    same * 10 >= (x0 - l1) * 9
                };
                ((px(40.0)..=px(160.0)).contains(&(ends - y))
                    && across(y + px(4.0))
                    && across(ends - px(4.0)))
                .then_some(ends)
            });
            if let Some(ends) = card.filter(|ends| (ends - top) * 100 <= (bottom - top) * 45) {
                free_from = ends;
            }
        }
        // An advertisement in a box of its own under the top of the list: its sides are
        // edges, what is inside differing from what is outside, row after row.
        if let Some([inset, down, high]) = m.advert {
            let from = free_from.max(top) + px(down);
            let (left, right) = (px(inset), width.saturating_sub(px(inset)));
            let rows = from + px(high) / 4..from + px(high) * 3 / 4;
            let edged = |outside: usize, inside: usize| {
                let edges = rows
                    .clone()
                    .filter(|y| !near(pixel(picture, outside, *y), pixel(picture, inside, *y), 16))
                    .count();
                edges * 10 >= rows.len() * 7
            };
            // Its upper side is an edge as well, from one corner to the other.
            let across = left + px(inset)..right.saturating_sub(px(inset));
            let topped = from >= 3 && {
                let edges = across
                    .clone()
                    .filter(|x| {
                        !near(
                            pixel(picture, *x, from - 3),
                            pixel(picture, *x, from + 2),
                            16,
                        )
                    })
                    .count();
                edges * 10 >= across.len() * 7
            };
            if left >= 3
                && right + 3 <= width
                && rows.end < bottom
                && !rows.is_empty()
                && topped
                && (edged(left - 3, left + 1) || edged(right + 2, right - 2))
            {
                free_from = (from + px(high) + 3).min(bottom);
            }
        }
        let drawn = match model {
            None => Mask::of(picture, |c| !near(c, wall, 12)),
            // Where the wallpaper is not known, nothing is said to be drawn.
            Some(model) => Mask::by(picture, |x, y, c| {
                model.at(x, y).is_some_and(|under| !near(c, under, 12))
            }),
        };
        // A pixel a field may have: any, or with the wallpaper known, one that is not it.
        let may = |x: usize, y: usize, c: Colour| match model {
            None => true,
            Some(model) => model.at(x, y).is_none_or(|under| !near(c, under, 8)),
        };

        // Fields of one colour: bubbles, and the labels between messages.
        let mut counts = vec![0u32; 1 << 18];
        for y in top..bottom {
            for x in 0..width {
                let c = pixel(picture, x, y);
                if may(x, y, c) {
                    counts[key(c)] += 1;
                }
            }
        }
        let area = (bottom - top) * width;
        // A photo has stretches that are nearly of the colour of a bubble, and a bubble over
        // one would run on into it: there a field is only what is of its colour to the dot,
        // in stretches no speck of a photo is as long as.
        let (exact, least) = if plain >= 0.9 { (6, 0) } else { (2, px(6.0)) };
        // The colour of a plain wallpaper is the colour of no field.
        let not_wall = plain >= 0.9;
        let mut common: Vec<usize> = (0..counts.len())
            .filter(|k| counts[*k] as usize * 10_000 >= area * 6 && counts[*k] > 0)
            .collect();
        common.sort_by_key(|k| std::cmp::Reverse(counts[*k]));
        common.truncate(m.colours);
        let mut done: Vec<Colour> = Vec::new();
        let mut all: Vec<(Rect, Colour, Ground)> = Vec::new();
        for k in common {
            let fill = colour(k);
            // Nearer than this to a colour already tried, its fields are among those found.
            let apart = if exact < 6 { 3 } else { 6 };
            if (not_wall && near(fill, wall, 12)) || done.iter().any(|d| near(fill, *d, apart)) {
                continue;
            }
            done.push(fill);
            let of = |x: usize, y: usize| {
                let c = pixel(picture, x, y);
                near(c, fill, exact) && may(x, y, c)
            };
            // On a plain wallpaper nothing is looked for under what lies over the list: a
            // bubble of the colour of an announcement would be one field with it, and be
            // passed over with it. It begins where the announcement ends (a few rows lower:
            // the last rows of it may be found a little short), cut like one the top of the
            // list cuts.
            let begin = if model.is_none() && free_from > top {
                // What lies over the list may end in round corners: at its sides it has
                // ended, and in the middle its last rows still reach across. A bubble
                // under it would be one field with those rows, too wide to be a bubble.
                let mut begin = (free_from + px(4.0)).min(bottom);
                let cover = pixel(picture, width / 2, free_from.saturating_sub(2).max(top));
                let across = |y: usize| {
                    let same = (0..width)
                        .filter(|x| near(pixel(picture, *x, y), cover, 6))
                        .count();
                    same * 10 >= width * 9
                };
                let most = (free_from + px(28.0)).min(bottom);
                while begin < most && across(begin) {
                    begin += 1;
                }
                begin
            } else {
                top
            };
            let mut pieces: Vec<(Rect, usize)> = fields(width, begin, bottom, least, of)
                .into_iter()
                .filter(|(frame, _)| frame.height() >= px(30.0) && frame.width() >= px(12.0))
                .collect();
            // What begins in the first row looked at goes on under what lies over the list:
            // it is cut there, however far down that row was.
            let cut_at = (free_from + px(4.0)).min(bottom);
            if model.is_none() && begin > cut_at {
                for (frame, _) in pieces.iter_mut().filter(|(frame, _)| frame.y0 == begin) {
                    frame.y0 = cut_at;
                }
            }
            if model.is_some() {
                // A part of the wallpaper that has the colour of a bubble cuts the bubble
                // over it in two, side by side: they are one where all between them has
                // that colour.
                let mut at = 0;
                while at < pieces.len() {
                    let (one, _) = pieces[at];
                    let other = (at + 1..pieces.len()).find(|other| {
                        let (other, _) = pieces[*other];
                        let (left, right) = if one.x0 <= other.x0 {
                            (one, other)
                        } else {
                            (other, one)
                        };
                        if one.y0.abs_diff(other.y0) > 3
                            || one.y1.abs_diff(other.y1) > 3
                            || right.x0 < left.x1
                        {
                            return false;
                        }
                        let between = Rect {
                            x0: left.x1,
                            y0: one.y0.max(other.y0),
                            x1: right.x0,
                            y1: one.y1.min(other.y1),
                        };
                        let same = (between.y0..between.y1)
                            .flat_map(|y| (between.x0..between.x1).map(move |x| (x, y)))
                            .filter(|(x, y)| near(pixel(picture, *x, *y), fill, 6))
                            .count();
                        same * 10 >= between.width() * between.height() * 9
                    });
                    match other {
                        Some(other) => {
                            let (joined, size) = pieces.remove(other);
                            let (one, sum) = &mut pieces[at];
                            let gap = joined.x0.max(one.x0).saturating_sub(joined.x1.min(one.x1));
                            *sum += size + gap * one.height();
                            one.x0 = one.x0.min(joined.x0);
                            one.x1 = one.x1.max(joined.x1);
                            one.y0 = one.y0.min(joined.y0);
                            one.y1 = one.y1.max(joined.y1);
                        }
                        None => at += 1,
                    }
                }
            }
            for (frame, size) in pieces {
                let (w, h) = (frame.width(), frame.height());
                if w < px(60.0) || h < px(30.0) || size * 2 < w * h {
                    continue;
                }
                if w * 10 > width * 9 {
                    continue;
                }
                all.push((frame, fill, Ground::Field));
            }
        }
        if let Some(model) = model {
            // A label over a part of the wallpaper that is not of one colour: the wallpaper
            // darkened, pixel by pixel.
            let of = |x: usize, y: usize| {
                let c = pixel(picture, x, y);
                model.at(x, y).is_some_and(|under| {
                    !near(c, under, 12) && near(c, shaded_by(under, m.shade), 8)
                })
            };
            for (frame, size) in fields(width, top, bottom, 0, of) {
                let (w, h) = (frame.width(), frame.height());
                if w >= px(60.0) && h >= px(30.0) && size * 2 >= w * h && w * 10 <= width * 9 {
                    all.push((frame, wall, Ground::Shade));
                }
            }
        }
        // Every field, also one half under what lies over the list: none is the wallpaper.
        let every: Vec<Rect> = all.iter().map(|(frame, ..)| *frame).collect();
        // A field that what lies over the list cuts is a bubble of which the rest is hidden:
        // nothing of it is a message.
        let cut: Vec<Rect> = every
            .iter()
            .copied()
            .filter(|frame| {
                m.round && frame.y0 < free_from && frame.y1 > free_from && free_from > top
            })
            .collect();
        all.retain(|(frame, ..)| frame.y0 >= free_from);
        // The round button that goes to the newest message lies over the list, at its foot.
        let button = |frame: &Rect| {
            frame.width().abs_diff(px(m.button[0])) <= px(6.0)
                && frame.height().abs_diff(px(m.button[0])) <= px(6.0)
                && frame.x1.abs_diff(width.saturating_sub(px(m.button[1]))) <= px(m.within)
                && frame.y1 + px(m.button[2]) >= bottom
        };
        let mut to_newest = all.iter().map(|(frame, ..)| *frame).find(button);
        all.retain(|(frame, ..)| !button(frame));
        // Of two that overlap the field of one colour is kept, then the larger.
        all.sort_by_key(|(f, _, ground)| {
            (
                *ground != Ground::Field,
                std::cmp::Reverse(f.width() * f.height()),
            )
        });
        let mut kept: Vec<(Rect, Colour, Ground)> = Vec::new();
        for (frame, fill, ground) in all {
            if !kept.iter().any(|(other, ..)| other.overlaps(&frame)) {
                kept.push((frame, fill, ground));
            }
        }
        kept.sort_by_key(|(f, ..)| (f.y0, f.x0));
        // A line across a bubble (under the message it answers) cuts its field in two.
        let mut whole: Vec<(Rect, Colour, usize, Ground)> = Vec::new();
        for (frame, fill, ground) in kept {
            let upper = whole.iter_mut().find(|(other, colour, _, on)| {
                *colour == fill
                    && *on == ground
                    && ground == Ground::Field
                    && other.x0.abs_diff(frame.x0) <= 2 + px(m.tail)
                    && other.x1.abs_diff(frame.x1) <= 2 + px(m.tail)
                    && frame.y0 >= other.y1
                    && frame.y0 - other.y1 <= px(6.0)
            });
            match upper {
                Some((other, _, text_from, _)) => {
                    other.x0 = other.x0.min(frame.x0);
                    other.x1 = other.x1.max(frame.x1);
                    other.y1 = frame.y1;
                    // Under the line of a card (a note) stands its foot: what it is, and
                    // far to the right a sign that it opens. What the card says is over
                    // the line, and both are read.
                    if !foot_of_a_card(picture, frame, fill, u) {
                        *text_from = frame.y0;
                    }
                }
                None => whole.push((frame, fill, frame.y0, ground)),
            }
        }

        let left_edge = px(m.left);
        let right_edge = width.saturating_sub(px(m.right));
        // The bar that shows how far the list is scrolled may lie over the whole right end of
        // a bubble of one line: its field goes on under the bar.
        let past_the_bar = px(m.bar) + px(m.within);
        for (frame, fill, _, ground) in &mut whole {
            let short = right_edge.saturating_sub(frame.x1);
            if *ground != Ground::Field || short <= px(m.within) || short > past_the_bar {
                continue;
            }
            let x = frame.x1 + px(3.0);
            let bar = pixel(picture, x, (frame.y0 + frame.y1) / 2);
            // (It may end where the round corner has left the wallpaper beside the field.)
            let of_the_bar = (frame.y0..frame.y1)
                .filter(|y| near(pixel(picture, x, *y), bar, 6))
                .count();
            if !near(bar, wall, 24)
                && !near(bar, *fill, 24)
                && of_the_bar * 10 >= frame.height() * 6
                && (frame.y0..frame.y1).all(|y| !near(pixel(picture, x, y), *fill, 6))
            {
                frame.x1 = right_edge;
            }
        }
        let side_of = |frame: &Rect| {
            // The tip of a bubble that points at who wrote it may reach further out.
            if frame.x0.abs_diff(left_edge) <= px(m.within)
                || (frame.x0 + px(m.tail)).abs_diff(left_edge) <= px(m.within)
            {
                Some(Side::Left)
            } else if frame.x1.abs_diff(right_edge) <= px(m.within)
                || frame.x1.saturating_sub(px(m.tail)).abs_diff(right_edge) <= px(m.within)
            {
                Some(Side::Right)
            } else {
                None
            }
        };
        let mut found = Vec::new();
        let mut parts: Vec<(Side, Part)> = Vec::new();
        // What is drawn where messages are and is on no bubble: pictures, stickers, cards.
        let mut rest = Mask {
            width: drawn.width,
            height: drawn.height,
            bits: drawn.bits.clone(),
        };
        let beside = px(m.beside).min(width);
        rest.clear(Rect {
            x0: 0,
            y0: 0,
            x1: beside,
            y1: height,
        });
        for frame in &cut {
            rest.clear(Rect {
                x0: frame.x0.saturating_sub(2),
                y0: frame.y0.saturating_sub(2),
                x1: frame.x1 + 2,
                y1: frame.y1 + 2,
            });
        }
        // A wallpaper learned from pictures is off by a dot here and there: what is drawn
        // is more than a dot or two with nothing around it.
        if model.is_some() && m.specks > 1 {
            rest.without_specks(top, bottom, m.specks);
        }
        let around = |frame: &Rect| Rect {
            x0: frame.x0.saturating_sub(2),
            y0: frame.y0.saturating_sub(2),
            x1: frame.x1 + 2,
            y1: frame.y1 + 2,
        };
        // The button to the newest message where it is told by what it shows, on any
        // wallpaper and over a bubble: a disc of one colour with a light arrow down its
        // middle.
        if m.disc {
            let size = px(m.button[0]);
            let x1 = width.saturating_sub(px(m.button[1]));
            let disc = (bottom.saturating_sub(px(m.button[2]))..=bottom)
                .rev()
                .filter(|y1| *y1 >= top + size && x1 >= size)
                .map(|y1| Rect {
                    x0: x1 - size,
                    y0: y1 - size,
                    x1,
                    y1,
                })
                .find(|at| is_disc(picture, at));
            if let Some(disc) = disc {
                rest.clear(around(&disc));
                to_newest = Some(disc);
            }
        }
        if let Some(button) = to_newest {
            rest.clear(around(&button));
        }
        // A small field right under a bubble, beginning where it does or a little inside:
        // it leads to the answers the message has in a thread, and says nothing itself.
        let hanging: Vec<bool> = whole
            .iter()
            .map(|(frame, _, _, ground)| {
                m.thread.is_some_and(|high| {
                    *ground == Ground::Field
                        && frame.height() <= px(high)
                        && frame.y1 + 1 < bottom
                        && whole.iter().any(|(over, _, _, on)| {
                            *on == Ground::Field
                                && side_of(over).is_some()
                                && over.y1 <= frame.y0
                                && frame.y0 - over.y1 <= px(18.0).max(3)
                                && frame.x0 + 1 >= over.x0
                                && frame.x0 <= over.x0 + px(28.0)
                                && frame.x1 <= over.x1 + 2
                                && frame.height() < over.height()
                        })
                })
            })
            .collect();
        for ((frame, fill, text_from, ground), hangs) in whole.into_iter().zip(hanging) {
            let middle = (frame.x0 + frame.x1) / 2;
            // The face of the button is a field of one colour, too.
            if to_newest.is_some_and(|button| {
                button.overlaps(&frame) && frame.width() <= button.width() + 4
            }) {
                continue;
            }
            if hangs {
                rest.clear(around(&frame));
                let side = if frame.x0 < width / 2 {
                    Side::Left
                } else {
                    Side::Right
                };
                parts.push((
                    side,
                    Part {
                        frame,
                        text: true,
                        fill,
                        text_from,
                        under: true,
                        solid: 1.0,
                        loose: false,
                        file: false,
                    },
                ));
                continue;
            }
            // A bubble has round corners: a field of one colour with square ones is a part of
            // something drawn (a sticker, a photo), unless the edge of the list cuts it.
            let corners = [
                (frame.x0 + 1, frame.y1.saturating_sub(2)),
                (frame.x1.saturating_sub(2), frame.y1.saturating_sub(2)),
                (
                    if frame.x0 < width / 2 {
                        frame.x1.saturating_sub(2)
                    } else {
                        frame.x0 + 1
                    },
                    frame.y0 + 1,
                ),
            ];
            let square = m.round
                && frame.y0 > free_from.max(top) + 1
                && frame.y1 + 1 < bottom
                && corners
                    .iter()
                    .filter(|(x, y)| near(pixel(picture, *x, *y), fill, 6))
                    .count()
                    >= 2;
            match side_of(&frame) {
                Some(_) if square && ground == Ground::Field && frame.width() >= px(70.0) => {}
                Some(side) if frame.width() >= px(70.0) && ground == Ground::Field => {
                    rest.clear(around(&frame));
                    // A photo LINE no longer has is a field of one colour with a small sign
                    // in its middle. Text begins beside the edge of its bubble; one small
                    // thing drawn far from every edge of a large field is no text.
                    let far = px(60.0);
                    let mut sign: Option<Rect> = None;
                    if frame.width().min(frame.height()) >= px(180.0) {
                        // Well inside the round corners of the field, at any density: the
                        // sign is far from every edge anyway.
                        let inset = px(28.0);
                        for y in (frame.y0 + inset..frame.y1.saturating_sub(inset)).step_by(2) {
                            for x in (frame.x0 + inset..frame.x1.saturating_sub(inset)).step_by(2) {
                                if !near(pixel(picture, x, y), fill, 24) {
                                    let seen = sign.get_or_insert(Rect {
                                        x0: x,
                                        y0: y,
                                        x1: x + 1,
                                        y1: y + 1,
                                    });
                                    seen.x0 = seen.x0.min(x);
                                    seen.x1 = seen.x1.max(x + 1);
                                    seen.y0 = seen.y0.min(y);
                                    seen.y1 = seen.y1.max(y + 1);
                                }
                            }
                        }
                    }
                    let gone = sign.is_some_and(|sign| {
                        sign.width().max(sign.height()) <= px(80.0)
                            && sign.x0 >= frame.x0 + far
                            && sign.x1 + far <= frame.x1
                            && sign.y0 >= frame.y0 + far
                            && sign.y1 + far <= frame.y1
                    });
                    // The card of a file is as high as its three lines (four, where the
                    // name takes two), with the sign of the file at the left and nothing
                    // between the sign and the words.
                    let inked = |x0: usize, x1: usize| {
                        (frame.y0 + px(20.0)..frame.y1.saturating_sub(px(20.0)))
                            .filter(|y| {
                                (x0..x1)
                                    .step_by(2)
                                    .any(|x| !near(pixel(picture, x, *y), fill, 24))
                            })
                            .count()
                    };
                    let file = !gone
                        && (px(200.0)..=px(310.0)).contains(&frame.height())
                        && frame.width() >= px(400.0)
                        && inked(frame.x0 + px(40.0), frame.x0 + px(160.0)) >= px(40.0)
                        && inked(frame.x0 + px(174.0), frame.x0 + px(FILE_WORDS)) == 0
                        && inked(frame.x0 + px(FILE_WORDS), frame.x1.saturating_sub(px(24.0)))
                            >= px(60.0);
                    parts.push((
                        side,
                        Part {
                            frame,
                            file,
                            text: !gone,
                            fill,
                            text_from,
                            under: false,
                            solid: 1.0,
                            loose: false,
                        },
                    ));
                }
                // A round button LINE puts beside a photo or a sticker (to pass it on, to
                // keep it) may stand in the middle too: as high as it is wide, and of its
                // one size. A label is wider than it is high.
                _ if ground == Ground::Field
                    && frame.width().abs_diff(frame.height()) <= px(6.0)
                    && (px(72.0)..=px(96.0)).contains(&frame.width()) =>
                {
                    rest.clear(around(&frame));
                }
                // A notice of many words may reach almost from edge to edge: it stands evenly
                // about the middle, as no bubble does, and is no higher than a few lines.
                _ if middle.abs_diff(width / 2) * 25 < width
                    && (frame.x0 * 100 > width * 12
                        || (ground == Ground::Field
                            && middle.abs_diff(width / 2) * 100 < width
                            && frame.width() * 100 >= width * 70
                            && frame.height() <= px(220.0))) =>
                {
                    rest.clear(around(&frame));
                    found.push(Found::Label {
                        frame,
                        fill,
                        ground,
                    });
                }
                _ => {}
            }
        }
        let from = free_from.max(top);
        // On a wallpaper with a picture, what is drawn is told less surely, and what stands
        // by a bubble (its time, how many have read it, the name over it) would join it to
        // what is drawn near it: where those stand is known by the bubble, and is left out.
        if model.is_some() {
            for (side, part) in &parts {
                let frame = part.frame;
                let by_foot = match side {
                    Side::Left => Rect {
                        x0: frame.x1 + 1,
                        y0: frame.y1.saturating_sub(px(52.0)),
                        x1: (frame.x1 + px(146.0)).min(width),
                        y1: frame.y1 + px(6.0),
                    },
                    Side::Right => Rect {
                        x0: frame.x0.saturating_sub(px(146.0)),
                        y0: frame.y1.saturating_sub(px(90.0)),
                        x1: frame.x0.saturating_sub(1),
                        y1: frame.y1 + px(6.0),
                    },
                };
                rest.clear(by_foot);
                let face = Rect {
                    x0: px(25.0),
                    y0: frame.y0.saturating_sub(px(49.0)).max(top),
                    x1: px(96.0),
                    y1: frame.y0 + px(20.0),
                };
                if *side == Side::Left && drawn.share(face) > 0.5 {
                    rest.clear(Rect {
                        x0: beside,
                        y0: frame.y0.saturating_sub(px(58.0)).max(top),
                        x1: width * 8 / 10,
                        y1: frame.y0.saturating_sub(px(6.0)),
                    });
                }
            }
        }
        // The bar that shows how far the list is scrolled stands over the right edge while
        // the list moves and a while after: it is not what joins one thing to the next.
        let clear_of_bar = right_edge.saturating_sub(px(m.bar));
        let rows = runs(
            (from..bottom).map(|y| rest.row_any(y, beside, clear_of_bar)),
            px(12.0),
        );
        for (y0, y1) in rows {
            let (y0, y1) = (y0 + from, y1 + from);
            if y1 - y0 < px(80.0) {
                continue;
            }
            let mut across = runs((beside..width).map(|x| rest.column_any(x, y0, y1)), px(8.0));
            // The bar alone, with nothing of the chat reaching it, is nothing of these rows:
            // taken for their right end, it hid a sticker standing free beside it.
            across.retain(|(a, b)| a + beside < clear_of_bar || b - a > px(14.0));
            let Some((first, last)) = across.first().zip(across.last()) else {
                continue;
            };
            let mut loose = false;
            let (side, (x0, x1)) = if (first.0 + beside).abs_diff(left_edge) <= px(m.within) {
                (Side::Left, (first.0 + beside, first.1 + beside))
            } else if (last.1 + beside).abs_diff(right_edge) <= px(m.within) {
                (Side::Right, (last.0 + beside, last.1 + beside))
            } else {
                // A sticker has nothing around it, and what is drawn of it begins somewhere
                // inside its box: the widest thing of these rows, nearer to one side, and not
                // in the middle, where the words of a label stand. Only where the wallpaper
                // is of one colour is what is drawn known well enough for that.
                let widest = across
                    .iter()
                    .copied()
                    .filter(|(a, b)| b - a >= px(100.0))
                    .max_by_key(|(a, b)| b - a);
                let Some((a, b)) = widest else {
                    continue;
                };
                let (x0, x1) = (a + beside, b + beside);
                let middle = (x0 + x1) / 2;
                loose = true;
                if middle.abs_diff(width / 2) * 10 < width {
                    continue;
                } else if middle < width / 2 && x0 <= left_edge + width / 4 {
                    (Side::Left, (x0, x1))
                } else if middle > width / 2
                    && x1 <= right_edge + px(m.within)
                    && x1 + width / 4 >= right_edge
                {
                    (Side::Right, (x0, x1))
                } else {
                    continue;
                }
            };
            let mut down = runs(
                (y0..y1).map(|y| rest.row_any(y, x0, x1.min(clear_of_bar).max(x0))),
                px(6.0),
            );
            // A name over it is not part of it.
            if side == Side::Left
                && down.len() >= 2
                && down[0].1 - down[0].0 <= px(46.0)
                && down[1].0 - down[0].1 >= px(8.0)
            {
                down.remove(0);
            }
            let Some((start, end)) = down.first().zip(down.last()) else {
                continue;
            };
            let frame = Rect {
                x0,
                y0: y0 + start.0,
                x1,
                y1: y0 + end.1,
            };
            if frame.height() < px(80.0) || frame.width() < px(100.0) {
                continue;
            }
            // On a wallpaper with a picture a few specks that were learned wrongly make a
            // box, too: a sticker is drawn on a good part of its box.
            if loose && model.is_some() && drawn.share(frame) < 0.25 {
                continue;
            }
            parts.push((
                side,
                Part {
                    frame,
                    text: false,
                    fill: wall,
                    text_from: frame.y0,
                    under: false,
                    solid: drawn.share(frame),
                    loose,
                    file: false,
                },
            ));
        }

        // A field inside a card (a preview, a shared contact) is part of the card, not a
        // message of its own: the card reaches past it above and towards the middle.
        let cards: Vec<(Side, Rect)> = parts
            .iter()
            .filter(|(_, part)| !part.text)
            // On a wallpaper with a picture only what is drawn all over is taken for a card:
            // a box around things that were not told apart is none.
            .filter(|(_, part)| model.is_none() || part.solid >= 0.85)
            .map(|(side, part)| (*side, part.frame))
            .collect();
        parts.retain(|(side, part)| {
            !part.text
                || !cards.iter().any(|(of, card)| {
                    let inner = match side {
                        Side::Left => part.frame.x1 + px(20.0) <= card.x1,
                        Side::Right => card.x0 + px(20.0) <= part.frame.x0,
                    };
                    of == side
                        && inner
                        && card.y0 + px(8.0) <= part.frame.y0
                        && part.frame.y1 <= card.y1 + 4
                        && card.x0 <= part.frame.x0 + 4
                        && part.frame.x1 <= card.x1 + 4
                })
        });
        // The time stands beside the foot of a part, outside it; over the time of a message
        // of one's own, how many have read it.
        let beside_foot = |side: Side, part: &Part| {
            let tall = |found: &Rect| found.height() >= px(10.0);
            let strict = || {
                let part = part.frame;
                let foot = part.y1.saturating_sub(px(m.time[0]));
                let rows = (foot.saturating_sub(px(m.time[1])), foot + px(m.time[2]));
                let (x0, x1) = match side {
                    Side::Left => (part.x1 + px(m.time[3]), part.x1 + px(m.time[4])),
                    Side::Right => (
                        part.x0.saturating_sub(px(m.time[4])),
                        part.x0.saturating_sub(px(m.time[3])),
                    ),
                };
                let time = drawn
                    .marked_box(Rect {
                        x0,
                        y0: rows.0,
                        x1,
                        y1: rows.1,
                    })
                    .filter(tall)?;
                let read = (side == Side::Right)
                    .then(|| {
                        drawn.marked_box(Rect {
                            x0,
                            y0: rows.0.saturating_sub(px(m.read)),
                            x1,
                            y1: rows.0,
                        })
                    })
                    .flatten()
                    .filter(tall);
                Some((time, read))
            };
            // The time of a sticker stands beside the foot of its box, which is not seen:
            // somewhere beside the foot of what is drawn or a little under it, the first
            // line of small writing there that stands alone (over the time of one's own,
            // how many have read it: then the second).
            let loose = || {
                let ink = part.frame;
                let (x0, x1) = match side {
                    Side::Left => (ink.x1 + px(4.0), (ink.x1 + px(300.0)).min(width)),
                    Side::Right => (
                        ink.x0.saturating_sub(px(300.0)).max(beside),
                        ink.x0.saturating_sub(px(4.0)),
                    ),
                };
                let (y0, y1) = (
                    ink.y1.saturating_sub(px(60.0)).max(free_from),
                    (ink.y1 + px(110.0)).min(bottom),
                );
                if x1 <= x0 || y1 <= y0 {
                    return None;
                }
                let lines: Vec<Option<Rect>> = runs((y0..y1).map(|y| rest.row_any(y, x0, x1)), 1)
                    .into_iter()
                    .map(|(a, b)| {
                        let small = (px(10.0)..=px(34.0)).contains(&(b - a));
                        rest.marked_box(Rect {
                            x0,
                            y0: y0 + a,
                            x1,
                            y1: y0 + b,
                        })
                        .filter(|line| {
                            small
                                && line.x0 > x0 + 2
                                && line.x1 + 2 < x1
                                && line.width() <= px(m.time[4])
                        })
                    })
                    .collect();
                let first = lines.iter().position(Option::is_some)?;
                let under =
                    lines.get(first + 1).copied().flatten().filter(|next| {
                        lines[first].is_some_and(|line| next.y0 <= line.y1 + px(16.0))
                    });
                match under {
                    Some(time) => Some((time, lines[first])),
                    None => Some((lines[first]?, None)),
                }
            };
            if part.loose {
                return loose();
            }
            // What is drawn of a sticker can end well before its box does: a time that goes
            // on past where one beside a bubble would end is cut off there, and is looked
            // for as that of a sticker.
            let cut = |time: &Rect| {
                let far = px(m.time[4]);
                match side {
                    Side::Left => time.x1 + 1 >= part.frame.x1 + far,
                    Side::Right => time.x0 <= part.frame.x0.saturating_sub(far) + 1,
                }
            };
            match strict() {
                Some((time, _)) if !part.text && cut(&time) => loose().or_else(strict),
                Some(found) => Some(found),
                None if part.text => None,
                None => loose(),
            }
        };
        // The parts of one message stand right under each other. A part with no time beside
        // it is not the last of its message: what follows closely on its side belongs to it.
        parts.sort_by_key(|(_, part)| part.frame.y0);
        type Timed = (Part, Option<(Rect, Option<Rect>)>);
        let mut groups: Vec<(Side, Vec<Timed>)> = Vec::new();
        for (side, mut part) in parts {
            let timed = beside_foot(side, &part);
            // A sticker sent in answer to a message stands under a bubble that holds only
            // what it answers, which has no time: the two are one message, and it says the
            // sticker. (Only where the wallpaper is of one colour is a sticker known well
            // enough for that.)
            let answers = model.is_none()
                && part.loose
                && groups
                    .last()
                    // (That bubble is all there is over it: under a photo with a flat
                    // foot, which looks like a text, a sticker is the next message.)
                    .filter(|(before, group)| *before == side && group.len() == 1)
                    .and_then(|(_, group)| group.last())
                    .is_some_and(|(last, time)| {
                        let gap = (part.frame.y0 + 2).saturating_sub(last.frame.y1);
                        last.text
                            && !last.loose
                            && !last.file
                            && time.is_none()
                            && gap > px(16.0) + 2
                            && gap <= px(100.0)
                    });
            if answers && let Some((_, group)) = groups.last_mut() {
                for (quoted, _) in group.iter_mut() {
                    quoted.under = true;
                }
                group.push((part, timed));
                continue;
            }
            let joins = groups
                .last()
                .filter(|(before, _)| *before == side)
                .and_then(|(_, group)| {
                    let (last, time) = group.last()?;
                    // Parts of one side that reach into each other are one thing drawn.
                    let gap = (part.frame.y0 + 2).saturating_sub(last.frame.y1);
                    let texts = m.texts_apart && last.text && part.text;
                    if gap <= px(m.joins[0]) + 2 && !(texts && !part.under) {
                        return Some(false);
                    }
                    // What hangs under a bubble is of its message.
                    if part.under && m.thread.is_some() && gap <= px(18.0).max(3) + 2 {
                        return Some(true);
                    }
                    // A message never stands without its time. So where a text has none
                    // beside it and something stands as near under it as the next message
                    // would, the two are one message: an address and the card of what lies
                    // behind it, whose foot the time stands beside. Only the text is what
                    // the message says.
                    let near = gap <= px(m.joins[1]) + 2 && !last.loose && !part.loose;
                    let one = last.text && time.is_none() && (model.is_none() || !part.text);
                    (near && one).then_some(true)
                });
            match (joins, groups.last_mut()) {
                (Some(hangs), Some((_, group))) => {
                    // The time of a message stands beside the widest of its parts, at the
                    // foot of the last one.
                    let (x0, x1) = group
                        .iter()
                        .fold((part.frame.x0, part.frame.x1), |(x0, x1), (other, _)| {
                            (x0.min(other.frame.x0), x1.max(other.frame.x1))
                        });
                    let wide = Part {
                        frame: Rect {
                            x0,
                            x1,
                            ..part.frame
                        },
                        ..part.clone()
                    };
                    let timed = beside_foot(side, &wide).or(timed);
                    part.under = part.under || hangs || group.iter().any(|(other, _)| other.under);
                    group.push((part, timed))
                }
                _ => groups.push((side, vec![(part, timed)])),
            }
        }
        for (side, group) in groups {
            let frame = Rect {
                x0: group.iter().map(|(p, _)| p.frame.x0).min().unwrap_or(0),
                y0: group[0].0.frame.y0,
                x1: group.iter().map(|(p, _)| p.frame.x1).max().unwrap_or(0),
                y1: group[group.len() - 1].0.frame.y1,
            };
            let mut message = Message {
                side,
                frame,
                parts: Vec::new(),
                time: None,
                read: None,
                time_sure: false,
                avatar: false,
                sender: None,
            };
            let last = group.iter().rposition(|(_, time)| time.is_some());
            // Where the time of a part stands, whether anything is seen there or not.
            let beside = |part: Rect| {
                let foot = part.y1.saturating_sub(px(m.time[0]));
                let (x0, x1) = match side {
                    Side::Left => (part.x1 + px(m.time[3]), part.x1 + px(m.time[4])),
                    Side::Right => (
                        part.x0.saturating_sub(px(m.time[4])),
                        part.x0.saturating_sub(px(m.time[3])),
                    ),
                };
                (x1 <= width && x1 > x0).then_some(Rect {
                    x0,
                    y0: foot.saturating_sub(px(m.time[1])),
                    x1,
                    y1: foot + px(m.time[2]),
                })
            };
            if let Some(((part, _), (time, read))) =
                last.and_then(|at| Some((&group[at], group[at].1?)))
            {
                // On a wallpaper with a picture what is seen of a time is not the same in
                // every look, and it is read the same only from the same box.
                message.time = if model.is_some() {
                    beside(Rect {
                        x0: frame.x0,
                        x1: frame.x1,
                        ..part.frame
                    })
                } else {
                    Some(time)
                };
                message.time_sure = !part.loose;
                message.read = read;
            } else if let Some((part, _)) = group.last() {
                // Nothing was seen beside it (on a wallpaper with a picture, what is drawn
                // is not always told): where the time of the last part would stand.
                message.time = beside(Rect {
                    x0: frame.x0,
                    x1: frame.x1,
                    ..part.frame
                });
            }
            let mut group: Vec<Part> = group.into_iter().map(|(part, _)| part).collect();
            if let Some(last) = last {
                for later in &mut group[last + 1..] {
                    later.under = true;
                }
            }
            if side == Side::Left {
                let face = Rect {
                    x0: px(m.face[0]),
                    y0: frame.y0.saturating_sub(px(m.face[2])).max(top),
                    x1: px(m.face[1]),
                    y1: frame.y0 + px(m.face[3]),
                };
                // A face is round: on a wallpaper that is not known there, it is told by its
                // rim, where what is inside differs from what is outside all around.
                let rimmed = || {
                    let (cx, cy) = (px(m.rim[0]) as f64, frame.y0 as f64 - m.rim[1] * u);
                    let differ = (0..24)
                        .filter(|step| {
                            let angle = *step as f64 * std::f64::consts::TAU / 24.0;
                            let at = |r: f64| {
                                let x = (cx + r * angle.cos()).round();
                                let y = (cy + r * angle.sin()).round();
                                (x >= 0.0 && y >= top as f64 && (y as usize) < bottom)
                                    .then(|| pixel(picture, x as usize, y as usize))
                            };
                            match (at(m.rim[2] * u), at(m.rim[3] * u)) {
                                (Some(inside), Some(outside)) => !near(inside, outside, 24),
                                _ => false,
                            }
                        })
                        .count();
                    differ >= 18
                };
                message.avatar = drawn.share(face) > 0.5 || (model.is_some() && rimmed());
                // A sticker does not fill its box, whether it was found standing free or at
                // the edge where bubbles begin: its name is not where a bubble's would be.
                let boxless = group[0].loose || (!group[0].text && group[0].solid < 0.9);
                if (boxless && model.is_none()) || group[0].loose {
                    // Over a sticker the name stands by the box that is not seen: the
                    // lowest line of writing above what is drawn, beginning over its left
                    // edge, with a face beside it.
                    let band = Rect {
                        x0: px(m.name[0]),
                        y0: frame.y0.saturating_sub(px(150.0)).max(free_from),
                        x1: width * 8 / 10,
                        y1: frame.y0.saturating_sub(2),
                    };
                    let line = runs(
                        (band.y0..band.y1).map(|y| rest.row_any(y, band.x0, band.x0 + px(60.0))),
                        2,
                    )
                    .into_iter()
                    .rev()
                    .find(|(a, b)| (px(12.0)..=px(40.0)).contains(&(b - a)));
                    message.sender = line.and_then(|(a, b)| {
                        let rows = Rect {
                            y0: band.y0 + a,
                            y1: band.y0 + b,
                            ..band
                        };
                        let across = runs(
                            (rows.x0..rows.x1).map(|x| rest.column_any(x, rows.y0, rows.y1)),
                            px(30.0),
                        );
                        let (begins, ends) = *across.first()?;
                        let beside = Rect {
                            x0: px(m.face[0]),
                            y0: rows.y0.saturating_sub(px(12.0)),
                            x1: px(m.face[1]),
                            y1: rows.y1 + px(30.0),
                        };
                        (begins <= px(24.0) && drawn.share(beside) > 0.5).then_some(Rect {
                            x0: rows.x0 + begins,
                            x1: rows.x0 + ends,
                            ..rows
                        })
                    });
                    message.avatar = message.sender.is_some() || message.avatar;
                } else if message.avatar {
                    let band = Rect {
                        x0: px(m.name[0]),
                        y0: frame.y0.saturating_sub(px(m.name[1])),
                        x1: width * 8 / 10,
                        y1: frame.y0.saturating_sub(px(m.name[2])),
                    };
                    // A name begins over the left edge of the bubble and has no wide gaps:
                    // what is drawn further right is something else.
                    let across = runs(
                        (band.x0..band.x1).map(|x| drawn.column_any(x, band.y0, band.y1)),
                        px(if model.is_some() { 14.0 } else { 30.0 }),
                    );
                    message.sender = across
                        .first()
                        .filter(|(begins, _)| *begins <= px(24.0))
                        .and_then(|(begins, ends)| {
                            drawn.marked_box(Rect {
                                x0: band.x0 + begins,
                                x1: band.x0 + ends,
                                ..band
                            })
                        })
                        .filter(|name| name.height() >= px(10.0))
                        .map(|name| match model {
                            None => name,
                            // The same rows in every look, whatever was seen of the name.
                            Some(_) => Rect {
                                y0: frame.y0.saturating_sub(px(m.name[3])),
                                y1: frame.y0.saturating_sub(px(m.name[4])),
                                ..name
                            },
                        });
                }
            }
            message.parts = group;
            found.push(Found::Message(message));
        }
        // A label whose field is not to be told from the wallpaper (LINE draws none on a
        // wallpaper with a picture, and on a dark one it is as dark): its words stand in the
        // middle, on rows of their own.
        {
            let mut loose = Mask {
                width: rest.width,
                height: rest.height,
                bits: rest.bits.clone(),
            };
            let roomy = |frame: Rect| Rect {
                x0: frame.x0.saturating_sub(4),
                y0: frame.y0.saturating_sub(4),
                x1: frame.x1 + 4,
                y1: frame.y1 + 4,
            };
            for one in &found {
                if let Found::Message(message) = one {
                    loose.clear(roomy(message.frame));
                    for about in [message.time, message.read, message.sender]
                        .into_iter()
                        .flatten()
                    {
                        loose.clear(roomy(about));
                    }
                }
            }
            // The words of a label are light, lighter than what they stand on: what is darker
            // there is something else, or a wallpaper that was learned wrongly.
            let lighter = |words: Rect| {
                let ground = m.pill.then(|| commonest(picture, words));
                let (mut light, mut dark, mut all) = (0, 0, 0);
                for y in words.y0..words.y1 {
                    for x in words.x0..words.x1 {
                        if !loose.bits[y * width + x] {
                            continue;
                        }
                        let under = model.and_then(|model| model.at(x, y)).unwrap_or(wall);
                        let under = ground.unwrap_or(under);
                        let c = pixel(picture, x, y);
                        // The field of a label that is only a little off the wallpaper is
                        // drawn too, as far as this can tell: it is not its words.
                        if ground.is_some() && near(c, under, 8) {
                            continue;
                        }
                        all += 1;
                        if (0..3).all(|k| c[k] as usize + 4 >= under[k] as usize)
                            && (0..3).any(|k| c[k] as usize >= under[k] as usize + m.lighter)
                        {
                            light += 1;
                        }
                        // On a light wallpaper the field of a label is lighter than it and
                        // the words are darker than the field.
                        if (0..3).all(|k| c[k] as usize <= under[k] as usize + 4)
                            && (0..3).any(|k| c[k] as usize + m.lighter / 2 <= under[k] as usize)
                        {
                            dark += 1;
                        }
                    }
                }
                all > 0 && (light * 10 >= all * 8 || (m.pill && dark * 10 >= all * 8))
            };
            let (low, high) = (width * 12 / 100, width * 88 / 100);
            // On a wallpaper with a picture, what is drawn is told less surely, and a speck
            // far from the words would be taken for part of them: there the words of a label
            // are what stands on the rows the middle of the screen is written on, as far to
            // both sides as it goes on without a wide gap.
            let mut bare: Vec<Rect> = Vec::new();
            if model.is_some() {
                let (far_low, far_high) = (width * 3 / 100, width * 97 / 100);
                let (m0, m1) = (width / 2 - px(16.0), width / 2 + px(16.0));
                for (y0, y1) in runs((from..bottom).map(|y| loose.row_any(y, m0, m1)), px(14.0)) {
                    let (y0, y1) = (y0 + from, y1 + from);
                    let across = runs(
                        (far_low..far_high).map(|x| loose.column_any(x, y0, y1)),
                        px(28.0),
                    );
                    let Some((a, b)) = across
                        .into_iter()
                        .map(|(a, b)| (a + far_low, b + far_low))
                        .find(|(a, b)| *a < m1 && *b > m0)
                    else {
                        continue;
                    };
                    if a <= far_low + 2 || b + 2 >= far_high {
                        continue;
                    }
                    let Some(words) = loose.marked_box(Rect {
                        x0: a,
                        y0,
                        x1: b,
                        y1,
                    }) else {
                        continue;
                    };
                    let middle = (words.x0 + words.x1) / 2;
                    if middle.abs_diff(width / 2) * 25 < width
                        && words.width() >= px(40.0)
                        && (px(16.0)..=px(220.0)).contains(&words.height())
                        && loose.share(words) >= 0.08
                        && lighter(words)
                    {
                        bare.push(words);
                    }
                }
            }
            for words in bare {
                let frame = Rect {
                    x0: words.x0.saturating_sub(6),
                    y0: words.y0.saturating_sub(px(14.0)).max(from),
                    x1: words.x1 + 6,
                    y1: (words.y1 + px(14.0)).min(bottom),
                };
                found.push(Found::Label {
                    frame,
                    fill: wall,
                    ground: Ground::Bare,
                });
            }
            let rows = if model.is_some() {
                Vec::new()
            } else {
                runs(
                    (from..bottom).map(|y| loose.row_any(y, low, high)),
                    px(14.0),
                )
            };
            for (y0, y1) in rows {
                let band = Rect {
                    x0: low,
                    y0: y0 + from,
                    x1: high,
                    y1: y1 + from,
                };
                let Some(words) = loose.marked_box(band) else {
                    continue;
                };
                // A notice may be nearly as wide as the screen: where its words run on past
                // the middle part, its ends are looked for further out.
                let (far_low, far_high) = (width * 3 / 100, width * 97 / 100);
                let cut = words.x0 <= low + 2 || words.x1 + 2 >= high;
                let wide = loose.marked_box(Rect {
                    x0: far_low,
                    x1: far_high,
                    ..band
                });
                let words = match wide {
                    Some(wide) if cut => wide,
                    _ => words,
                };
                let middle = (words.x0 + words.x1) / 2;
                if middle.abs_diff(width / 2) * 25 < width
                    && !(cut && (words.x0 <= far_low + 2 || words.x1 + 2 >= far_high))
                    && (cut || (words.x0 > low + 2 && words.x1 + 2 < high))
                    && words.width() >= px(40.0)
                    && (px(16.0)..=px(220.0)).contains(&words.height())
                    && loose.share(words) >= 0.08
                    && lighter(words)
                {
                    // Room over and under the words, as a field would give them.
                    let frame = Rect {
                        x0: words.x0.saturating_sub(6),
                        y0: words.y0.saturating_sub(px(14.0)).max(from),
                        x1: words.x1 + 6,
                        y1: (words.y1 + px(14.0)).min(bottom),
                    };
                    found.push(Found::Label {
                        frame,
                        fill: wall,
                        ground: Ground::Bare,
                    });
                }
            }
        }
        // What is drawn on no bubble and no label, square by square, each with a number for
        // what it shows: what is part of the wallpaper shows the same in the same place after
        // the list has moved, and a photo or a sticker of the chat does not.
        let mut strays = Vec::new();
        for y in (from..bottom.saturating_sub(SQUARE)).step_by(SQUARE) {
            for x in (beside..width.saturating_sub(SQUARE)).step_by(SQUARE) {
                let square = Rect {
                    x0: x,
                    y0: y,
                    x1: x + SQUARE,
                    y1: y + SQUARE,
                };
                let mut mark = 0u64;
                // What LINE lets stand a while after the list has moved (the day floating
                // under the top of the list, the bar at the right edge) stays in its place
                // as a wallpaper would, and is none.
                let fades = y < from + px(m.floats) || x + SQUARE + px(m.fades) > width;
                if !fades && rest.share(square) > 0.25 {
                    // A square of one colour says nothing of where it is: a sticker sent
                    // twice shows the same orange in the same place after the list has
                    // moved, and no wallpaper is behind that.
                    let first = pixel(picture, x, y);
                    let mut varied = false;
                    mark = 0xcbf2_9ce4_8422_2325;
                    for row in y..y + SQUARE {
                        let at = (row * width + x) * 3;
                        let dots = &picture.pixels[at..at + SQUARE * 3];
                        for byte in dots {
                            mark = (mark ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
                        }
                        varied |= dots
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .any(|dot| !near(*dot, first, 6));
                    }
                    mark = if varied { mark | 1 } else { 0 };
                }
                strays.push(mark);
            }
        }
        // What is drawn in the list and belongs to nothing found: little in a chat on a plain
        // wallpaper (a count of reactions, a button), much where the wallpaper has a picture.
        for one in &found {
            let frame = one.frame();
            rest.clear(Rect {
                x0: frame.x0.saturating_sub(px(150.0)),
                y0: frame.y0.saturating_sub(px(62.0)),
                x1: frame.x1 + px(150.0),
                y1: frame.y1 + px(70.0),
            });
        }
        let stray = rest.share(Rect {
            x0: beside,
            y0: from,
            x1: width,
            y1: bottom,
        });
        // What looks like a label inside a message (a field of a map, of a photo) is none.
        let messages: Vec<Rect> = found
            .iter()
            .filter(|one| matches!(one, Found::Message(_)))
            .map(Found::frame)
            .collect();
        found.retain(|one| match one {
            Found::Message(_) | Found::Unread { .. } => true,
            Found::Label { frame, .. } => !messages.iter().any(|message| {
                let middle = (frame.y0 + frame.y1) / 2;
                message.y0 < middle
                    && middle < message.y1
                    && message.x0 < (frame.x0 + frame.x1) / 2
                    && (frame.x0 + frame.x1) / 2 < message.x1
            }),
        });
        // On a wallpaper of one colour, what is drawn large and belongs to nothing found is
        // something the chat holds and this did not make out (a card as wide as the screen,
        // a sticker not told from its ground): it is kept as that, whole ones only.
        // On a wallpaper with a picture, as it was learned, the same holds for what is drawn
        // thickly enough not to be a few specks learned wrongly.
        if model.is_some() || plain >= 0.95 {
            let (x0, x1) = (px(30.0), width.saturating_sub(px(30.0)));
            let drawn_at = |y: usize| rest.row(y, x0, x1).iter().filter(|bit| **bit).count();
            for (a, b) in runs((from..bottom).map(|y| drawn_at(y) >= px(40.0)), px(12.0)) {
                let (y0, y1) = (from + a, from + b);
                let wide = (y0..y1).map(drawn_at).max().unwrap_or(0);
                if y1 - y0 < px(60.0)
                    || wide < px(100.0)
                    || y0 <= from.max(free_from) + px(4.0)
                    || y1 + px(12.0) >= bottom
                {
                    continue;
                }
                if let Some(frame) = rest.marked_box(Rect { x0, y0, x1, y1 }) {
                    if model.is_some() {
                        if frame.height() < px(80.0)
                            || frame.width() < px(100.0)
                            || rest.share(frame) < 0.2
                        {
                            continue;
                        }
                    } else {
                        found.retain(|one| match one {
                            Found::Label { frame: label, .. } => {
                                label.y1 <= frame.y0 || label.y0 >= frame.y1
                            }
                            _ => true,
                        });
                    }
                    found.push(Found::Unread { frame });
                }
            }
        }
        found.sort_by_key(|one| one.frame().y0);
        // A field with a line across it that hangs under a picture of its own width is a
        // card (a poll, an event), not an answer under the message it answers: what stands
        // over the line is what the card says, and is read like the rest.
        for one in &mut found {
            let Found::Message(message) = one else {
                continue;
            };
            for at in 1..message.parts.len() {
                let over = message.parts[at - 1].frame;
                let part = &mut message.parts[at];
                if part.text_from > part.frame.y0
                    && over.x0.abs_diff(part.frame.x0) <= 2
                    && over.x1.abs_diff(part.frame.x1) <= 2
                    && part.frame.y0.abs_diff(over.y1) <= px(6.0)
                {
                    part.text_from = part.frame.y0;
                }
            }
        }
        Self {
            stray,
            strays,
            wall,
            plain,
            top,
            bottom,
            free_from,
            fields: every,
            unit: u,
            strip: px(m.button_strip),
            shade: m.shade,
            to_newest,
            found,
        }
    }
}

/// Where a shade begins that LINE may lay over the last rows of the list, from one edge of
/// the screen to the other: the wallpaper shows through it, much darker. What stands under
/// it is not of the colours of the chat, and is read when the list has moved on.
fn under_a_shade(
    picture: &Picture,
    wall: Colour,
    strip: usize,
    bottom: usize,
    u: f64,
) -> Option<usize> {
    let px = |units: f64| (units * u).round() as usize;
    let width = picture.width as usize;
    if bottom < px(400.0) || wall.iter().all(|part| *part < 60) {
        return None;
    }
    // Neither edge is ever drawn on by a message.
    let edges = |y: usize, colour: Colour| {
        [(0, strip), (width - strip, width)]
            .iter()
            .all(|(x0, x1)| (*x0..*x1).all(|x| near(pixel(picture, x, y), colour, 6)))
    };
    let shade = pixel(picture, strip / 2, bottom - px(10.0));
    if (0..3).any(|i| u16::from(shade[i]) * 2 > u16::from(wall[i])) {
        return None;
    }
    // (The last rows may be of the line over the field a message is written in.)
    let last = bottom - px(6.0);
    let begins = (0..last).rev().find(|y| !edges(*y, shade))? + 1;
    ((px(40.0)..=px(200.0)).contains(&(bottom - begins)) && edges(begins - 1, wall))
        .then_some(begins)
}

/// Whether a field ends in the foot of a card, under a thin line from edge to edge.
fn ends_as_a_card(picture: &Picture, frame: Rect, fill: Colour, u: f64) -> bool {
    line_over_a_foot(picture, frame, fill, u).is_some()
}

/// Where the thin line stands that a field has over its foot, if it ends in one.
fn line_over_a_foot(picture: &Picture, frame: Rect, fill: Colour, u: f64) -> Option<usize> {
    let px = |units: f64| (units * u).round() as usize;
    if frame.height() < px(200.0) {
        return None;
    }
    let across = |y: usize| {
        (frame.x0 + px(8.0)..frame.x1.saturating_sub(px(8.0)))
            .step_by(4)
            .all(|x| !near(pixel(picture, x, y), fill, 4))
    };
    let (from, to) = (frame.y1 - px(116.0), frame.y1 - px(50.0));
    let line = (from..to).find(|y| across(*y))?;
    let foot = (line..to).find(|y| !across(*y)).unwrap_or(to);
    (foot - line <= px(6.0).max(2) && foot_of_a_card(picture, Rect { y0: foot, ..frame }, fill, u))
        .then_some(line)
}

/// Whether the foot of a field under `line` begins with the small coloured sign of a kind of
/// card (a note, a poll, a call). The foot LINE puts under a text it shows only the
/// beginning of has none: there the words "show all" stand where the text begins.
fn foot_has_a_sign(picture: &Picture, frame: Rect, line: usize, fill: Colour, u: f64) -> bool {
    let px = |units: f64| (units * u).round() as usize;
    let spread = |c: Colour| c.iter().max().unwrap_or(&0) - c.iter().min().unwrap_or(&0);
    let grey = spread(fill) <= 12;
    let (x1, y1) = (
        (frame.x0 + px(80.0)).min(frame.x1),
        frame.y1.saturating_sub(px(12.0)),
    );
    (line + px(12.0)..y1)
        .flat_map(|y| (frame.x0 + px(20.0)..x1).map(move |x| (x, y)))
        .map(|(x, y)| pixel(picture, x, y))
        .filter(|c| {
            if grey {
                spread(*c) > 50
            } else {
                // On a coloured bubble words are darker than it; the sign is partly white.
                c.iter().all(|part| *part > 225) && !near(*c, fill, 24)
            }
        })
        .count()
        >= px(4.0).max(3)
}

/// Whether the last line of what a card says ends in the dots LINE puts where it shows no more
/// of it: one sign of three dots, at the edge or, where the next line began a new paragraph,
/// after its last word or alone. A reader of lines may take it for two or three full stops;
/// more of them are somebody's own.
fn ends_in_dots(words: &str) -> bool {
    let words = words.trim_end();
    let said = words.trim_end_matches(['…', '⋯', '‥', '.']);
    let dots: usize = words[said.len()..]
        .chars()
        .map(|c| if c == '.' { 1 } else { 3 })
        .sum();
    (2..=3).contains(&dots)
}

/// Whether the lower part of a bubble with a line across it is the foot of a card: one line
/// high, with a small sign at its right end and nothing for a long way before that.
fn foot_of_a_card(picture: &Picture, frame: Rect, fill: Colour, u: f64) -> bool {
    let px = |units: f64| (units * u).round() as usize;
    if frame.height() > px(110.0) || frame.width() < px(300.0) {
        return false;
    }
    let inked = |x: usize| {
        (frame.y0 + px(12.0)..frame.y1.saturating_sub(px(12.0)))
            .any(|y| !near(pixel(picture, x, y), fill, 48))
    };
    let (from, to) = (frame.x0 + px(24.0), frame.x1.saturating_sub(px(16.0)));
    let Some(last) = (from..to).rev().find(|x| inked(*x)) else {
        return false;
    };
    if last + px(70.0) < frame.x1 {
        return false;
    }
    // The sign, then the room before it.
    let begins = (from..=last)
        .rev()
        .find(|x| !inked(*x))
        .map_or(from, |x| x + 1);
    let empty = (from..begins).rev().take_while(|x| !inked(*x)).count();
    last - begins <= px(36.0) && empty * 4 >= frame.width()
}

/// The lines of text on a field of one colour, from the top down, each as its box in the
/// picture. `step` is about how far one line is below the one before: it only says how small
/// a gap or a stroke is; the lines need not be that far apart.
pub fn lines_of(picture: &Picture, field: Rect, fill: Colour, step: f64) -> Vec<Rect> {
    lines_by(field, step, |x, y| !near(pixel(picture, x, y), fill, 48))
}

/// As [`lines_of`], on any ground: `written` says of a pixel whether it is part of the words.
pub fn lines_by(field: Rect, step: f64, written: impl Fn(usize, usize) -> bool) -> Vec<Rect> {
    let (w, h) = (field.width(), field.height());
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut ink: Vec<bool> = Vec::with_capacity(w * h);
    for y in field.y0..field.y1 {
        for x in field.x0..field.x1 {
            ink.push(written(x, y));
        }
    }
    // What is not the field itself is left out: the wallpaper past its round corners, from
    // each side inwards up to the first pixel of the field, and its frame, where it has one.
    let edge = (w / 12).max(4).min(w);
    for y in 0..h {
        let row = &mut ink[y * w..(y + 1) * w];
        let left = row.iter().position(|i| !*i).unwrap_or(w).min(edge);
        row[..left].fill(false);
        let right = row.iter().rposition(|i| !*i).map_or(0, |at| at + 1);
        row[right.max(w - edge)..].fill(false);
    }
    for x in 0..w {
        let down = (0..h).filter(|y| ink[y * w + x]).count();
        if down * 10 > h * 6 {
            (0..h).for_each(|y| ink[y * w + x] = false);
        }
    }
    let drawn: Vec<usize> = (0..h)
        .map(|y| ink[y * w..(y + 1) * w].iter().filter(|i| **i).count())
        .collect();
    let mut found: Vec<(usize, usize)> = runs(drawn.iter().map(|n| *n > 0), 0)
        .into_iter()
        // What is left of a frame at the edges.
        .filter(|(a, b)| !(b - a <= 3 && (*a == 0 || *b == h)))
        .collect();
    // A gap far smaller than a line is inside one (the dot of an i, the strokes of 二).
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for run in found.drain(..) {
        match merged.last_mut() {
            Some(last) if (run.0 - last.1) as f64 <= 0.12 * step => last.1 = run.1,
            _ => merged.push(run),
        }
    }
    // A low stretch (a stroke, a mark) belongs to the nearer line, if it fits in it.
    let mut lines = merged;
    loop {
        let mut joined = None;
        for (at, run) in lines.iter().enumerate() {
            if (run.1 - run.0) as f64 >= 0.35 * step || lines.len() == 1 {
                continue;
            }
            let mut nearest: Option<(usize, usize)> = None;
            if at > 0 {
                nearest = Some((run.0 - lines[at - 1].1, at - 1));
            }
            if at + 1 < lines.len() {
                let below = (lines[at + 1].0 - run.1, at + 1);
                if nearest.is_none_or(|n| below < n) {
                    nearest = Some(below);
                }
            }
            let Some((gap, other)) = nearest else {
                continue;
            };
            let both = (run.0.min(lines[other].0), run.1.max(lines[other].1));
            if gap as f64 <= 0.3 * step && (both.1 - both.0) as f64 <= 1.25 * step {
                joined = Some((at.min(other), at.max(other), both));
                break;
            }
        }
        match joined {
            Some((keep, drop, both)) => {
                lines[keep] = both;
                lines.remove(drop);
            }
            None => break,
        }
    }
    // Lines that touch: cut where least is drawn, near each even share.
    let mut cut: Vec<(usize, usize)> = Vec::new();
    for (a, b) in lines {
        let high = (b - a) as f64;
        let n = (high / step).round().max(1.0) as usize;
        if high <= 1.6 * step || n == 1 {
            cut.push((a, b));
            continue;
        }
        let mut at = vec![a];
        for k in 1..n {
            let middle = a as f64 + high * k as f64 / n as f64;
            let low = ((middle - step / 4.0) as usize).clamp(a, b - 1);
            let high = ((middle + step / 4.0) as usize).clamp(low + 1, b);
            let least = (low..high).min_by_key(|y| drawn[*y]).unwrap_or(low);
            at.push(least);
        }
        at.push(b);
        cut.extend(at.windows(2).filter(|w| w[1] > w[0]).map(|w| (w[0], w[1])));
    }
    cut.into_iter()
        .filter_map(|(a, b)| {
            let any = |x: &usize| (a..b).any(|y| ink[y * w + *x]);
            let x0 = (0..w).find(any)?;
            let x1 = (0..w).rfind(any)? + 1;
            Some(Rect {
                x0: field.x0 + x0,
                y0: field.y0 + a,
                x1: field.x0 + x1,
                y1: field.y0 + b,
            })
        })
        .collect()
}

/// What of the picture is read for each line: cut in the middle of the gaps to its
/// neighbours, with some room at the ends.
pub fn pieces_of(lines: &[Rect], field: Rect, step: f64) -> Vec<Rect> {
    let room = (step * 0.3) as usize;
    lines
        .iter()
        .enumerate()
        .map(|(at, line)| Rect {
            x0: line.x0.saturating_sub(room).max(field.x0),
            y0: match at {
                0 => line.y0.saturating_sub(room).max(field.y0),
                _ => (lines[at - 1].y1 + line.y0) / 2,
            },
            x1: (line.x1 + room).min(field.x1),
            y1: match lines.get(at + 1) {
                Some(next) => (line.y1 + next.y0) / 2,
                None => (line.y1 + room).min(field.y1),
            },
        })
        .collect()
}

fn wide(ch: char) -> bool {
    ch as u32 >= 0x2E80
}

/// The lines of a message as one text. A line that ends well before the right edge of the
/// widest one was ended by the writer: a line break follows it. Any other was only wrapped
/// by the screen: wrapped lines of Chinese have nothing between them, those of words a space.
/// Whether a line says a time of day and nothing else.
fn only_a_clock(line: &str) -> bool {
    let line = line.trim().replace(['：', '.', ';'], ":");
    // A clock of twelve hours says which half of the day, before or after.
    let lower = line.to_lowercase();
    let mut line = lower.as_str();
    for half in ["am", "pm", "a:m:", "p:m:", "上午", "下午", "午前", "午後"] {
        if let Some(rest) = line.strip_suffix(half).or_else(|| line.strip_prefix(half)) {
            line = rest.trim();
            break;
        }
    }
    match line.split_once(':') {
        Some((hours, minutes)) => {
            (1..=2).contains(&hours.len())
                && minutes.len() == 2
                && hours
                    .chars()
                    .chain(minutes.chars())
                    .all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

pub fn joined(lines: &[(Rect, String)], wrapped: bool) -> String {
    const CLOSING: &str = "./?&=_#%:;,)!]}";
    let lines: Vec<(Rect, &str)> = lines
        .iter()
        .map(|(at, text)| (*at, text.trim()))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    let right = lines.iter().map(|(at, _)| at.x1).max().unwrap_or(0);
    let mut text = String::new();
    let mut before: Option<Rect> = None;
    for (at, line) in lines {
        if let Some(before) = before {
            let (last, first) = (text.chars().last(), line.chars().next());
            if !wrapped || (right - before.x1) as f64 > before.height() as f64 * 1.5 {
                text.push('\n');
            } else if let Some((last, first)) = last.zip(first)
                && !(wide(last) || wide(first) || CLOSING.contains(first))
            {
                text.push(' ');
            }
        }
        text.push_str(line);
        before = Some(at);
    }
    text
}

/// What is said of a chat whose wallpaper is not plain.
const PICTURED: &str = "The background of this chat is not of one colour (it has a picture or \
    runs from one colour into another), and reading from pictures needs a background of one \
    colour. Set a plain colour as the background of this chat in LINE (the chat's own \
    settings; that changes it on this device only, for nobody else), or read this chat with \
    --method screen";

/// Why a chat is not read from pictures: its background is not of one colour. Every such
/// refusal is this error, so that whoever reads many chats can tell it from a failure and
/// list the chats left out for it (or do something about the background and read again).
#[derive(Debug)]
pub struct NotPlain;

impl std::fmt::Display for NotPlain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PICTURED)
    }
}

impl std::error::Error for NotPlain {}
/// Set to try reading chats whose background has a picture, by learning the picture from the
/// list moving over it. An experiment: much is missed or misread there.
const TRY_PICTURED: &str = "GLB_READER_SIGHT_PICTURED";
/// How many pictures a wallpaper is learned from at most, and at least.
const LEARNT_FROM: (usize, usize) = (10, 4);
/// How much of a look on a plain wallpaper belongs to nothing found, at most.
const ASTRAY: f64 = 0.05;
/// The side of the squares what strays is compared by, in pixels.
const SQUARE: usize = 16;
const LIST: &str = "chathistory_message_list";
/// How long a screen that keeps moving is waited for. The effects LINE plays over a chat
/// last a few seconds; a picture that never stops moving is taken as it is after this.
const STILL_WITHIN: Duration = Duration::from_secs(9);
/// How long it is waited for once the last look was waited for in vain: what still moves
/// then is no effect that passes but something in the chat that goes on moving.
const RESTLESS_WITHIN: Duration = Duration::from_millis(2500);
/// How far under the top of the list the day may float that LINE shows while the list moves
/// and a while after, in the units bubbles are measured in.
const FLOATS: f64 = 76.0;
/// Lower than the field of a day or a notice is with one line in it (66 on a phone).
const LABEL: f64 = 56.0;

/// Whether a label is only what the day floating under the top of the list leaves of it:
/// lower than a label with one line is, and right under where that day may stand.
fn half_covered(label: &Rect, from: usize, floats: usize, whole: usize) -> bool {
    label.height() < whole && label.y0 <= from + floats + whole
}

/// What a message says, as far as it was made out.
#[derive(Debug, Clone, PartialEq)]
enum Words {
    Said(String),
    /// The id of what stands in for a message without words.
    Kind(&'static str),
}

/// A message no look showed as a whole so far: the edge of the list cut it, or it stood so
/// near the top that the name over it could not be seen. What each look shows of it is put
/// together here, by where it stands in the chat (a row of the picture less how far the
/// list went in all).
#[derive(Debug, Clone)]
struct Partial {
    side: Side,
    /// From where to where it was seen so far.
    seen: (f64, f64),
    /// Its left and right edge.
    x: (usize, usize),
    /// Where it begins and ends, once a look showed that.
    top: Option<f64>,
    bottom: Option<f64>,
    avatar: bool,
    /// The name over it, once a look showed where it stands: empty if none stands there.
    sender: Option<String>,
    time: Option<String>,
    /// What it says, from a look that showed all of that.
    said: Option<String>,
    /// Where the words begin that are taken for that.
    said_from: Option<f64>,
    kind: Option<&'static str>,
    /// Whether every look showed it as one bubble of text, with nothing but what may hang
    /// under a text (the card of what lies behind an address in it).
    plain: bool,
    /// Where its text ends, if something hangs under it.
    text_to: Option<f64>,
    /// The stretches in which a look could read every line, and the lines read.
    read: Vec<(f64, f64)>,
    lines: Vec<(Rect, String)>,
    /// Where the text ends of which LINE shows only the beginning: over its foot.
    cut_at: Option<f64>,
    /// Whether LINE shows only the beginning of what it says.
    cut: bool,
    /// What it is written with, once that is settled.
    words: Option<Words>,
}

impl Partial {
    fn complete(&self) -> bool {
        self.top.is_some()
            && self.bottom.is_some()
            && (self.side == Side::Right || self.sender.is_some())
    }

    /// The lines of a text put together from several looks, if between them the looks
    /// showed every line in full: each stretch read must reach into the next by a line.
    fn pieced(&self, step: f64, widest: usize) -> Option<String> {
        let (top, bottom) = (self.top?, self.bottom?);
        let mut read = self.read.clone();
        read.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut until = top;
        for (from, to) in read {
            if from > top + 1.0 && from > until - step {
                return None;
            }
            until = until.max(to);
        }
        // Under the text nothing is read: what hangs there is not what the message says.
        if until < self.text_to.unwrap_or(bottom).min(bottom) - 1.0 {
            return None;
        }
        let mut lines = self.lines.clone();
        lines.sort_by_key(|(line, _)| line.y0 + line.y1);
        let mut kept: Vec<(Rect, String)> = Vec::new();
        for (line, text) in lines {
            let middle = (line.y0 + line.y1) as f64 / 2.0;
            // The words of the foot, from a look that did not show it was one, and those of
            // what hangs under the text, from a look that did not show the text over it.
            if self.cut_at.is_some_and(|at| middle > at + DEEP)
                || self.text_to.is_some_and(|to| middle > to + DEEP)
            {
                continue;
            }
            if kept
                .last()
                .is_none_or(|(last, _)| middle - (last.y0 + last.y1) as f64 / 2.0 > step * 0.5)
            {
                kept.push((line, text));
            }
        }
        let wrapped = self.x.1.saturating_sub(self.x.0) + 4 >= widest;
        Some(joined(&kept, wrapped)).filter(|text| !text.is_empty())
    }
}

/// Added to a place in the chat to write it as a row of a picture: places may lie over the
/// top of the picture.
const DEEP: f64 = 1_000_000.0;

/// What shows a chat of LINE and lets it be moved: the one thing that differs between a phone
/// and a window on a computer once the lengths are in [`Measures`].
pub trait Glass {
    fn begin(&mut self) -> Result<()> {
        Ok(())
    }

    fn end(&mut self) {}

    fn today(&self) -> NaiveDate;

    fn utc_offset_minutes(&self) -> Option<i32> {
        None
    }

    /// A picture of the chat as it is drawn right now: of what [`Glass::measures`] measures,
    /// with nothing left of it.
    fn picture(&mut self) -> Result<Picture>;

    /// Whether the picture taken last shows a chat, not something else of LINE.
    fn shows_chat(&mut self) -> bool;

    /// The lengths the chat in such a picture is laid out by.
    fn measures(&mut self, picture: &Picture) -> Measures;

    /// Why a chat shown like that is not read from pictures, if it is not: where the screen
    /// is set up in a way in which what is read was seen to be wrong and nothing told it.
    fn unfit(&mut self, _picture: &Picture) -> Option<String> {
        None
    }

    /// Click at a place of the picture.
    fn tap(&mut self, x: f64, y: f64) -> Result<()>;

    /// As [`Screen::scroll`], the list given by where it is in the picture.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool>;

    /// Go back towards the newest message after the list was moved so many times by 45
    /// hundredths of its height. Each move goes at most four fifths of the list, and the
    /// newest message is where the list ends.
    fn rewind(&mut self, list: Frame, moves: usize) -> Result<()> {
        for _ in 0..(moves * 45).div_ceil(80) + 1 {
            self.scroll(list, -list.height)?;
        }
        Ok(())
    }

    fn reading_chat(&mut self, _title: &str) {}

    /// Whether a list that stands still does so because it is at its end: see
    /// [`Screen::in_place`].
    fn in_place(&mut self) -> bool {
        true
    }

    /// Give the chat a background of one colour, where that was asked for and can be done:
    /// called when the background is found not to be of one colour. Whether it was done;
    /// the chat is judged again then. An error where it was asked for and failed.
    fn make_plain(&mut self, _reader: &mut dyn Recognizer) -> Result<bool> {
        Ok(false)
    }

    fn describe(&self) -> String;
}

/// How large letters may be set on the device for its pictures to be read. Larger, the time
/// beside a message is wider than the place it is looked for in, its first digit is left out
/// (`12:08 PM` becomes `2:08 PM`), and nothing tells it: seen at 1.3 and at 2.0. At 1.15,
/// the largest below those on Android's own scale, every time was right.
const LETTERS_UP_TO: f64 = 1.15;

/// Why the pictures of a phone set up like that are not read, if they are not: where it was
/// seen that what is read is wrong and nothing tells it, or that nothing can be read. Its
/// screen is `width` dots wide, `density` dots to the inch; `letters` is how large letters
/// are set to be, where the device tells.
fn unfit(width: u32, density: f64, letters: Option<f64>) -> Option<String> {
    // Android's large screens begin at 600 points of 1/160 inch. Seen at 800, and not at 508.
    if f64::from(width) * 160.0 / density >= 600.0 {
        return Some(
            "On a screen this wide (a tablet, or a phone turned on its side) LINE shows the \
             list of chats beside the chat, which is not understood from pictures"
                .to_string(),
        );
    }
    letters
        .filter(|letters| *letters > LETTERS_UP_TO + 0.01)
        .map(|letters| {
            format!(
                "Letters are set to {letters} times their size on this device, and from \
                 pictures times are then read wrong. Set the font size in Android's display \
                 settings to its default (up to {LETTERS_UP_TO} is read)"
            )
        })
}

impl Glass for AndroidLine {
    fn unfit(&mut self, picture: &Picture) -> Option<String> {
        let density = self.density().unwrap_or(420.0);
        unfit(picture.width, density, self.font_scale())
    }

    /// The chat to read is open already, and stays open.
    fn begin(&mut self) -> Result<()> {
        AndroidLine::wake(self)
    }

    fn end(&mut self) {
        Screen::end(self)
    }

    fn today(&self) -> NaiveDate {
        Screen::today(self)
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        Screen::utc_offset_minutes(self)
    }

    fn picture(&mut self) -> Result<Picture> {
        AndroidLine::picture(self)
    }

    fn shows_chat(&mut self) -> bool {
        // Which screen of LINE is in front is the one thing asked of the device: a chat and
        // the list of chats are not safely told apart by their looks.
        AndroidLine::shows_chat(self)
    }

    fn measures(&mut self, _picture: &Picture) -> Measures {
        let density = self.density().unwrap_or(420.0);
        Measures::phone(Metrics {
            density,
            status_bar: self
                .status_bar()
                .unwrap_or((24.0 * density / 160.0).round() as usize),
        })
    }

    fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        AndroidLine::tap(self, x, y)
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        Screen::scroll(self, list, distance)
    }

    fn reading_chat(&mut self, title: &str) {
        Screen::reading_chat(self, title)
    }

    fn describe(&self) -> String {
        Screen::describe(self)
    }
}

/// LINE on an Android device, read from pictures of its screen alone.
pub type SightPhone = Sight<AndroidLine>;

/// A chat of LINE read from pictures alone, of whatever shows it.
pub struct Sight<G: Glass> {
    phone: G,
    recognizer: Box<dyn Recognizer>,
    /// The lengths the chat is laid out by, and the size of the picture they were told for.
    metrics: Option<(Measures, (u32, u32))>,
    /// Where the elements of the latest reading are, by handle.
    frames: Vec<Frame>,
    /// The lowest bubble with text seen so far: it holds one line, and tells how far the
    /// lines of the chat are apart.
    lowest: usize,
    /// The colours the bubbles of each side had so far (left, right), with how many.
    fills: [Vec<(Colour, usize)>; 2],
    /// How far lines of texts were seen apart while reading, until `pitch` is settled.
    apart: Vec<f64>,
    /// How far the lines of the chat are apart, measured on texts of several lines.
    pitch: Option<f64>,
    /// The latest picture, as long as nothing was done to the screen since.
    latest: Option<(Instant, Picture)>,
    /// What each row of the list showed in the look before, as a number (see [`marks`]),
    /// and how far the list had moved between that look and the latest, told by them.
    marks: Vec<u64>,
    moved: Option<f64>,
    /// How far the list was asked to go since the last look.
    asked: Option<f64>,
    /// What strayed in the look before, and in how many looks in a row much of it stood in
    /// the same place though the list had moved.
    strays: Vec<u64>,
    fixed: usize,
    /// Whether the wallpaper of the chat being read was looked into, and what it is where
    /// it is not plain.
    judged: bool,
    wallpaper: Option<Wallpaper>,
    /// The rows of the screen the list is in, once known: what moves elsewhere (an
    /// advertisement over the list) is not waited for.
    list_rows: Option<(usize, usize)>,
    /// Whether the latest picture was taken while the day LINE shows over the top of a list
    /// that has just moved may still have stood there: what begins under it is left for
    /// the next look.
    early: bool,
    /// Whether the last look was taken while something still moved: see
    /// [`RESTLESS_WITHIN`].
    restless: bool,
    /// How far the list went in all since the chat was begun, as far as the pictures told:
    /// a row of the picture less this is a place in the chat.
    travel: f64,
    /// Where the messages stood that a look showed whole.
    wholes: Vec<(f64, f64)>,
    /// After a look whose pictures did not tell how far the list had gone, until the
    /// reader of the rows tells it: the messages that look showed whole.
    drifting: Option<Vec<(f64, f64)>>,
    /// The messages no look showed whole so far.
    partials: Vec<Partial>,
    /// How many messages were not seen whole and could not be put together either: each
    /// is written without its words or may be missing.
    lost: usize,
    /// The texts LINE showed only the beginning of: see [`line_over_a_foot`].
    cut: std::collections::HashSet<String>,
    /// What the latest look was taken apart into.
    seen: Option<Layout>,
    /// The picture of that look, for whoever keeps the screens.
    shown: Option<Picture>,
    /// Whether this chat was given a background of one colour already, or that was tried.
    made_plain: bool,
    /// The looks whose place in the chat was known, for finding the place of a look again
    /// that the look before it does not tell: see [`stands_at`].
    stood: Vec<Stood>,
    /// Which stretch of the chat the list is in: one in which every look's place is known
    /// against the others'. A new one begins where the list was lost.
    stretch: u32,
    /// How many stretches were begun in this chat.
    stretches: u32,
    /// How many looks were taken, and how long taking the pictures and reading them took.
    looks: usize,
    picturing: Duration,
    reading: Duration,
}

/// How many looks back a look is found again by: the list is moved back a few times after
/// a look that could not be followed, no further. Looks from long before are not asked: in
/// a chat of many photos alike, some look of all would always seem to show the same.
const RECENT: usize = 12;

/// A look whose place was known: the stretch it was in, how far the list had gone then, and
/// what each of its rows showed.
struct Stood {
    stretch: u32,
    travel: f64,
    marks: Vec<u64>,
}

impl<G: Glass> Sight<G> {
    /// What shows the chat.
    #[cfg(test)]
    pub(crate) fn glass(&self) -> &G {
        &self.phone
    }

    pub fn new(phone: G, recognizer: Box<dyn Recognizer>) -> Self {
        Self {
            phone,
            recognizer,
            metrics: None,
            frames: Vec::new(),
            lowest: 0,
            fills: [Vec::new(), Vec::new()],
            apart: Vec::new(),
            pitch: None,
            latest: None,
            marks: Vec::new(),
            moved: None,
            strays: Vec::new(),
            fixed: 0,
            judged: false,
            wallpaper: None,
            list_rows: None,
            early: false,
            restless: false,
            travel: 0.0,
            asked: None,
            wholes: Vec::new(),
            drifting: None,
            partials: Vec::new(),
            lost: 0,
            cut: std::collections::HashSet::new(),
            seen: None,
            shown: None,
            made_plain: false,
            stood: Vec::new(),
            stretch: 0,
            stretches: 0,
            looks: 0,
            picturing: Duration::ZERO,
            reading: Duration::ZERO,
        }
    }

    /// What the latest look at the rows of the list was taken apart into: boxes, no words.
    pub fn seen(&self) -> Option<&Layout> {
        self.seen.as_ref()
    }

    /// The lengths the chat in a picture is laid out by: asked once for pictures of a size.
    fn measures(&mut self, picture: &Picture) -> Measures {
        let size = (picture.width, picture.height);
        match &self.metrics {
            Some((measures, of)) if *of == size => measures.clone(),
            _ => {
                let measures = self.phone.measures(picture);
                self.metrics = Some((measures.clone(), size));
                measures
            }
        }
    }

    /// A picture of the screen once it stands still: the same twice in a row. What moves
    /// (a sticker, the effect LINE plays over the chat for a greeting) hides what is under
    /// it, so it is waited for, but not without end: see [`STILL_WITHIN`].
    fn still(&mut self) -> Result<Picture> {
        if let Some((at, picture)) = self.latest.take()
            && at.elapsed() < Duration::from_millis(300)
        {
            return Ok(picture);
        }
        let began = Instant::now();
        self.early = false;
        let mut before = self.phone.picture()?;
        let mut taken = 1;
        let within = if self.restless {
            RESTLESS_WITHIN
        } else {
            STILL_WITHIN
        };
        self.restless = true;
        while began.elapsed() < within {
            std::thread::sleep(Duration::from_millis(80));
            let now = self.phone.picture()?;
            taken += 1;
            if let Some(all) = self.same_list(&now, &before) {
                self.early = !all;
                self.restless = false;
                break;
            }
            before = now;
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            if self.restless {
                eprintln!("sight: the screen kept moving");
            }
            eprintln!(
                "sight: still after {taken} pictures, {} ms",
                began.elapsed().as_millis()
            );
        }
        self.picturing += began.elapsed();
        Ok(before)
    }

    /// Look into the wallpaper of the chat before it is read: move the list a little, and
    /// see whether anything stays where it was. On a plain wallpaper nothing does. Where
    /// something does, the list is moved further, and what stays is learned as the wallpaper.
    /// The list is moved back towards the newest message afterwards.
    fn judge(&mut self, list: Frame) -> Result<()> {
        self.judged = true;
        self.wallpaper = None;
        let mut learning = Wallpaper::default();
        let mut before: Option<Layout> = None;
        let mut pictured = false;
        let mut stayed_in_a_row = 0;
        let mut moved = 0usize;
        let mut wall = [0; 3];
        let mut pitches: Vec<f64> = Vec::new();
        let mut worst = (1.0f64, 0.0f64);
        let mut sure = false;
        for look in 0..LEARNT_FROM.0 {
            let picture = self.still()?;
            if look == 0
                && let Some(why) = self.phone.unfit(&picture)
            {
                anyhow::bail!("{why}. Without `--method picture` the chat can be read as it is");
            }
            let metrics = self.measures(&picture);
            let flat = Layout::by(&picture, &metrics, None);
            wall = flat.wall;
            // How far the lines of a text are apart, where texts of several lines are seen.
            let u = metrics.unit;
            for one in &flat.found {
                let Found::Message(message) = one else {
                    continue;
                };
                for part in message.parts.iter().filter(|p| p.text) {
                    let field = Rect {
                        y0: part.text_from,
                        ..part.frame
                    };
                    let lines = lines_of(&picture, field, part.fill, 56.0 * u);
                    for pair in lines.windows(2) {
                        let apart = (pair[1].y0 as f64 + pair[1].y1 as f64
                            - pair[0].y0 as f64
                            - pair[0].y1 as f64)
                            / 2.0;
                        if (44.0 * u..=90.0 * u).contains(&apart) {
                            pitches.push(apart);
                        }
                    }
                }
            }
            self.list_rows = Some((flat.free_from.max(flat.top), flat.bottom));
            // Where one look does not tell a plain background surely (a picture may leave the
            // edge of the list plain), it is told by what stays in all the looks.
            sure = !metrics.pictures;
            worst = (worst.0.min(flat.plain), worst.1.max(flat.stray));
            // A picture in the background shows at the edge of the list, or stays where it
            // is while the list moves. That something stayed is believed when it did so
            // twice in a row: once, it may be the same sticker sent twice.
            let stayed = before
                .as_ref()
                .is_some_and(|before| stays(&before.strays, &flat.strays));
            stayed_in_a_row = if stayed { stayed_in_a_row + 1 } else { 0 };
            pictured |= flat.plain < 0.9 || stayed_in_a_row >= 2;
            // A background with a picture is not read unless that was asked for: said at
            // once, with the list put back where it was.
            if pictured && !sure && std::env::var_os(TRY_PICTURED).is_none() {
                self.latest = None;
                self.phone.rewind(list, moved)?;
                return Err(NotPlain.into());
            }
            learning.add(&picture, &flat);
            before = Some(flat);
            if (look >= 1 && !pictured && !stayed && !sure) || look + 1 == LEARNT_FROM.0 {
                break;
            }
            self.latest = None;
            self.phone.scroll(list, (list.height * 0.45).round())?;
            moved += 1;
        }
        self.latest = None;
        self.phone.rewind(list, moved)?;
        // What the list showed before it was moved about says nothing of the look to come.
        self.marks.clear();
        self.moved = None;
        // Reading kept looks again: how far the lines were apart when they were taken, since
        // the pictures it was measured on then are not among them.
        if let Some(kept) = std::env::var("GLB_READER_SIGHT_PITCH")
            .ok()
            .and_then(|pitch| pitch.parse::<f64>().ok())
        {
            self.pitch = Some(kept);
        }
        if self.pitch.is_none() && pitches.len() >= 3 {
            pitches.sort_by(f64::total_cmp);
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!("sight: lines apart {pitches:?}");
            }
            self.pitch = Some(pitches[pitches.len() / 2].round());
            if let Some(kept) = std::env::var_os("GLB_READER_SIGHT_KEEP") {
                let kept = std::path::PathBuf::from(kept);
                let _ = std::fs::create_dir_all(&kept);
                let _ = std::fs::write(
                    kept.join("pitch"),
                    format!("{}\n", pitches[pitches.len() / 2].round()),
                );
            }
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!(
                    "sight: lines {} apart, by {} of them",
                    pitches[pitches.len() / 2].round(),
                    pitches.len()
                );
            }
        }
        if pictured || sure {
            learning.settle();
            let learns = !sure;
            let (known, like) = (learning.known(), learning.like(wall, 12));
            let plain = if learns {
                learning.plain(wall)
            } else if learning.shots() < LEARNT_FROM.1 {
                // A chat too short to move: all of it is in view, and nothing tells what is
                // behind its messages. It is plain only if next to nothing beside them is of
                // another colour or belongs to no message.
                worst.0 >= 0.9 && worst.1 <= 0.01 && known >= 0.5 && like >= 0.9975
            } else {
                // What stayed in its place for some looks (a photo higher than the list, cards
                // drawn alike) leaves a little of another colour in what was learned of a
                // plain wallpaper; a picture leaves more, and much that belongs to no message.
                known >= 0.5 && (like >= 0.995 || (like >= 0.95 && worst.1 <= ASTRAY))
            };
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!(
                    "sight: wallpaper learned from {} pictures, known {:.2}, of one colour {:.4}, \
                     least plain {:.3}, most astray {:.4}",
                    learning.shots(),
                    learning.known(),
                    learning.like(wall, 12),
                    worst.0,
                    worst.1,
                );
            }
            if let Some(kept) = std::env::var_os("GLB_READER_SIGHT_KEEP") {
                let kept = std::path::PathBuf::from(kept);
                let _ = std::fs::create_dir_all(&kept);
                let _ = std::fs::write(kept.join("wallpaper.ppm"), learning.as_ppm());
            }
            if !learns {
                if !plain {
                    // Once, where it was asked for: the chat is given a colour through
                    // LINE's own window, and judged anew.
                    if !self.made_plain {
                        self.made_plain = true;
                        if self.phone.make_plain(self.recognizer.as_mut())? {
                            self.latest = None;
                            self.metrics = None;
                            return self.judge(list);
                        }
                    }
                    return Err(NotPlain.into());
                }
                return Ok(());
            }
            if learning.shots() < LEARNT_FROM.1 || learning.known() < 0.6 {
                return Err(NotPlain.into());
            }
            if !plain {
                self.wallpaper = Some(learning);
            }
        }
        Ok(())
    }

    /// Whether two pictures show the same where the list is (everywhere, as long as it is
    /// not known where the list is): `Some(true)` if so. `Some(false)` if they differ only
    /// where LINE lets things fade for seconds after the list has moved and nothing of the
    /// chat is told: the strip under the top of the list, where the day floats, and the
    /// bar at the right edge that shows how far the list is scrolled.
    fn same_list(&self, one: &Picture, other: &Picture) -> Option<bool> {
        if one.width != other.width || one.height != other.height {
            return None;
        }
        let width = one.width as usize * 3;
        let (from, to) = self.list_rows.unwrap_or((0, one.height as usize));
        if one.pixels.get(from * width..to * width)?
            == other.pixels.get(from * width..to * width)?
        {
            return Some(true);
        }
        let (Some((metrics, _)), Some(_)) = (&self.metrics, self.list_rows) else {
            return None;
        };
        let px = |length: f64| (length * metrics.unit).round() as usize;
        let (under, short) = (
            from + px(metrics.floats),
            width.checked_sub(px(metrics.fades) * 3)?,
        );
        (under < to
            && (under..to).all(|y| {
                one.pixels.get(y * width..y * width + short)
                    == other.pixels.get(y * width..y * width + short)
            }))
        .then_some(false)
    }

    fn node(&mut self, role: Role, id: &str, value: String, at: Rect, children: Vec<Node>) -> Node {
        self.node_at(role, id, value, at.frame(), children)
    }

    fn node_at(
        &mut self,
        role: Role,
        id: &str,
        value: String,
        frame: Frame,
        children: Vec<Node>,
    ) -> Node {
        self.frames.push(frame);
        Node {
            role,
            native_role: format!("View#{id}"),
            label: String::new(),
            value,
            frame,
            handle: self.frames.len() - 1,
            children,
        }
    }

    /// Where the list went is not known: what was seen of messages in parts cannot be laid
    /// to what comes now, and such a message may be missing. What is looked at from here
    /// on is another stretch of the chat, until a look shows where it lies to the others.
    fn adrift(&mut self) {
        self.forget();
        self.stretches += 1;
        self.stretch = self.stretches;
    }

    /// What was seen of messages in parts and where whole ones stood is of no use where
    /// the list stands now.
    fn forget(&mut self) {
        if self.partials.iter().any(|part| part.words.is_none()) {
            self.lost += 1;
        }
        self.partials.clear();
        self.wholes.clear();
    }

    /// Where the list stands by a look taken earlier, if one shows part of what is in
    /// view now: the stretch and how far the list had gone there. The latest looks first;
    /// `others` asks only looks of other stretches than the one the list is in.
    fn stands_by(&self, now: &[u64], others: bool) -> Option<(u32, f64)> {
        for stood in self
            .stood
            .iter()
            .rev()
            .take(RECENT)
            .filter(|stood| !others || stood.stretch != self.stretch)
        {
            match laid_over(&stood.marks, now) {
                Over::At(moved) => return Some((stood.stretch, stood.travel + moved)),
                // What is in view lies over a look in several ways: it would over others
                // as well, and none of them says where it is.
                Over::Unsure => return None,
                Over::Apart => {}
            }
        }
        None
    }

    /// Keep this look for finding the place of later ones, its place being known.
    fn stood_here(&mut self) {
        if self.stood.len() >= RECENT {
            self.stood.remove(0);
        }
        self.stood.push(Stood {
            stretch: self.stretch,
            travel: self.travel,
            marks: self.marks.clone(),
        });
    }

    /// The row of a message that was put together from parts, where it stands now.
    fn row_of(&mut self, known: usize, width: f64, u: f64) -> Node {
        let part = self.partials[known].clone();
        let top = part.top.unwrap_or(part.seen.0) + self.travel;
        let high = part.bottom.unwrap_or(part.seen.1) + self.travel - top;
        let bubble = Frame {
            x: part.x.0 as f64,
            y: top,
            width: part.x.1.saturating_sub(part.x.0) as f64,
            height: high,
        };
        let mut inside = Vec::new();
        inside.push(self.node_at(Role::Other, part.side.told(), String::new(), bubble, vec![]));
        if part.avatar {
            let face = Frame {
                x: 21.0 * u,
                y: top - 49.0 * u,
                width: 79.0 * u,
                height: 79.0 * u,
            };
            inside.push(self.node_at(
                Role::Other,
                "chat_ui_row_thumbnail",
                String::new(),
                face,
                vec![],
            ));
        }
        if let Some(name) = part.sender.filter(|name| !name.is_empty()) {
            let over = Frame {
                y: top - 49.0 * u,
                height: 40.0 * u,
                ..bubble
            };
            inside.push(self.node_at(Role::Text, "chat_ui_row_sender", name, over, vec![]));
        }
        let words = match part.words {
            Some(Words::Kind(kind)) => {
                self.node_at(Role::Other, kind, String::new(), bubble, vec![])
            }
            Some(Words::Said(text)) => {
                self.node_at(Role::Text, "chat_ui_message_text", text, bubble, vec![])
            }
            None => self.node_at(
                Role::Text,
                "chat_ui_message_text",
                UNREAD.to_string(),
                bubble,
                vec![],
            ),
        };
        inside.push(self.node_at(
            Role::Other,
            "chat_ui_row_message_layout",
            String::new(),
            bubble,
            vec![words],
        ));
        if let Some(time) = part.time {
            let beside = Frame {
                y: top + high - 40.0 * u,
                height: 40.0 * u,
                ..bubble
            };
            inside.push(self.node_at(Role::Text, "chat_ui_row_timestamp", time, beside, vec![]));
        }
        let row = Frame {
            x: 0.0,
            y: top,
            width,
            height: high,
        };
        self.node_at(
            Role::Row,
            "chat_ui_row_swipeable_framelayout",
            String::new(),
            row,
            inside,
        )
    }

    /// The fields of a look that were taken for bubbles of text and are pictures of text.
    fn pictured(
        &self,
        picture: &Picture,
        layout: &Layout,
        metrics: &Measures,
        step: f64,
        whole: &dyn Fn(&Rect) -> bool,
    ) -> Vec<Rect> {
        let bubble = blocks::Bubble::of(metrics);
        let mut pictured = Vec::new();
        for one in &layout.found {
            let Found::Message(message) = one else {
                continue;
            };
            for part in message
                .parts
                .iter()
                .filter(|p| p.text && !p.under && !p.file)
            {
                let field = Rect {
                    y0: part.text_from,
                    ..part.frame
                };
                // How far the lines of the chat are apart is known once it was measured.
                let small =
                    self.pitch.is_some() && blocks::small_writing(picture, field, part.fill, step);
                // An edge the list cuts is not the bubble's, and neither is one that something
                // over the list cuts (the newest message shown over the bottom, a notice
                // over the top): so the upper or the lower edge alone tells nothing.
                let sides = match bubble {
                    Some(bubble) if whole(&part.frame) => blocks::drawn_to_the_edge(
                        picture,
                        part.frame,
                        part.fill,
                        &bubble,
                        metrics.unit,
                    ),
                    _ => [false; 3],
                };
                let edge = sides[0] || (sides[1] && sides[2] && part.text_from == part.frame.y0);
                if small || edge {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        eprintln!(
                            "sight: a field of {}x{} at {} is a picture of text (small {small}, to the edge {sides:?})",
                            part.frame.width(),
                            part.frame.height(),
                            part.frame.y0
                        );
                    }
                    pictured.push(part.frame);
                }
            }
        }
        pictured
    }

    /// How far the lines of the chat are apart, by the lowest bubble seen: a bubble with one
    /// line is as high as the line and the room over and under it.
    fn step(&self, metrics: &Measures) -> f64 {
        let u = metrics.unit;
        if let Some(pitch) = self.pitch {
            return pitch;
        }
        // Until lines were measured, the lowest bubble says it, where it says something
        // clearly other than what LINE draws by default: a bubble of one line is not always
        // as much higher than its line, and a guess a little off cuts the lines worse than
        // the default does.
        let usual = 56.0 * u;
        match self.lowest {
            0 => usual,
            lowest => {
                let guess = (lowest as f64 - 37.0 * u).max(20.0 * u);
                if (0.8 * usual..=1.25 * usual).contains(&guess) {
                    usual
                } else {
                    guess
                }
            }
        }
    }

    /// The rows of the list as elements, read from a picture.
    fn rows(
        &mut self,
        picture: &Picture,
        layout: &Layout,
        wallpaper: Option<&Wallpaper>,
    ) -> Result<Vec<Node>> {
        let metrics = self.measures(picture);
        let u = metrics.unit;
        let px = |length: f64| (length * u).round() as usize;
        // How far the lines are apart is told by a bubble with one line, the lowest there is,
        // and is kept once known: lines cut another way read another way, and what was read
        // before would not be found again.
        let one_line = layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Message(message) => Some(message),
                Found::Label { .. } | Found::Unread { .. } => None,
            })
            .flat_map(|message| message.parts.iter())
            .filter(|p| p.text && !p.under && p.text_from == p.frame.y0)
            .map(|p| p.frame.height())
            .filter(|high| (px(metrics.one_line[0])..=px(metrics.one_line[1])).contains(high))
            .min();
        if let Some(high) = one_line {
            let known = match self.lowest {
                0 => px(metrics.one_line[2]),
                lowest => lowest,
            };
            // The same but for a pixel or two is the same.
            if high.abs_diff(known) * 10 > known && (self.lowest == 0 || high < self.lowest) {
                self.lowest = high;
            }
        }
        let step = self.step(&metrics);
        let from = layout.free_from.max(layout.top);
        // What the edge of the list cuts off is not whole: it is read when it is.
        // (An announcement over the top of the list ends in round corners: it is told at the
        // edge of the screen, and reaches further down in the middle, where the messages
        // are. A bubble that begins right there goes on under it.)
        let under = if self.early {
            px(metrics.floats)
        } else if layout.free_from > layout.top {
            px(16.0)
        } else {
            px(6.0)
        };
        // A bubble that the bottom of the list cuts ends a few dots over where the list is
        // found to end; the newest message of a chat stands well clear of it.
        let whole = |frame: &Rect| frame.y0 > from + under && frame.y1 + px(20.0) < layout.bottom;

        // The bubbles of one side are all of one colour. A field of another colour, once
        // that colour is known well, is no bubble: a photo with a flat ground.
        for one in &layout.found {
            let Found::Message(message) = one else {
                continue;
            };
            let side = &mut self.fills[usize::from(message.side == Side::Right)];
            for part in message.parts.iter().filter(|p| p.text) {
                match side.iter_mut().find(|(fill, _)| near(*fill, part.fill, 10)) {
                    Some((_, seen)) => *seen += 1,
                    None => side.push((part.fill, 1)),
                }
            }
        }
        let fills = self.fills.clone();
        // Nor is a field of the colour of the bubbles that is not laid out like one: a
        // picture of text. See [`blocks`].
        let pictured = self.pictured(picture, layout, &metrics, step, &whole);
        // The words of a card (a poll, an event) stand on its own white under its picture,
        // dark as the bubbles of the chat may be: its foot tells it from a photo.
        let mut cards: Vec<Rect> = Vec::new();
        for one in &layout.found {
            let Found::Message(message) = one else {
                continue;
            };
            for pair in message.parts.windows(2) {
                let (over, words) = (pair[0].frame, &pair[1]);
                if words.text
                    && !words.under
                    && over.x0.abs_diff(words.frame.x0) <= 2
                    && over.x1.abs_diff(words.frame.x1) <= 2
                    && words.frame.y0.abs_diff(over.y1) <= px(6.0)
                    && ends_as_a_card(picture, words.frame, words.fill, u)
                {
                    cards.push(words.frame);
                }
            }
        }
        let odd = |side: Side, part: &Part| {
            if cards.contains(&part.frame) && !pictured.contains(&part.frame) {
                return false;
            }
            let side = &fills[usize::from(side == Side::Right)];
            let most = side.iter().map(|(_, seen)| *seen).max().unwrap_or(0);
            let own = side
                .iter()
                .find(|(fill, _)| near(*fill, part.fill, 10))
                .map_or(0, |(_, seen)| *seen);
            part.text && (pictured.contains(&part.frame) || (most >= 12 && own * 8 <= most))
        };

        // Of a message the edge of the list cuts, or one so near the top that the name over
        // it could not be seen, what is in view is kept until other looks have shown the
        // rest: unless a look showed all of it before.
        let travel = self.travel;
        let place = |y: usize| y as f64 - travel;
        let room = px(10.0) as f64;
        #[derive(Clone, Copy)]
        enum Plan {
            Whole,
            /// In view in part: whether its top is, its bottom, and whether the name over
            /// it is waited for.
            Part(bool, bool, bool),
            /// A part of a message that is put together already.
            Again(usize),
            Skip,
        }
        let plans: Vec<Plan> = layout
            .found
            .iter()
            .map(|one| {
                let frame = one.frame();
                let Found::Message(message) = one else {
                    return if whole(&frame) {
                        Plan::Whole
                    } else {
                        Plan::Skip
                    };
                };
                let top = frame.y0 > from + under;
                let bottom = frame.y1 + px(20.0) < layout.bottom;
                // So near the edge that a name over it would be half under it, or not in
                // view at all: who sent it is not to be told yet.
                let over = if message
                    .parts
                    .iter()
                    .any(|p| p.loose || (!p.text && p.solid < 0.9))
                {
                    152.0
                } else {
                    62.0
                };
                let waits = message.side == Side::Left && frame.y0 < from + px(over);
                if top && bottom && !waits {
                    return Plan::Whole;
                }
                // Too near the lower edge for what may hang under it to be in view, but
                // its lowest part is one a look before gave as a message of its own, to
                // the dot (that look had the rest of it under what lies over the list, or
                // cut by the upper edge): then all of it is in view here, with the face
                // and the name that part was given without.
                let ends = |part: &Part| {
                    let (y0, y1) = (place(part.frame.y0), place(part.frame.y1));
                    self.wholes
                        .iter()
                        .any(|whole| (whole.0 - y0).abs() < 3.0 && (whole.1 - y1).abs() < 3.0)
                };
                if top
                    && !waits
                    && wallpaper.is_none()
                    && self.drifting.is_none()
                    && frame.y1 < layout.bottom
                    && message.parts.len() > 1
                    && message.parts.last().is_some_and(ends)
                {
                    return Plan::Whole;
                }
                // Nor where it is not known yet how far the list went: the next look tells.
                if wallpaper.is_some() || self.drifting.is_some() {
                    return Plan::Skip;
                }
                let seen = (place(frame.y0), place(frame.y1));
                let shared = |other: (f64, f64)| seen.1.min(other.1) - seen.0.max(other.0);
                if self
                    .wholes
                    .iter()
                    .any(|other| shared(*other) * 2.0 > seen.1 - seen.0)
                {
                    return Plan::Skip;
                }
                let known = self
                    .partials
                    .iter()
                    .position(|part| part.side == message.side && shared(part.seen) > room);
                match known {
                    Some(known) if self.partials[known].words.is_some() => Plan::Again(known),
                    // The list is moved towards its beginning: what its lower edge cuts
                    // was in view before. Where nothing is known of it from then, the look
                    // before saw something else there, and this is no message of its own
                    // (a day and the top of a photo under it, taken for one thing).
                    None if top && !bottom => Plan::Skip,
                    _ => Plan::Part(top, bottom, waits),
                }
            })
            .collect();

        // Everything to be read, asked for at once.
        enum What {
            /// A line of a text: of which thing found, and its box.
            Line(usize, Rect),
            Time(usize),
            Sender(usize),
        }
        // The texts of this look that end in a foot: from which row, and
        // whether it is the foot of a text shown only in part (not that of a card).
        let mut feet: Vec<Option<(usize, bool)>> = vec![None; layout.found.len()];
        let mut exact: Vec<(What, Rect)> = Vec::new();
        let mut roomy: Vec<(What, Rect)> = Vec::new();
        for (at, one) in layout.found.iter().enumerate() {
            let (top, bottom, waits) = match plans[at] {
                Plan::Whole => (true, true, false),
                Plan::Part(top, bottom, waits) => (top, bottom, waits),
                Plan::Again(_) | Plan::Skip => continue,
            };
            let parted = !matches!(plans[at], Plan::Whole);
            match one {
                Found::Unread { .. } => {}
                Found::Label {
                    frame,
                    fill,
                    ground,
                } => {
                    // The words of a label are what is not its ground.
                    let lines = match (ground, wallpaper) {
                        (Ground::Field, _) | (_, None) => lines_of(picture, *frame, *fill, step),
                        (Ground::Shade, Some(model)) => lines_by(*frame, step, |x, y| {
                            model.at(x, y).is_some_and(|under| {
                                !near(pixel(picture, x, y), shaded_by(under, metrics.shade), 40)
                            })
                        }),
                        (Ground::Bare, Some(model)) => lines_by(*frame, step, |x, y| {
                            model
                                .at(x, y)
                                .is_some_and(|under| !near(pixel(picture, x, y), under, 24))
                        }),
                    };
                    for (line, piece) in lines.iter().zip(pieces_of(&lines, *frame, step)) {
                        exact.push((What::Line(at, *line), piece));
                    }
                }
                Found::Message(message) => {
                    for part in message
                        .parts
                        .iter()
                        .filter(|p| p.text && !p.under && !odd(message.side, p))
                    {
                        let mut field = Rect {
                            x0: if part.file {
                                part.frame.x0 + px(FILE_WORDS)
                            } else {
                                part.frame.x0
                            },
                            y0: part.text_from,
                            ..part.frame
                        };
                        // What lies behind an address is shown under the text, in the same
                        // bubble, beside a thin upright bar: it is not what was written.
                        if let Some(bar) = metrics.preview.and_then(|[inset, high]| {
                            let u = metrics.unit;
                            let px = |length: f64| (length * u).round() as usize;
                            // Past the tip of the bubble and its round corners.
                            let inside = Rect {
                                x0: field.x0 + px(metrics.tail) + px(6.0),
                                ..field
                            };
                            let within = (field.x0 + px(inset) + 1).saturating_sub(inside.x0);
                            bar_in(picture, inside, part.fill, within, px(high))
                        }) {
                            field.y1 = bar.max(field.y0);
                        } else if let Some(bar) = blocks::Bubble::of(&metrics).and_then(|bubble| {
                            blocks::bar_of_a_card(picture, field, part.fill, &bubble, metrics.unit)
                        }) {
                            field.y1 = bar.max(field.y0);
                        }
                        if bottom
                            && !part.file
                            && let Some(line) = line_over_a_foot(picture, part.frame, part.fill, u)
                            && line > field.y0
                        {
                            let all = !foot_has_a_sign(picture, part.frame, line, part.fill, u);
                            feet[at] = Some((line, all));
                            // The words of that foot are LINE's, not the writer's.
                            if all {
                                field.y1 = field.y1.min(line);
                            }
                        }
                        let lines = lines_of(picture, field, part.fill, step);
                        if self.pitch.is_none() && !part.file && !parted {
                            for pair in lines.windows(2) {
                                let apart = (pair[1].y0 as f64 + pair[1].y1 as f64
                                    - pair[0].y0 as f64
                                    - pair[0].y1 as f64)
                                    / 2.0;
                                if (44.0 * u..=90.0 * u).contains(&apart) {
                                    self.apart.push(apart);
                                }
                            }
                        }
                        // A line the edge cuts is not read: only what is clear of the edge.
                        let clear_from = if top { 0 } else { from + under + px(10.0) };
                        let clear_to = if bottom {
                            usize::MAX
                        } else {
                            message.frame.y1.saturating_sub(px(10.0))
                        };
                        for (line, piece) in lines.iter().zip(pieces_of(&lines, field, step)) {
                            if line.y0 >= clear_from && line.y1 <= clear_to {
                                exact.push((What::Line(at, *line), piece));
                            }
                        }
                    }
                    if let Some(time) = message.time.filter(|_| bottom) {
                        roomy.push((What::Time(at), time));
                    }
                    if let Some(sender) = message.sender.filter(|_| top && !waits) {
                        roomy.push((What::Sender(at), sender));
                    }
                }
            }
        }
        // Where the looks before the reading showed too few texts of several lines to
        // measure by, it is measured as soon as the reading has shown enough, once.
        if self.pitch.is_none() && self.apart.len() >= 6 {
            self.apart.sort_by(f64::total_cmp);
            self.pitch = Some(self.apart[self.apart.len() / 2].round());
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!(
                    "sight: lines {} apart, by {} of them seen while reading",
                    self.apart[self.apart.len() / 2].round(),
                    self.apart.len()
                );
            }
        }
        let began = Instant::now();
        let frames =
            |all: &[(What, Rect)]| all.iter().map(|(_, at)| at.frame()).collect::<Vec<_>>();
        let no_reader = "reading a chat from pictures needs a recognition service that reads \
                         one line at a time (--ocr http://host:port)";
        let Some(lines) = self.recognizer.texts_of(picture, &frames(&exact), 0)? else {
            bail!(no_reader);
        };
        let Some(others) = self.recognizer.texts_of(picture, &frames(&roomy), 6)? else {
            bail!(no_reader);
        };
        self.reading += began.elapsed();

        let mut texts: Vec<Vec<(Rect, String)>> = vec![Vec::new(); layout.found.len()];
        let mut times: Vec<String> = vec![String::new(); layout.found.len()];
        let mut senders: Vec<String> = vec![String::new(); layout.found.len()];
        for ((what, _), text) in exact.into_iter().zip(lines) {
            if let What::Line(at, line) = what {
                texts[at].push((line, text));
            }
        }
        for ((what, _), text) in roomy.into_iter().zip(others) {
            match what {
                What::Time(at) => times[at] = text.trim().to_string(),
                What::Sender(at) => senders[at] = text.trim().to_string(),
                What::Line(..) => {}
            }
        }

        // Which of them LINE shows only the beginning of.
        let cut: Vec<bool> = feet
            .iter()
            .zip(&texts)
            .map(|(foot, lines)| {
                foot.is_some_and(|(line, all)| {
                    all || lines
                        .iter()
                        .rfind(|(at, _)| at.y1 <= line)
                        .is_some_and(|(_, words)| ends_in_dots(words))
                })
            })
            .collect();

        // A reader of lines may take the colon of a time for another sign.
        for time in &mut times {
            *time = time.replace(['：', '.', ';'], ":");
        }
        // Where only the last message of a minute has the time beside it, one without a
        // time is of the time of the next one of its side, as far as no name and no label
        // stand between them.
        let mut carried: Vec<Option<(String, Rect)>> = vec![None; layout.found.len()];
        if metrics.time_last {
            let mut later: Option<(Side, String, Rect)> = None;
            for (at, one) in layout.found.iter().enumerate().rev() {
                let Found::Message(message) = one else {
                    later = None;
                    continue;
                };
                if !whole(&one.frame()) {
                    later = None;
                    continue;
                }
                match (message.time, &later) {
                    (Some(time), _) if is_time(&times[at]) => {
                        later = Some((message.side, times[at].clone(), time));
                    }
                    (_, Some((side, told, time))) if *side == message.side => {
                        carried[at] = Some((told.clone(), *time));
                    }
                    _ => later = None,
                }
                if message.sender.is_some() {
                    later = None;
                }
            }
        }
        let today = self.phone.today();
        let mut rows = Vec::new();
        // A text that had to be wrapped fills the widest bubble there is; in a narrower
        // one every line was ended by the writer.
        let widest = (picture.width as f64 * metrics.widest).round() as usize;
        // Which of the messages in parts this look showed something of.
        let mut touched: Vec<usize> = Vec::new();
        for (at, one) in layout.found.iter().enumerate() {
            match (plans[at], one) {
                (Plan::Whole, _) => {}
                (Plan::Again(known), _) => {
                    touched.push(known);
                    continue;
                }
                (Plan::Part(top, bottom, waits), Found::Message(message)) => {
                    let frame = message.frame;
                    let seen = (place(frame.y0), place(frame.y1));
                    let known = self.partials.iter().position(|part| {
                        part.side == message.side
                            && seen.1.min(part.seen.1) - seen.0.max(part.seen.0) > room
                    });
                    let known = known.unwrap_or_else(|| {
                        self.partials.push(Partial {
                            side: message.side,
                            seen,
                            x: (frame.x0, frame.x1),
                            top: None,
                            bottom: None,
                            avatar: false,
                            sender: None,
                            time: None,
                            said: None,
                            said_from: None,
                            kind: None,
                            plain: true,
                            text_to: None,
                            read: Vec::new(),
                            lines: Vec::new(),
                            cut_at: None,
                            cut: false,
                            words: None,
                        });
                        self.partials.len() - 1
                    });
                    let said: Vec<&Part> = message
                        .parts
                        .iter()
                        .filter(|p| p.text && !p.under && !odd(message.side, p))
                        .collect();
                    let filed = message.parts.iter().any(|p| p.file);
                    let text = joined(
                        &texts[at],
                        said.iter().any(|p| p.frame.width() + px(4.0) >= widest),
                    );
                    let told = times[at].replace(['：', '.', ';'], ":");
                    let part = &mut self.partials[known];
                    // What was taken for its top was the top of what hangs under its text, or
                    // of a part of it: this look shows that it begins further up.
                    if part.top.is_some_and(|top| seen.0 < top - step / 2.0) {
                        part.top = None;
                        part.said = None;
                        part.said_from = None;
                        part.kind = None;
                        part.sender = None;
                        part.avatar = false;
                    }
                    // And the other way round: what it is known to begin over is no top.
                    let top = top && part.seen.0 > seen.0 - step / 2.0;
                    part.seen = (part.seen.0.min(seen.0), part.seen.1.max(seen.1));
                    part.x = (part.x.0.min(frame.x0), part.x.1.max(frame.x1));
                    // Under a text may hang the card of what lies behind an address in
                    // it; a single look keeps the text of such a message, and so do several.
                    let hangs = |p: &Part| {
                        said.first()
                            .is_none_or(|text| p.frame.y0 + px(4.0) >= text.frame.y1)
                    };
                    let rest: Vec<&Part> = message
                        .parts
                        .iter()
                        .filter(|p| !said.iter().any(|text| std::ptr::eq(*text, *p)))
                        .collect();
                    // A picture and words under it, and the edge of the list over them: a card
                    // (a poll), whose words are what the message says, or what hangs under a
                    // text further up. The looks that show more tell.
                    let below =
                        !top && !filed
                            && said.len() == 1
                            && message.parts.first().is_some_and(|first| {
                                !std::ptr::eq(first, said[0]) && !hangs(first)
                            });
                    part.plain &=
                        below || (said.len() <= 1 && !filed && rest.iter().all(|p| hangs(p)));
                    if let (Some(text), false) = (said.first(), rest.is_empty()) {
                        let to = place(text.frame.y1);
                        part.text_to = Some(part.text_to.map_or(to, |known| known.min(to)));
                    }
                    if let Some(text) = said.first() {
                        let begins = place(text.frame.y0);
                        if part
                            .said_from
                            .is_some_and(|from| begins < from - step / 2.0)
                        {
                            part.said = None;
                            part.said_from = None;
                        }
                    }
                    if below
                        && part.said.is_none()
                        && said[0].frame.y1 + px(20.0) < layout.bottom
                        && !text.is_empty()
                    {
                        part.said = Some(text.clone());
                        part.said_from = Some(place(said[0].frame.y0));
                    }
                    part.read.push((
                        if top {
                            seen.0
                        } else {
                            place(from + under) + room
                        },
                        if bottom { seen.1 } else { seen.1 - room },
                    ));
                    for (line, words) in &texts[at] {
                        let deep = |y: usize| (place(y) + DEEP).max(0.0).round() as usize;
                        part.lines.push((
                            Rect {
                                y0: deep(line.y0),
                                y1: deep(line.y1),
                                ..*line
                            },
                            words.clone(),
                        ));
                    }
                    if top {
                        part.top = Some(seen.0);
                        part.avatar |= message.avatar;
                        if !waits {
                            part.sender = Some(senders[at].clone());
                        }
                        // What it says is known where all that says it is in view: under
                        // an address, say, the card of what lies behind it may be cut.
                        if filed {
                        } else if said.is_empty() {
                            part.kind = message
                                .parts
                                .iter()
                                .find(|p| !p.text || odd(message.side, p))
                                .map(|p| {
                                    if p.solid >= 0.9 && !p.loose {
                                        "chat_ui_row_image"
                                    } else {
                                        "chat_ui_row_sticker"
                                    }
                                });
                        } else if said.iter().all(|p| p.frame.y1 + px(20.0) < layout.bottom)
                            && !text.is_empty()
                        {
                            part.said = Some(text);
                            part.said_from = said.first().map(|p| place(p.frame.y0));
                        }
                    }
                    if bottom {
                        part.bottom = Some(seen.1);
                        part.cut |= cut[at];
                        if let Some((line, true)) = feet[at] {
                            part.cut_at = Some(line as f64 - travel);
                        }
                        if message.time.is_some() && (message.time_sure || is_time(&told)) {
                            part.time = Some(told);
                        }
                    }
                    touched.push(known);
                    continue;
                }
                (Plan::Part(..) | Plan::Skip, _) => continue,
            }
            // Where something stood that this look shows whole, whatever it is: a part
            // seen there in another look is of it.
            let stood = (place(one.frame().y0), place(one.frame().y1));
            match &mut self.drifting {
                Some(wholes) => wholes.push(stood),
                None => {
                    if !self.wholes.iter().any(|other| {
                        (other.0 - stood.0).abs() < 3.0 && (other.1 - stood.1).abs() < 3.0
                    }) {
                        self.wholes.push(stood);
                    }
                }
            }
            match one {
                Found::Unread { frame } => {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        eprintln!(
                            "sight: something {} high at {} was not made out",
                            frame.height(),
                            frame.y0
                        );
                    }
                    let words = self.node(
                        Role::Text,
                        "chat_ui_row_system_msg_text",
                        UNREAD.to_string(),
                        *frame,
                        vec![],
                    );
                    rows.push(self.node(
                        Role::Row,
                        "chat_ui_row_swipeable_framelayout",
                        String::new(),
                        *frame,
                        vec![words],
                    ));
                }
                Found::Label { frame, .. } => {
                    // A notice may have its time over it (as a line of the same field, or, in
                    // a dark theme, as words of its own): the app tells a notice without it.
                    let mut lines = &texts[at][..];
                    while lines.first().is_some_and(|(_, line)| only_a_clock(line)) {
                        lines = &lines[1..];
                    }
                    let text = joined(lines, true).replace('\n', " ");
                    if text.is_empty() {
                        continue;
                    }
                    // The floating day may lie over a part of a divider: what is left of that,
                    // or the two read as one, would pass for a notice and stand where the
                    // divider belongs. Whatever stands there comes into view lower down.
                    let day = parse::parse_day(&text, today).is_some();
                    let floats = px(metrics.floats);
                    if self.moved != Some(0.0)
                        && (half_covered(frame, from, floats, px(LABEL))
                            || (!day && frame.y0 <= from + floats))
                    {
                        continue;
                    }
                    let row = if day {
                        // The day LINE lets float under the top of the list while it moves
                        // is the day of what stands at the very top. Where something lies
                        // over the top (an announcement), the divider of the first message
                        // in view may be under it, and the floating day is the one before:
                        // it is no divider, and the real one comes into view lower down.
                        // Where the list did not move, it is at its end, and no divider is
                        // to come: there the day is taken as it stands.
                        if (layout.free_from > layout.top || metrics.day_floats)
                            && frame.y0 <= from + px(metrics.floats)
                            && self.moved != Some(0.0)
                        {
                            continue;
                        }
                        let words = self.node(
                            Role::Text,
                            "chat_ui_date_indicator_text",
                            text,
                            *frame,
                            vec![],
                        );
                        self.node(
                            Role::Other,
                            "chat_ui_row_date_indicator",
                            String::new(),
                            *frame,
                            vec![words],
                        )
                    } else {
                        let words = self.node(
                            Role::Text,
                            "chat_ui_row_system_msg_text",
                            text,
                            *frame,
                            vec![],
                        );
                        self.node(
                            Role::Row,
                            "chat_ui_row_swipeable_framelayout",
                            String::new(),
                            *frame,
                            vec![words],
                        )
                    };
                    rows.push(row);
                }
                Found::Message(message) => {
                    // Of a message of somebody else whose top is at the edge of the list,
                    // the name may be past the edge: who sent it is not to be told yet.
                    let named = !senders[at].is_empty();
                    let mut inside = Vec::new();
                    inside.push(self.node(
                        Role::Other,
                        message.side.told(),
                        String::new(),
                        message.frame,
                        vec![],
                    ));
                    if message.avatar {
                        let face = Rect {
                            x0: px(metrics.face[0] - 4.0),
                            y0: message.frame.y0.saturating_sub(px(metrics.face[2])),
                            x1: px(metrics.face[1] + 4.0),
                            y1: message.frame.y0 + px(metrics.face[3] + 10.0),
                        };
                        inside.push(self.node(
                            Role::Other,
                            "chat_ui_row_thumbnail",
                            String::new(),
                            face,
                            vec![],
                        ));
                    }
                    if let Some(sender) = message.sender.filter(|_| named) {
                        inside.push(self.node(
                            Role::Text,
                            "chat_ui_row_sender",
                            senders[at].clone(),
                            sender,
                            vec![],
                        ));
                    }
                    let mut bubble = Vec::new();
                    let wrapped = message
                        .parts
                        .iter()
                        .filter(|p| p.text && !p.under)
                        .any(|p| p.frame.width() + px(4.0) >= widest);
                    let text = joined(&texts[at], wrapped);
                    let spoken = message
                        .parts
                        .iter()
                        .any(|p| p.text && !p.under && !odd(message.side, p));
                    if message.parts.iter().any(|p| p.file) && !texts[at].is_empty() {
                        // As the app tells a file: its name, until when, how large.
                        let ids = [
                            "chat_ui_row_file_title",
                            "chat_ui_row_file_duration",
                            "chat_ui_row_file_size",
                        ];
                        // The last two lines are until when and how large; what is over
                        // them is the name, which the app tells as one line.
                        let lines: Vec<&str> =
                            texts[at].iter().map(|(_, words)| words.trim()).collect();
                        let name = lines.len().saturating_sub(2).max(1);
                        let told = std::iter::once(lines[..name].concat())
                            .chain(lines[name..].iter().map(|line| line.to_string()));
                        for (id, words) in ids.iter().zip(told) {
                            bubble.push(self.node(Role::Text, id, words, message.frame, vec![]));
                        }
                    } else if spoken && !text.is_empty() {
                        if cut[at] {
                            self.cut.insert(text.clone());
                        }
                        bubble.push(self.node(
                            Role::Text,
                            "chat_ui_message_text",
                            text,
                            message.frame,
                            vec![],
                        ));
                    } else if let Some(part) = message
                        .parts
                        .iter()
                        .find(|p| !p.text || odd(message.side, p))
                    {
                        // A photo fills its box; a sticker has the wallpaper around it.
                        let kind = if part.solid >= 0.9 && !part.loose {
                            "chat_ui_row_image"
                        } else {
                            "chat_ui_row_sticker"
                        };
                        bubble.push(self.node(
                            Role::Other,
                            kind,
                            String::new(),
                            part.frame,
                            vec![],
                        ));
                    }
                    inside.push(self.node(
                        Role::Other,
                        "chat_ui_row_message_layout",
                        String::new(),
                        message.frame,
                        bubble,
                    ));
                    let told = times[at].clone();
                    let own = message
                        .time
                        .filter(|_| (message.time_sure && wallpaper.is_none()) || is_time(&told))
                        .map(|time| (told, time));
                    if let Some((told, time)) = own.or_else(|| carried[at].clone()) {
                        inside.push(self.node(
                            Role::Text,
                            "chat_ui_row_timestamp",
                            told,
                            time,
                            vec![],
                        ));
                    }
                    // The same from look to look, whether the name was read or not: rows are
                    // found again by their height.
                    // As high as what was found, which is in view as a whole: a row that
                    // reached to the edge of the list would be another height in each look.
                    let row = Rect {
                        x0: 0,
                        x1: picture.width as usize,
                        ..message.frame
                    };
                    rows.push(self.node(
                        Role::Row,
                        "chat_ui_row_swipeable_framelayout",
                        String::new(),
                        row,
                        inside,
                    ));
                }
            }
        }
        // The messages in parts that are all there now are given as rows: where they stand,
        // which may reach past the list. And the ones whose rest never came are given up:
        // said to be there, without their words.
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let high = layout.bottom.saturating_sub(from) as f64;
        let (first, last) = (from as f64 - travel, layout.bottom as f64 - travel);
        touched.sort_unstable();
        touched.dedup();
        let settled = if self.drifting.is_some() {
            0
        } else {
            self.partials.len()
        };
        for known in 0..settled {
            let part = &self.partials[known];
            let seen = part.seen;
            let gone = seen.0 > last + high / 2.0 || seen.1 < first - high / 2.0;
            let shared: f64 = self
                .wholes
                .iter()
                .map(|other| (seen.1.min(other.1) - seen.0.max(other.0)).max(0.0))
                .sum();
            let whole_elsewhere = shared * 2.5 > seen.1 - seen.0;
            let give = if part.words.is_some() {
                touched.contains(&known)
            } else if part.complete() && touched.contains(&known) {
                let words = match (&part.said, part.kind) {
                    (Some(said), _) => Words::Said(said.clone()),
                    (None, Some(kind)) => Words::Kind(kind),
                    (None, None) => match part.pieced(step, widest).filter(|_| part.plain) {
                        Some(text) => Words::Said(text),
                        None => {
                            self.lost += 1;
                            Words::Said(UNREAD.to_string())
                        }
                    },
                };
                if trace {
                    eprintln!(
                        "sight: a message {:.0} high was put together from {} looks{}",
                        seen.1 - seen.0,
                        part.read.len(),
                        if words == Words::Said(UNREAD.to_string()) {
                            ", its words were not"
                        } else {
                            ""
                        }
                    );
                }
                if let (true, Words::Said(said)) = (part.cut, &words)
                    && said != UNREAD
                {
                    self.cut.insert(said.clone());
                }
                self.partials[known].words = Some(words);
                true
            } else if gone && !whole_elsewhere {
                if trace {
                    eprintln!(
                        "sight: of a message only a part {:.0} high was ever seen",
                        seen.1 - seen.0
                    );
                }
                self.lost += 1;
                self.partials[known].words = Some(Words::Said(UNREAD.to_string()));
                true
            } else {
                false
            };
            if give {
                let row = self.row_of(known, picture.width as f64, u);
                rows.push(row);
            }
        }
        // What is far from the list by now will not be seen again.
        let far = |seen: (f64, f64)| seen.0 > last + 3.0 * high || seen.1 < first - 3.0 * high;
        let drifting = self.drifting.is_some();
        self.partials.retain(|part| {
            if drifting {
                return true;
            }
            let gone = part.seen.0 > last + high / 2.0 || part.seen.1 < first - high / 2.0;
            !(far(part.seen) || (gone && part.words.is_none()))
        });
        if !drifting {
            self.wholes.retain(|seen| !far(*seen));
        }
        rows.sort_by(|a, b| a.frame.y.total_cmp(&b.frame.y));
        self.looks += 1;
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            // Each row by where it is and a number its words share, not by the words.
            let marks: Vec<String> = rows
                .iter()
                .map(|row| {
                    let words: String = row.walk().iter().map(|n| n.value.as_str()).collect();
                    let mark = words
                        .bytes()
                        .fold(0u32, |sum, b| sum.wrapping_mul(31).wrapping_add(b as u32));
                    format!(
                        "{:.0}+{:.0}:{}:{:04x}",
                        row.frame.y,
                        row.frame.height,
                        words.chars().count(),
                        mark & 0xffff
                    )
                })
                .collect();
            eprintln!("sight: rows {}", marks.join(" "));
            eprintln!(
                "sight: look {} found {} rows {} step {step:.0} plain {:.2} free from {} of {}..{}",
                self.looks,
                layout.found.len(),
                rows.len(),
                layout.plain,
                layout.free_from,
                layout.top,
                layout.bottom,
            );
        }
        Ok(rows)
    }
}

impl<G: Glass> Screen for Sight<G> {
    fn in_place(&mut self) -> bool {
        self.phone.in_place()
    }

    fn begin(&mut self) -> Result<()> {
        self.phone.begin()
    }

    fn end(&mut self) {
        if std::env::var_os("GLB_READER_TRACE").is_some() && self.looks > 0 {
            eprintln!(
                "sight: {} looks, pictures {} ms a look, reading {} ms a look",
                self.looks,
                self.picturing.as_millis() as usize / self.looks,
                self.reading.as_millis() as usize / self.looks,
            );
        }
        self.phone.end();
    }

    fn today(&self) -> NaiveDate {
        self.phone.today()
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        self.phone.utc_offset_minutes()
    }

    fn read(&mut self) -> Result<Node> {
        let picture = self.still()?;
        self.frames.clear();
        let screen = Rect {
            x0: 0,
            y0: 0,
            x1: picture.width as usize,
            y1: picture.height as usize,
        };
        if !self.phone.shows_chat() {
            self.latest = Some((Instant::now(), picture));
            return Ok(self.node(Role::Window, "", String::new(), screen, vec![]));
        }
        let metrics = self.measures(&picture);
        let layout = Layout::by(&picture, &metrics, self.wallpaper.as_ref());
        let u = metrics.unit;
        let px = |length: f64| (length * u).round() as usize;
        let title_at = Rect {
            x0: px(metrics.title[0]),
            y0: metrics.above + px(metrics.title[2]),
            x1: px(metrics.title[1]).min(screen.x1),
            y1: metrics.above + px(metrics.title[3]),
        };
        let title = self
            .recognizer
            .texts_of(&picture, &[title_at.frame()], 6)?
            .and_then(|mut texts| texts.pop())
            .unwrap_or_default();
        let mut children = vec![self.node(
            Role::Text,
            "header_title",
            title_of(&title),
            title_at,
            vec![],
        )];
        let list = Rect {
            x0: 0,
            y0: layout.free_from.max(layout.top),
            x1: screen.x1,
            y1: layout.bottom,
        };
        children.push(self.node(Role::List, LIST, String::new(), list, vec![]));
        if let Some(button) = layout.to_newest {
            children.push(self.node(
                Role::Button,
                "chat_ui_scroll_to_bottom_button",
                String::new(),
                button,
                vec![],
            ));
        }
        self.latest = Some((Instant::now(), picture));
        Ok(self.node(Role::Window, "", String::new(), screen, children))
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        if !self.judged {
            self.judge(list)?;
        }
        let picture = self.still()?;
        let metrics = self.measures(&picture);
        self.frames.clear();
        let wallpaper = self.wallpaper.take();
        let layout = Layout::by(&picture, &metrics, wallpaper.as_ref());
        // Where one look does not tell, the chat was judged before, by all its looks.
        if wallpaper.is_none() && metrics.pictures {
            if layout.plain < 0.9 {
                return Err(NotPlain.into());
            }
            // A picture in the wallpaper stays where it is while the messages move over it.
            if stays(&self.strays, &layout.strays) {
                self.fixed += 1;
            } else if self.strays != layout.strays {
                self.fixed = 0;
            }
            // Three times in a row: a chat is hundreds of looks long, and what is sent twice
            // (the same sticker, the same form) may stand in the same place in two of them.
            if self.fixed >= 3 {
                return Err(NotPlain.into());
            }
            self.strays = layout.strays.clone();
        }
        // How far the list went since the look before, told by the pictures themselves.
        let now = marks(&picture, &layout, wallpaper.is_some());
        let asked = self.asked.take();
        // A few rows alike at the edges of two looks far apart can say that the list went
        // the other way than it was turned: a computer's never does, so nothing is told then.
        let one_way = self.measures(&picture).one_way;
        self.moved = moved_near(&self.marks, &now, asked)
            .filter(|moved| !(one_way && the_other_way(*moved, asked)));
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!("sight: the list went {:?}", self.moved);
        }
        // Nobody told where the list had gone before the last look.
        let lost = self.drifting.take().is_some();
        // Where the look before does not tell the place of this one (the list went further
        // than the two share, or it was lost before already), an earlier look may: the
        // list is moved back after a look that could not be followed, and then shows what
        // was seen before. And in a stretch of its own, any look may show where that lies
        // to the others.
        let apart = self.stood.iter().any(|stood| stood.stretch != self.stretch);
        let found = if lost || self.moved.is_none() {
            self.stands_by(&now, false)
        } else if apart {
            self.stands_by(&now, true)
        } else {
            None
        };
        self.marks = now;
        match (found, self.moved) {
            (Some((stretch, travel)), moved) => {
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!(
                        "sight: an earlier look shows where the list stands: stretch {stretch}, \
                         {:.0} on from the last look whose place was known",
                        travel - self.travel
                    );
                }
                if stretch != self.stretch {
                    // Another stretch. If this look follows on the one before, the stretch
                    // left is now known to be part of that one: its looks are laid to it.
                    let here = self.stretch;
                    if let Some(moved) = moved.filter(|_| !lost) {
                        let off = travel - (self.travel + moved);
                        for stood in self.stood.iter_mut().filter(|s| s.stretch == here) {
                            stood.stretch = stretch;
                            stood.travel += off;
                        }
                    }
                    self.forget();
                    self.stretch = stretch;
                } else if !lost {
                    // The same stretch, further on than the look before could tell.
                    self.moved = Some(travel - self.travel);
                }
                // (Back in the stretch after a look that was lost: what is known of the
                // stretch holds, and how far the list went since that look says nothing.)
                self.travel = travel;
            }
            (None, Some(moved)) => {
                if lost {
                    self.adrift();
                }
                self.travel += moved;
            }
            (None, None) => {
                if lost {
                    self.adrift();
                }
                // The rows of this look will tell: see [`Screen::went`].
                self.drifting = Some(Vec::new());
            }
        }
        if self.drifting.is_none() {
            self.stood_here();
        }
        let rows = self.rows(&picture, &layout, wallpaper.as_ref());
        self.wallpaper = wallpaper;
        self.list_rows = Some((layout.free_from.max(layout.top), layout.bottom));
        self.seen = Some(layout.clone());
        // For finding out why a chat was read wrongly: every look as it was seen, with what
        // was found on it (boxes and kinds, no words).
        if let Some(kept) = std::env::var_os("GLB_READER_SIGHT_KEEP") {
            let kept = std::path::PathBuf::from(kept);
            let found = serde_json::json!({
                "layout": layout,
                "rows": rows.as_ref().map_or(Vec::new(), |rows| rows
                    .iter()
                    .map(|row| {
                        let inside: Vec<_> = row
                            .walk()
                            .iter()
                            .map(|n| {
                                let mark = n.value.bytes().fold(0u32, |sum, b| {
                                    sum.wrapping_mul(31).wrapping_add(b as u32)
                                });
                                (
                                    n.native_role.clone(),
                                    n.frame.x,
                                    n.frame.y,
                                    n.frame.width,
                                    n.frame.height,
                                    n.value.chars().count(),
                                    mark & 0xffff,
                                )
                            })
                            .collect();
                        inside
                    })
                    .collect()),
            });
            let _ = std::fs::create_dir_all(&kept);
            if let Ok(png) = crate::vlm::encode(&picture.pixels, picture.width, picture.height) {
                let _ = std::fs::write(kept.join(format!("look-{:03}.png", self.looks)), png);
            }
            let _ = std::fs::write(
                kept.join(format!("look-{:03}.json", self.looks)),
                found.to_string(),
            );
        }
        self.shown = rows.is_ok().then_some(picture);
        rows
    }

    fn shown(&mut self, _list: Frame) -> Result<Option<crate::keep::Shown>> {
        let (Some(picture), Some(layout)) = (self.shown.take(), &self.seen) else {
            return Ok(None);
        };
        let from = layout.free_from.max(layout.top);
        if layout.bottom <= from || !self.phone.shows_chat() {
            return Ok(None);
        }
        let area = Frame {
            x: 0.0,
            y: from as f64,
            width: f64::from(picture.width),
            height: (layout.bottom - from) as f64,
        };
        let dots = crate::keep::Dots::Plain(picture);
        Ok(Some(crate::keep::Shown::of(dots, area, 0.0, 0.0, 1.0)))
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        let Some(frame) = self.frames.get(handle).copied() else {
            bail!("that element is from an older look at the screen");
        };
        self.latest = None;
        self.phone
            .tap(frame.x + frame.width / 2.0, frame.y + frame.height / 2.0)
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        self.latest = None;
        // The finger goes no further than the phone lets it: see its own `scroll`.
        let room = list.height * 0.8;
        self.asked = Some(self.asked.unwrap_or(0.0) + distance.clamp(-room, room));
        self.phone.scroll(list, distance)
    }

    fn scrolled(&self) -> Option<f64> {
        self.moved
    }

    fn place(&self) -> Option<(u32, f64)> {
        self.drifting
            .is_none()
            .then_some((self.stretch, self.travel))
    }

    fn newer_below(&self) -> bool {
        self.seen
            .as_ref()
            .is_some_and(|layout| layout.to_newest.is_some())
    }

    fn cut_short(&self, text: &str) -> bool {
        self.cut.contains(text)
    }

    fn waits_for_rest(&self) -> bool {
        // Every look waits until two pictures in a row are the same.
        true
    }

    fn reads_pictures(&self) -> bool {
        true
    }

    fn lost(&self) -> usize {
        self.lost
    }

    fn went(&mut self, moved: Option<f64>) {
        let Some(wholes) = self.drifting.take() else {
            return;
        };
        match moved {
            Some(moved) => {
                self.travel += moved;
                self.wholes.extend(
                    wholes
                        .into_iter()
                        .map(|(from, to)| (from - moved, to - moved)),
                );
            }
            None => {
                self.adrift();
                self.wholes = wholes;
            }
        }
        self.stood_here();
    }

    fn reading_chat(&mut self, title: &str) {
        self.judged = false;
        self.made_plain = false;
        self.wallpaper = None;
        self.list_rows = None;
        self.strays.clear();
        self.fixed = 0;
        self.travel = 0.0;
        self.wholes.clear();
        self.drifting = None;
        self.partials.clear();
        self.lost = 0;
        self.cut.clear();
        self.stood.clear();
        self.stretch = 0;
        self.stretches = 0;
        self.phone.reading_chat(title);
    }

    fn describe(&self) -> String {
        format!(
            "{}, read from pictures by {}",
            self.phone.describe(),
            self.recognizer.describe()
        )
    }
}

/// A number for what each row of the picture shows where the list is, 0 for a row that
/// shows nothing of the chat. On a plain wallpaper a row is all of it but the right edge,
/// where the button to the newest message lies over the list; on a wallpaper with a picture
/// it is what lies on the fields of one colour that were found, since the wallpaper stays
/// where it is while the chat moves.
pub fn marks(picture: &Picture, layout: &Layout, pictured: bool) -> Vec<u64> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let (from, to) = (layout.free_from.max(layout.top), layout.bottom.min(height));
    let mut all = vec![0u64; height];
    let hashed = |mark: u64, x0: usize, x1: usize, y: usize| {
        let at = (y * width + x0) * 3;
        picture.pixels[at..at + (x1 - x0) * 3]
            .iter()
            .fold(mark, |mark, byte| {
                (mark ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
            })
    };
    /// How far into what is drawn on the wallpaper the two are mixed.
    const MIXED: usize = 2;
    let until = width.saturating_sub(layout.strip);
    for (y, mark) in all.iter_mut().enumerate().take(to).skip(from) {
        if !pictured {
            // The wallpaper, and what is drawn right at its edge and mixed with it, is left
            // out: a wallpaper of nearly one colour (a faint texture) stays where it is while
            // the list moves, and the same words would never show the same row twice.
            let mut seen = 0xcbf2_9ce4_8422_2325u64;
            let mut any = false;
            // A row with nothing but thin lines (the frame of a card) is told by those as
            // they are: of cards that look alike such rows are much of what there is.
            let mut thin = seen;
            let mut lines = false;
            let mut begun: Option<usize> = None;
            for x in 0..=until {
                let wall = x == until || near(pixel(picture, x, y), layout.wall, 12);
                match begun {
                    None if !wall => begun = Some(x),
                    Some(x0) if wall => {
                        let edge = |at: usize| if at == 0 || at == until { 0 } else { MIXED };
                        let (x0, x1) = (x0 + edge(x0), x.saturating_sub(edge(x)));
                        if x0 < x1 {
                            seen = hashed(seen ^ x0 as u64, x0, x1, y);
                            any = true;
                        } else if let Some(x0) = begun {
                            thin = hashed(thin ^ x0 as u64, x0, x, y);
                            lines = true;
                        }
                        begun = None;
                    }
                    _ => {}
                }
            }
            if any {
                *mark = seen | 1;
            } else if lines {
                *mark = thin | 1;
            }
            continue;
        }
        let mut seen = 0xcbf2_9ce4_8422_2325u64;
        let mut any = false;
        for field in &layout.fields {
            let (x0, x1) = (field.x0 + 6, field.x1.saturating_sub(6).min(until));
            if field.y0 + 4 <= y && y + 4 < field.y1 && x0 < x1 {
                seen = hashed(seen ^ x0 as u64, x0, x1, y);
                any = true;
            }
        }
        if any {
            *mark = seen | 1;
        }
    }
    all
}

/// How far the rows went down the screen from one look to the next, told by rows that show
/// the same in both: every such pair says a distance, and the one most of them say holds,
/// if enough say it and no other distance is said by nearly as many. Rows that many others
/// look like (the room inside a bubble) say nothing.
pub fn moved_by(before: &[u64], now: &[u64]) -> Option<f64> {
    moved_near(before, now, None)
}

/// Whether a list is told to have gone well the other way than it was asked to go.
fn the_other_way(moved: f64, asked: Option<f64>) -> bool {
    asked.is_some_and(|asked| moved * asked < 0.0 && moved.abs() > 100.0)
}

/// How far the rows went down the screen from a look taken some time before to this one,
/// if the two show part of the same stretch of the chat. More is asked than of two looks
/// in a row: what stands in a chat twice (a sticker sent again, cards of one kind) makes
/// rows of two looks far apart show the same, so most of what the two show where they lie
/// over each other must be the same, not only enough rows.
///
/// And nothing may say another distance half as often: where the same thing stands many
/// times one after another (photos not yet fetched), every look lies over every other in
/// several ways, and two looks in a row are told apart by how far the finger went, which
/// is not known of two looks far apart.
pub fn stands_at(before: &[u64], now: &[u64]) -> Option<f64> {
    match laid_over(before, now) {
        Over::At(moved) => Some(moved),
        Over::Unsure | Over::Apart => None,
    }
}

/// How a look lies over one taken some time before: see [`stands_at`].
enum Over {
    /// Its rows went this far down the screen since.
    At(f64),
    /// In several ways, none of them to be believed.
    Unsure,
    /// Not at all, as far as can be told.
    Apart,
}

fn laid_over(before: &[u64], now: &[u64]) -> Over {
    let moved = match said(before, now) {
        None => return Over::Apart,
        Some(Said::Stands) => 0.0,
        Some(Said::Went(_, _, most, _)) if most < 24 => return Over::Apart,
        Some(Said::Went(_, _, most, next)) if next * 2 >= most => return Over::Unsure,
        Some(Said::Went(_, best, ..)) => best as f64 - now.len() as f64,
    };
    let marked = |marks: &[u64]| {
        let first = marks.iter().position(|mark| *mark != 0)?;
        Some((first, marks.iter().rposition(|mark| *mark != 0)?))
    };
    let (Some(was), Some(is)) = (marked(before), marked(now)) else {
        return Over::Apart;
    };
    let (from, to) = (was.0.min(is.0) as isize, was.1.max(is.1) as isize);
    let by = moved as isize;
    let (mut shown, mut same) = (0usize, 0usize);
    for y in from.max(from + by)..=to.min(to + by) {
        let (old, new) = (before[(y - by) as usize], now[y as usize]);
        if old != 0 || new != 0 {
            shown += 1;
            same += usize::from(old == new);
        }
    }
    // Nearly twice the rows that two looks in a row are believed by.
    if same >= 40 && same * 2 >= shown {
        Over::At(moved)
    } else {
        Over::Apart
    }
}

/// As [`moved_by`], knowing how far the list was asked to go. Where the same thing stands
/// several times in a row (cards of one kind, photos not yet fetched), the rows say two
/// distances or more, about as often each: the one of them the finger went holds, if only
/// one is near that and the others are far from it.
pub fn moved_near(before: &[u64], now: &[u64], asked: Option<f64>) -> Option<f64> {
    let (votes, best, most, next) = match said(before, now)? {
        Said::Stands => return Some(0.0),
        Said::Went(votes, best, most, next) => (votes, best, most, next),
    };
    let height = now.len();
    if most < 24 {
        return None;
    }
    if most * 2 >= next * 3 {
        return Some(best as f64 - height as f64);
    }
    let asked = asked?;
    let most = &most;
    // Every distance said about as often as the one most say, each once.
    let mut said: Vec<(usize, u32)> = Vec::new();
    for (at, count) in votes.iter().enumerate() {
        if *count < 24 || *count * 3 < *most * 2 {
            continue;
        }
        match said.last_mut() {
            Some(last) if at - last.0 <= 2 => {
                if *count > last.1 {
                    *last = (at, *count);
                }
            }
            _ => said.push((at, *count)),
        }
    }
    // A list goes a little less far than the finger: between eight and ten tenths of it,
    // on a phone and an emulator measured.
    let off = |at: usize| (at as f64 - height as f64 - asked * 0.9).abs();
    said.sort_by(|a, b| off(a.0).total_cmp(&off(b.0)));
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        let all: Vec<(i64, u32)> = said
            .iter()
            .map(|(at, count)| (*at as i64 - height as i64, *count))
            .collect();
        eprintln!("sight: the list was asked to go {asked:.0}; the rows say {all:?}");
    }
    let near = (asked.abs() * 0.12).max(50.0);
    let further = (asked.abs() * 0.15).max(80.0);
    let nearest = said.first()?;
    (off(nearest.0) <= near
        && said
            .get(1)
            .is_none_or(|other| off(other.0) >= off(nearest.0) + further))
    .then_some(nearest.0 as f64 - height as f64)
}

/// What the rows of two looks say of how far the list went between them.
enum Said {
    /// The list stands: the same in every row.
    Stands,
    /// How many rows say each distance (the height of the picture is added to it), the
    /// distance most of them say, how many those are, and how many say the distance that
    /// comes next.
    Went(Vec<u32>, usize, u32, u32),
}

fn said(before: &[u64], now: &[u64]) -> Option<Said> {
    if before.len() != now.len() || before.is_empty() {
        return None;
    }
    const ALIKE: usize = 6;
    // A list that stands shows the same in every row. Where only some rows show the same
    // in the same place, those are what does not move with the list (the day floating
    // under its top, a button, a wallpaper too faint to be told): they say nothing.
    let marked = now.iter().filter(|mark| **mark != 0).count();
    let fixed = |y: usize| before[y] != 0 && before[y] == now[y];
    let in_place = (0..now.len()).filter(|y| fixed(*y)).count();
    if marked >= 24 && in_place * 10 >= marked * 9 {
        return Some(Said::Stands);
    }
    let mut places: std::collections::HashMap<u64, Vec<usize>> = std::collections::HashMap::new();
    for (y, mark) in before
        .iter()
        .enumerate()
        .filter(|(y, mark)| **mark != 0 && !fixed(*y))
    {
        places.entry(*mark).or_default().push(y);
    }
    let mut often: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for mark in now.iter().filter(|mark| **mark != 0) {
        *often.entry(*mark).or_default() += 1;
    }
    let height = now.len();
    let mut votes = vec![0u32; 2 * height + 1];
    for (y, mark) in now
        .iter()
        .enumerate()
        .filter(|(y, mark)| **mark != 0 && !fixed(*y))
    {
        let Some(were) = places.get(mark) else {
            continue;
        };
        if were.len() > ALIKE || often[mark] > ALIKE {
            continue;
        }
        for was in were {
            votes[y + height - was] += 1;
        }
    }
    let (best, most) = votes.iter().enumerate().max_by_key(|(_, count)| **count)?;
    let (best, most) = (best, *most);
    let next = votes
        .iter()
        .enumerate()
        .filter(|(at, _)| at.abs_diff(best) > 2)
        .map(|(_, count)| *count)
        .max()
        .unwrap_or(0);
    Some(Said::Went(votes, best, most, next))
}

/// Whether words are a time of day as LINE writes it beside a message: hours and minutes.
fn is_time(words: &str) -> bool {
    let signs: Vec<char> = words.chars().collect();
    (1..signs.len().saturating_sub(2)).any(|at| {
        signs[at] == ':'
            && signs[at - 1].is_ascii_digit()
            && signs[at + 1].is_ascii_digit()
            && signs[at + 2].is_ascii_digit()
    }) && signs.len() <= 12
}

/// Whether much of what strayed in one look is in the same place in the next, though the list
/// has moved between them.
pub fn stays(before: &[u64], now: &[u64]) -> bool {
    if before.len() != now.len() || before == now {
        return false;
    }
    let same = before
        .iter()
        .zip(now)
        .filter(|(a, b)| **a != 0 && a == b)
        .count();
    same * 100 >= now.len()
}

/// The name of a chat as its header shows it: without the number of its members.
fn title_of(read: &str) -> String {
    let text = read.replace('\n', " ");
    let text = text.trim();
    let without = text
        .rfind(['(', '（'])
        .filter(|at| {
            let rest = text[*at..].trim_start_matches(['(', '（']);
            let digits = rest.trim_end_matches([')', '）']);
            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
        })
        .map_or(text, |at| text[..at].trim_end());
    without.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seen on an emulator: which of these is read right, and which wrong without a word.
    #[test]
    fn a_phone_set_up_in_a_way_that_is_read_wrong_is_refused_with_the_reason() {
        for (width, density) in [(1080, 420.0), (1080, 540.0), (720, 280.0)] {
            for letters in [0.85, 1.0, 1.15] {
                assert_eq!(unfit(width, density, Some(letters)), None);
            }
        }
        // What the device does not tell is no reason.
        assert_eq!(unfit(1080, 420.0, None), None);
        for letters in [1.3, 2.0] {
            let why = unfit(1080, 420.0, Some(letters)).unwrap();
            assert!(why.contains(&letters.to_string()) && why.contains("font size"));
        }
        // A tablet, whatever the letters: the list of chats is beside the chat.
        for letters in [None, Some(1.0), Some(1.3)] {
            let why = unfit(1600, 320.0, letters).unwrap();
            assert!(why.contains("list of chats"));
        }
    }

    const WALL: Colour = [142, 170, 218];
    const WHITE: Colour = [254, 254, 254];
    const GREEN: Colour = [158, 230, 146];
    const BLACK: Colour = [20, 20, 20];

    struct Canvas(Picture);

    impl Canvas {
        fn new() -> Self {
            let (width, height) = (1080u32, 2400u32);
            let mut canvas = Canvas(Picture {
                width,
                height,
                pixels: WALL.repeat((width * height) as usize),
            });
            // The field a message is written in.
            canvas.fill(0, 2203, 1080, 2400, WHITE);
            canvas
        }

        fn fill(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, with: Colour) {
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = (y * self.0.width as usize + x) * 3;
                    self.0.pixels[at..at + 3].copy_from_slice(&with);
                }
            }
        }

        /// A bubble with lines of "text" 56 apart, as LINE draws them.
        fn bubble(&mut self, x0: usize, y0: usize, x1: usize, lines: usize, with: Colour) -> usize {
            let y1 = y0 + 37 + 56 * lines;
            self.fill(x0, y0, x1, y1, with);
            for line in 0..lines {
                let top = y0 + 16 + 56 * line + 8;
                self.fill(x0 + 32, top, x1 - 60 - 40 * (line % 2), top + 40, BLACK);
            }
            y1
        }
    }

    const METRICS: Metrics = Metrics {
        density: 420.0,
        status_bar: 128,
    };

    #[test]
    fn only_a_computers_list_never_goes_the_other_way() {
        assert!(the_other_way(-300.0, Some(500.0)));
        assert!(!the_other_way(-60.0, Some(500.0)), "a row laid out anew");
        assert!(!the_other_way(300.0, Some(500.0)) && !the_other_way(-300.0, None));
        // On a phone it does: a card laid out late moves the rows beside it.
        assert!(!Measures::phone(Metrics::default()).one_way);
        let window = Desk {
            left: 60,
            line: 100,
            bottom: 900,
        };
        assert!(Measures::desk(&window, 1.0).one_way);
    }

    #[test]
    fn bubbles_times_and_names_are_found_by_where_they_stand() {
        let mut canvas = Canvas::new();
        // A day in the middle.
        canvas.fill(440, 300, 640, 366, [118, 146, 186]);
        // Somebody else: a face, a name, a bubble of two lines, the time to its right.
        canvas.fill(21, 400, 100, 479, [200, 90, 60]);
        canvas.fill(116, 410, 260, 436, BLACK);
        let foot = canvas.bubble(114, 449, 700, 2, WHITE);
        canvas.fill(713 + 4, foot - 11 - 25, 713 + 90, foot - 11 - 5, BLACK);
        // One's own: a bubble of one line that ends at the right, the time to its left.
        let own = canvas.bubble(700, foot + 22, 1059, 1, GREEN);
        canvas.fill(
            700 - 13 - 90,
            own - 11 - 25,
            700 - 13 - 4,
            own - 11 - 5,
            BLACK,
        );

        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!((layout.top, layout.bottom), (270, 2203));
        assert!(layout.plain > 0.99);
        assert_eq!(layout.found.len(), 3, "{:#?}", layout.found);
        assert!(matches!(layout.found[0], Found::Label { .. }));
        assert!(only_a_clock(" 23:02") && only_a_clock("7：18") && !only_a_clock("23:02 left"));
        assert!(only_a_clock("9:53 PM") && only_a_clock("下午 3:07") && only_a_clock("10:05 am"));
        assert!(!only_a_clock("PM") && !only_a_clock("9:53 PM left"));
        let Found::Message(other) = &layout.found[1] else {
            panic!("a message")
        };
        assert_eq!(other.side, Side::Left);
        assert!(other.avatar && other.sender.is_some() && other.time.is_some());
        assert_eq!(
            other.frame,
            Rect {
                x0: 114,
                y0: 449,
                x1: 700,
                y1: foot
            }
        );
        let Found::Message(mine) = &layout.found[2] else {
            panic!("a message")
        };
        assert_eq!(mine.side, Side::Right);
        assert!(mine.time.is_some() && mine.sender.is_none());

        let lines = lines_of(&canvas.0, other.frame, WHITE, 56.0);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].y0, lines[0].y1), (449 + 24, 449 + 64));
        let pieces = pieces_of(&lines, other.frame, 56.0);
        assert_eq!(pieces[0].y1, pieces[1].y0);
    }

    #[test]
    fn an_announcement_over_the_list_is_left_out() {
        let mut canvas = Canvas::new();
        canvas.fill(0, 270, 1080, 420, WHITE);
        canvas.bubble(114, 500, 600, 1, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.free_from, 420);
        assert_eq!(layout.found.len(), 1);
    }

    #[test]
    fn a_bubble_that_reaches_under_an_announcement_of_its_colour_is_found_cut_there() {
        let mut canvas = Canvas::new();
        let foot = canvas.bubble(114, 380, 600, 2, WHITE);
        canvas.fill(0, 270, 1080, 420, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.free_from, 420);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(message) = &layout.found[0] else {
            panic!("a message")
        };
        // It begins where the announcement ends: so it is known to be cut, and no part of
        // it is taken for a message of its own.
        assert!(message.frame.y0 <= 426, "{:?}", message.frame);
        assert_eq!((message.frame.x0, message.frame.y1), (114, foot));
        assert!(message.parts[0].text, "{:?}", message.parts);
    }

    #[test]
    fn a_bubble_under_an_announcement_with_round_corners_is_found() {
        // The announcement has ended at its sides and its last rows still reach across in
        // the middle; the bubble under it has its colour.
        let mut canvas = Canvas::new();
        let foot = canvas.bubble(114, 380, 600, 3, WHITE);
        canvas.fill(0, 270, 1080, 420, WHITE);
        canvas.fill(24, 420, 1056, 432, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.free_from, 420);
        let message = layout.found.iter().find_map(|one| match one {
            Found::Message(message) => Some(message),
            _ => None,
        });
        let message = message.unwrap_or_else(|| panic!("a message: {:#?}", layout.found));
        assert_eq!((message.frame.x0, message.frame.y1), (114, foot));
        assert!(message.parts[0].text, "{:?}", message.parts);
        // And it is known to be cut: it begins where the announcement ends at its sides.
        assert!(message.frame.y0 <= 426, "{:?}", message.frame);
    }

    #[test]
    fn the_foot_of_a_divider_under_the_floating_day_is_no_label() {
        let label = |y0, y1| Rect {
            x0: 439,
            y0,
            x1: 641,
            y1,
        };
        let covered = |label: Rect| half_covered(&label, 403, 76, 56);
        // The floating day lies over all but the last rows of the divider.
        assert!(covered(label(490, 520)));
        // The whole divider in the same place, and one lower down that is cut by something
        // else.
        assert!(!covered(label(490, 556)));
        assert!(!covered(label(1247, 1277)));
    }

    #[test]
    fn a_text_seen_in_parts_is_one_text_only_where_no_line_can_be_missing() {
        let line = |y: usize, words: &str| {
            (
                Rect {
                    x0: 130,
                    y0: y,
                    x1: 500,
                    y1: y + 40,
                },
                words.to_string(),
            )
        };
        let mut part = Partial {
            side: Side::Right,
            seen: (1000.0, 1300.0),
            x: (114, 520),
            top: Some(1000.0),
            bottom: Some(1300.0),
            avatar: false,
            sender: None,
            time: None,
            said: None,
            said_from: None,
            kind: None,
            plain: true,
            text_to: None,
            // One look read down to 1190, the other from 1120 on: more than a line (56)
            // of both, and the line in it was read twice.
            read: vec![(1110.0, 1300.0), (1000.0, 1190.0)],
            lines: vec![
                line(1132, "three"),
                line(1188, "four"),
                line(1244, "five"),
                line(1020, "one"),
                line(1076, "two"),
                line(1133, "three"),
            ],
            cut_at: None,
            cut: false,
            words: None,
        };
        assert!(part.complete());
        assert_eq!(
            part.pieced(56.0, 700).as_deref(),
            Some("one\ntwo\nthree\nfour\nfive")
        );
        // The words of the foot of a text shown only in part are LINE's, also where a look
        // read them without seeing that they stand in one.
        part.cut_at = Some(1240.0 - DEEP);
        assert_eq!(
            part.pieced(56.0, 700).as_deref(),
            Some("one\ntwo\nthree\nfour")
        );
        part.cut_at = None;
        // Where the looks share less than a line, a line may have been cut in both.
        part.read = vec![(1160.0, 1300.0), (1000.0, 1190.0)];
        assert_eq!(part.pieced(56.0, 700), None);
        // With a card hanging under the text, the text is all that has to be read.
        part.read = vec![(1000.0, 1125.0)];
        part.lines.retain(|(line, _)| line.y1 < 1125);
        assert_eq!(part.pieced(56.0, 700), None);
        part.text_to = Some(1125.0);
        assert_eq!(part.pieced(56.0, 700).as_deref(), Some("one\ntwo"));
        // The words of that card, from a look that showed no text over it, are not its.
        part.lines.push(line(1244, "what lies behind it"));
        part.text_to = Some(1125.0 - DEEP);
        assert_eq!(part.pieced(56.0, 700).as_deref(), Some("one\ntwo"));
        // And a message of somebody else is not all there before its name was looked for.
        part.side = Side::Left;
        assert!(!part.complete());
    }

    /// A wallpaper with a pattern: squares of two blues, and a light picture in the middle.
    fn patterned() -> Canvas {
        let mut canvas = Canvas::new();
        for y in (0..2203).step_by(40) {
            for x in (0..1080).step_by(40) {
                let with = if (x / 40 + y / 40) % 2 == 0 {
                    [42, 58, 134]
                } else {
                    [70, 90, 170]
                };
                canvas.fill(x, y, x + 40, (y + 40).min(2203), with);
            }
        }
        canvas.fill(400, 900, 700, 1300, [230, 200, 210]);
        canvas
    }

    /// A day, a message of somebody else and one of one's own, from `y` down.
    fn chat_on(canvas: &mut Canvas, y: usize) {
        // The day: a field that darkens what is under it, with light words.
        for row in y..y + 66 {
            for x in 440..640 {
                let under = pixel(&canvas.0, x, row);
                canvas.fill(x, row, x + 1, row + 1, shaded(under));
            }
        }
        for word in 0..5 {
            canvas.fill(470 + word * 30, y + 18, 490 + word * 30, y + 48, WHITE);
        }
        canvas.fill(21, y + 100, 100, y + 179, [200, 90, 60]);
        canvas.fill(116, y + 110, 260, y + 136, BLACK);
        let foot = canvas.bubble(114, y + 149, 700, 2, WHITE);
        canvas.fill(717, foot - 36, 803, foot - 16, BLACK);
        let own = canvas.bubble(700, foot + 22, 1059, 1, GREEN);
        canvas.fill(597, own - 36, 683, own - 16, BLACK);
    }

    #[test]
    fn a_wallpaper_with_a_picture_is_learned_from_the_list_moving_over_it() {
        let mut wallpaper = Wallpaper::default();
        for y in [300, 520, 760, 1000, 1300, 1700] {
            let mut canvas = patterned();
            chat_on(&mut canvas, y);
            let flat = Layout::of(&canvas.0, METRICS, None);
            assert!(flat.plain < 0.9);
            assert!(wallpaper.add(&canvas.0, &flat));
        }
        wallpaper.settle();
        assert!(wallpaper.known() > 0.99, "{}", wallpaper.known());
        assert!(!wallpaper.plain([42, 58, 134]));
        assert_eq!(wallpaper.at(500, 1000), Some([230, 200, 210]));

        // The list somewhere it was not learned at, the messages over the picture.
        let mut canvas = patterned();
        chat_on(&mut canvas, 850);
        let layout = Layout::of(&canvas.0, METRICS, Some(&wallpaper));
        assert_eq!(layout.found.len(), 3, "{:#?}", layout.found);
        let Found::Label { frame, ground, .. } = &layout.found[0] else {
            panic!("a label")
        };
        assert_eq!(*ground, Ground::Shade);
        assert_eq!(
            (frame.x0, frame.y0, frame.x1, frame.y1),
            (440, 850, 640, 916)
        );
        let words = lines_by(*frame, 56.0, |x, y| {
            let under = wallpaper.at(x, y).unwrap();
            !near(pixel(&canvas.0, x, y), shaded(under), 40)
        });
        assert_eq!(words.len(), 1);
        assert_eq!((words[0].x0, words[0].x1), (470, 610));
        let Found::Message(other) = &layout.found[1] else {
            panic!("a message")
        };
        assert_eq!(other.side, Side::Left);
        assert!(other.avatar && other.sender.is_some() && other.time.is_some());
        let Found::Message(mine) = &layout.found[2] else {
            panic!("a message")
        };
        assert_eq!(mine.side, Side::Right);
        assert!(mine.time.is_some());
    }

    #[test]
    fn a_picture_that_shows_the_same_twice_teaches_nothing() {
        let mut wallpaper = Wallpaper::default();
        let mut canvas = patterned();
        chat_on(&mut canvas, 400);
        let flat = Layout::of(&canvas.0, METRICS, None);
        assert!(wallpaper.add(&canvas.0, &flat));
        assert!(!wallpaper.add(&canvas.0, &flat));
        assert_eq!(wallpaper.shots(), 1);
    }

    #[test]
    fn a_plain_wallpaper_is_known_as_plain() {
        let mut wallpaper = Wallpaper::default();
        for y in [300, 520, 760, 1000] {
            let mut canvas = Canvas::new();
            canvas.bubble(114, y, 700, 2, WHITE);
            let flat = Layout::of(&canvas.0, METRICS, None);
            wallpaper.add(&canvas.0, &flat);
        }
        wallpaper.settle();
        assert!(wallpaper.plain(WALL));
    }

    #[test]
    fn a_background_that_runs_into_another_colour_is_not_plain() {
        let graded = |steps: usize| {
            let mut canvas = Canvas::new();
            for y in 270..2203 {
                let step = ((y - 270) * steps / (2203 - 270)) as u8;
                canvas.fill(0, y, 1080, y + 1, [WALL[0], WALL[1], WALL[2] - step]);
            }
            canvas.bubble(114, 600, 700, 2, WHITE);
            Layout::of(&canvas.0, METRICS, None)
        };
        // Far enough that rows would be taken for something drawn: not plain.
        assert!(graded(30).plain < 0.9);
        assert!(graded(16).plain < 0.9);
        // So slightly that every row is still the background (the default light
        // background of LINE drifts like that): read as plain, and the bubble is found.
        let slight = graded(6);
        assert!(slight.plain >= 0.9);
        assert_eq!(slight.found.len(), 1, "{:#?}", slight.found);
        // A bar of another colour across the list is no gradient.
        let mut canvas = Canvas::new();
        canvas.fill(0, 900, 1080, 960, [150, 180, 200]);
        canvas.bubble(114, 600, 700, 2, WHITE);
        assert!(Layout::of(&canvas.0, METRICS, None).plain >= 0.9);
    }

    #[test]
    fn a_label_as_dark_as_the_wallpaper_is_found_by_its_words() {
        let dark = [26, 26, 26];
        let mut canvas = Canvas::new();
        canvas.fill(0, 0, 1080, 2203, dark);
        canvas.fill(0, 2203, 1080, 2400, [40, 40, 40]);
        canvas.fill(440, 300, 640, 366, [22, 22, 22]);
        for word in 0..5 {
            canvas.fill(470 + word * 30, 318, 490 + word * 30, 348, [200, 200, 200]);
        }
        canvas.bubble(114, 500, 600, 1, [60, 60, 60]);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 2, "{:#?}", layout.found);
        let Found::Label { frame, ground, .. } = &layout.found[0] else {
            panic!("a label")
        };
        assert_eq!(*ground, Ground::Bare);
        assert!(frame.x0 <= 470 && frame.x1 >= 610 && frame.y0 <= 318 && frame.y1 >= 348);
        assert_eq!(lines_of(&canvas.0, *frame, dark, 56.0).len(), 1);
    }

    #[test]
    fn a_notice_nearly_as_wide_as_the_screen_is_a_label() {
        // A notice of two lines whose field reaches almost from edge to edge, with a narrower
        // one under it, as LINE draws "… invited … to the group" over "… joined the group".
        let mut canvas = Canvas::new();
        let pill = [118, 146, 186];
        canvas.fill(56, 528, 1024, 636, pill);
        canvas.fill(480, 544, 600, 570, [240, 240, 240]);
        canvas.fill(90, 590, 990, 620, [240, 240, 240]);
        canvas.fill(360, 658, 720, 766, pill);
        canvas.fill(480, 674, 600, 700, [240, 240, 240]);
        canvas.fill(390, 720, 690, 750, [240, 240, 240]);
        canvas.bubble(114, 900, 600, 1, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 3, "{:#?}", layout.found);
        let Found::Label { frame, ground, .. } = &layout.found[0] else {
            panic!("a label, not {:#?}", layout.found[0])
        };
        assert_eq!(*ground, Ground::Field);
        assert!(frame.x0 <= 60 && frame.x1 >= 1020 && frame.y0 <= 530 && frame.y1 >= 634);
        assert!(matches!(layout.found[1], Found::Label { .. }));
        // A card as wide as the screen is higher than any notice and stays what it was.
        let mut canvas = Canvas::new();
        canvas.fill(56, 528, 1024, 1328, pill);
        canvas.fill(90, 590, 990, 620, [240, 240, 240]);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert!(
            layout
                .found
                .iter()
                .all(|one| !matches!(one, Found::Label { .. })),
            "{:#?}",
            layout.found
        );
    }

    #[test]
    fn a_bubble_of_one_sign_is_a_message() {
        let mut canvas = Canvas::new();
        canvas.fill(980, 500, 1059, 593, GREEN);
        canvas.fill(1000, 524, 1040, 564, BLACK);
        canvas.fill(880, 546, 966, 566, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(mine) = &layout.found[0] else {
            panic!("a message")
        };
        assert!(mine.side == Side::Right && mine.parts[0].text && mine.time.is_some());
    }

    /// Something drawn in many colours, as a photo or a sticker is.
    fn drawing(canvas: &mut Canvas, x0: usize, y0: usize, x1: usize, y1: usize) {
        for y in y0..y1 {
            for x in x0..x1 {
                let (across, down) = (x - x0, y - y0);
                let with = [
                    (60 + (across * 7 + down * 13) % 150) as u8,
                    (40 + (across * 3 + down * 5) % 120) as u8,
                    60,
                ];
                canvas.fill(x, y, x + 1, y + 1, with);
            }
        }
    }

    #[test]
    fn a_sticker_with_nothing_around_it_is_a_message() {
        let mut canvas = Canvas::new();
        // What is drawn of it begins inside its box, and its time stands beside the box.
        drawing(&mut canvas, 150, 600, 450, 860);
        canvas.fill(480, 850, 560, 870, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(sticker) = &layout.found[0] else {
            panic!("a message")
        };
        assert_eq!(sticker.side, Side::Left);
        assert!(sticker.parts[0].loose && !sticker.parts[0].text);
        assert_eq!(sticker.time.map(|time| time.y0), Some(850));
    }

    #[test]
    fn a_time_with_an_hour_of_two_digits_is_found_whole_beside_a_sticker_on_a_computer() {
        const WALL: Colour = [45, 46, 48];
        // As on a screen with two points for a unit: "下午 10:38" is 104 wide there, and
        // stands at the foot of the sticker's box, not of what is drawn of it.
        for (right, foot) in [(439, 700), (435, 722)] {
            let mut picture = Picture {
                width: 1328,
                height: 1200,
                pixels: WALL.repeat(1328 * 1200),
            };
            let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, of: Colour| {
                for y in y0..y1 {
                    for x in x0..x1 {
                        picture.pixels[(y * 1328 + x) * 3..][..3].copy_from_slice(&of);
                    }
                }
            };
            fill(24, 380, 100, 456, [200, 90, 60]);
            for step in 0..29 {
                let (dx, y) = (step % 7 * 6, 404 + step * 10);
                let shade = 120 + (step * 37 % 130) as u8;
                fill(150 + dx, y, right - 30 - dx, y + 10, [250, shade, 200]);
            }
            fill(150, 540, right, 560, [90, 50, 20]);
            for glyph in 0..8 {
                let x = 485 + glyph * 13;
                fill(x, foot - 23, x + 11, foot, [150, 150, 150]);
            }
            let desk = Desk {
                left: 0,
                line: 100,
                bottom: 1190,
            };
            let layout = Layout::by(&picture, &Measures::desk(&desk, 2.0), None);
            let time = layout.found.iter().find_map(|found| match found {
                Found::Message(message) if message.frame.y0 < 500 => message.time,
                _ => None,
            });
            assert_eq!(
                time,
                Some(Rect {
                    x0: 485,
                    y0: foot - 23,
                    x1: 485 + 7 * 13 + 11,
                    y1: foot
                })
            );
        }
    }

    #[test]
    fn the_name_over_a_sticker_at_the_edge_of_the_bubbles_is_found() {
        let mut canvas = Canvas::new();
        // The face and the name stand by the box of the sticker, which is not seen: what
        // is drawn of it begins lower, here at the very edge where bubbles begin.
        canvas.fill(21, 605, 100, 684, [200, 90, 60]);
        canvas.fill(116, 615, 260, 641, BLACK);
        drawing(&mut canvas, 114, 700, 300, 900);
        drawing(&mut canvas, 300, 800, 420, 900);
        canvas.fill(450, 880, 530, 900, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let stickers: Vec<&Message> = layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Message(message) if !message.parts[0].text => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(stickers.len(), 1, "{:#?}", layout.found);
        assert!(!stickers[0].parts[0].loose, "{:#?}", stickers[0]);
        assert!(stickers[0].avatar);
        assert_eq!(stickers[0].sender.map(|name| name.y0), Some(615));
    }

    #[test]
    fn a_round_button_beside_a_sticker_is_no_label() {
        let mut canvas = Canvas::new();
        drawing(&mut canvas, 150, 600, 450, 860);
        canvas.fill(480, 850, 560, 870, BLACK);
        // The button to keep the sticker, in the middle of the screen as a label would be,
        // but as high as it is wide; and a day under it, which is a label.
        canvas.fill(498, 690, 582, 774, WHITE);
        canvas.fill(520, 712, 560, 752, BLACK);
        canvas.fill(440, 950, 640, 1016, WHITE);
        canvas.fill(470, 968, 610, 998, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let labels: Vec<Rect> = layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Label { frame, .. } => Some(*frame),
                _ => None,
            })
            .collect();
        assert_eq!(labels.len(), 1, "{:#?}", layout.found);
        assert_eq!(labels[0].y0, 950);
        assert!(
            layout
                .found
                .iter()
                .all(|one| !matches!(one, Found::Unread { .. })),
            "{:#?}",
            layout.found
        );
    }

    #[test]
    fn the_bar_at_the_edge_does_not_hide_a_sticker_beside_it() {
        let mut canvas = Canvas::new();
        drawing(&mut canvas, 150, 600, 450, 860);
        canvas.fill(480, 850, 560, 870, BLACK);
        // The bar that shows how far the list is scrolled, while it is still there.
        canvas.fill(1053, 500, 1062, 900, [120, 120, 120]);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let stickers = layout
            .found
            .iter()
            .filter(|one| {
                matches!(one, Found::Message(message)
                    if message.parts[0].loose && !message.parts[0].text)
            })
            .count();
        assert_eq!(stickers, 1, "{:#?}", layout.found);
        assert!(
            !layout
                .found
                .iter()
                .any(|one| matches!(one, Found::Unread { .. }))
        );
    }

    #[test]
    fn a_line_whose_end_the_bar_covers_is_still_a_text() {
        // The bar over the right end of all of it, the round corners included, and one that
        // ends beside the lower corner.
        for over in [8, -20] {
            let mut canvas = Canvas::new();
            let foot = canvas.bubble(600, 600, 1059, 1, GREEN);
            let until = foot.checked_add_signed(over).unwrap();
            canvas.fill(1052, 590, 1060, until, [104, 114, 143]);
            // What the corner leaves under the bar.
            canvas.fill(1052, until, 1060, foot + 8, WALL);
            let layout = Layout::of(&canvas.0, METRICS, None);
            let Some(Found::Message(message)) = layout.found.first() else {
                panic!("a message: {:#?}", layout.found)
            };
            assert_eq!(message.side, Side::Right);
            assert!(message.parts[0].text, "{over}: {:?}", message.parts);
            assert_eq!((message.frame.x0, message.frame.x1), (600, 1059));
        }
    }

    #[test]
    fn a_text_without_a_time_and_the_card_under_it_are_one_message() {
        let mut canvas = Canvas::new();
        // An address, and under it what lies behind it; the time stands beside the card.
        let foot = canvas.bubble(114, 500, 800, 1, WHITE);
        drawing(&mut canvas, 114, foot + 21, 640, foot + 321);
        canvas.fill(657, foot + 285, 740, foot + 305, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(message) = &layout.found[0] else {
            panic!("a message")
        };
        assert_eq!(message.parts.len(), 2);
        assert!(message.parts[0].text && !message.parts[0].under);
        assert!(message.parts[1].under);
        assert_eq!((message.frame.y0, message.frame.y1), (500, foot + 321));
        assert!(message.time.is_some() && message.time_sure);
    }

    /// A chat on a background of one colour, the list `y` down: a text of somebody else,
    /// a sticker and a text of one's own.
    fn on_one_colour(wall: Colour, y: usize) -> Picture {
        let mut canvas = Canvas::new();
        canvas.fill(0, 0, 1080, 2203, wall);
        let foot = canvas.bubble(114, y, 700, 2, WHITE);
        drawing(&mut canvas, 114, foot + 60, 414, foot + 360);
        canvas.bubble(700, foot + 420, 1059, 1, GREEN);
        canvas.0
    }

    #[test]
    fn a_background_of_any_one_colour_is_not_taken_for_a_picture() {
        // The default of the light and of the dark theme, and colours one may pick.
        for wall in [
            WALL,
            [17, 17, 17],
            [0, 0, 0],
            [255, 214, 221],
            [255, 240, 170],
            [40, 90, 60],
            [120, 80, 160],
            [128, 128, 128],
            // Plain colours measured on chats whose background a user had changed.
            [186, 213, 217],
            [255, 255, 255],
            [193, 210, 230],
            [45, 46, 48],
            [37, 41, 51],
        ] {
            let looks: Vec<Layout> = [400, 880, 1300]
                .iter()
                .map(|y| Layout::of(&on_one_colour(wall, *y), METRICS, None))
                .collect();
            for pair in looks.windows(2) {
                assert!(pair[1].plain >= 0.9, "{wall:?}: {}", pair[1].plain);
                assert!(!stays(&pair[0].strays, &pair[1].strays), "{wall:?}");
            }
        }
    }

    #[test]
    fn a_picture_in_the_background_stays_while_the_list_moves() {
        // The left edge of one colour, as some backgrounds have it: the picture is told by
        // what stays alone.
        let look = |y: usize| {
            let mut canvas = Canvas::new();
            drawing(&mut canvas, 300, 400, 1000, 2000);
            canvas.bubble(114, y, 700, 2, WHITE);
            Layout::of(&canvas.0, METRICS, None)
        };
        let looks = [look(500), look(900), look(1400)];
        assert!(looks.iter().all(|l| l.plain >= 0.9));
        assert!(stays(&looks[0].strays, &looks[1].strays));
        assert!(stays(&looks[1].strays, &looks[2].strays));
        // And where the edge shows it, it is told from one look.
        assert!(Layout::of(&patterned().0, METRICS, None).plain < 0.9);
    }

    #[test]
    fn the_same_thing_sent_twice_is_no_picture_in_the_background() {
        // Two fields of one colour, the list moved by what they are apart: they show the
        // same where they lie over each other, and a colour alone tells no place. (What is
        // drawn the same twice does look as if it stayed, once: so it is believed only
        // when it happens several times in a row.)
        let look = |y: usize| {
            let mut canvas = Canvas::new();
            for at in [y, y + 400] {
                canvas.fill(114, at, 514, at + 300, [250, 160, 20]);
            }
            canvas.bubble(700, y + 800, 1059, 1, GREEN);
            Layout::of(&canvas.0, METRICS, None)
        };
        assert!(!stays(&look(500).strays, &look(900).strays));
    }

    #[test]
    fn a_photo_that_is_gone_is_a_photo_and_no_text() {
        let mut canvas = Canvas::new();
        // The field LINE draws for a photo it no longer has, with its sign in the middle.
        canvas.fill(114, 500, 424, 810, WHITE);
        canvas.fill(249, 635, 289, 675, BLACK);
        canvas.fill(441, 774, 527, 794, BLACK);
        // A text of one sign is still a text.
        canvas.bubble(114, 900, 214, 1, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let parts: Vec<&Part> = layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Message(message) => Some(&message.parts[0]),
                _ => None,
            })
            .collect();
        assert_eq!(parts.len(), 2, "{:#?}", layout.found);
        assert!(!parts[0].text && parts[0].solid >= 0.9 && !parts[0].loose);
        assert!(parts[1].text);
    }

    #[test]
    fn a_photo_that_is_gone_has_round_corners() {
        // The corners of the field are cut round, further in than a few dots (more so on
        // a phone of a lower density), and the wallpaper shows there: that is no sign.
        let mut canvas = Canvas::new();
        canvas.fill(114, 500, 424, 810, WHITE);
        for (x, y) in [(114, 500), (376, 500), (114, 762), (376, 762)] {
            for dy in 0..48usize {
                for dx in 0..48usize {
                    let from_x = if x == 114 { 48 - dx } else { dx + 1 };
                    let from_y = if y == 500 { 48 - dy } else { dy + 1 };
                    if from_x * from_x + from_y * from_y > 48 * 48 {
                        canvas.fill(x + dx, y + dy, x + dx + 1, y + dy + 1, WALL);
                    }
                }
            }
        }
        canvas.fill(249, 635, 289, 675, BLACK);
        canvas.fill(441, 774, 527, 794, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let photo = layout.found.iter().find_map(|one| match one {
            Found::Message(message) if message.parts[0].frame.height() > 250 => {
                Some(message.parts[0].clone())
            }
            _ => None,
        });
        assert!(
            photo.is_some_and(|part| !part.text && !part.loose),
            "{:?}",
            layout.found
        );
    }

    #[test]
    fn the_card_of_a_file_is_told_from_a_text() {
        let mut canvas = Canvas::new();
        // The sign of the file, and its name, until when and how large beside it.
        canvas.fill(114, 500, 700, 734, WHITE);
        canvas.fill(146, 532, 282, 668, [200, 40, 40]);
        canvas.fill(316, 526, 600, 570, BLACK);
        canvas.fill(316, 584, 680, 612, BLACK);
        canvas.fill(316, 626, 560, 654, BLACK);
        canvas.fill(717, 698, 803, 718, BLACK);
        // A text of four lines is higher, and its words begin at the edge.
        canvas.bubble(114, 900, 700, 4, WHITE);
        // The same as LINE draws it in a chat of one's own files: lower, the lines closer,
        // the sign smaller.
        canvas.fill(417, 1300, 1059, 1505, GREEN);
        canvas.fill(482, 1370, 552, 1434, WHITE);
        canvas.fill(620, 1343, 1024, 1384, BLACK);
        canvas.fill(620, 1397, 900, 1422, BLACK);
        canvas.fill(620, 1437, 760, 1457, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let parts: Vec<&Part> = layout
            .found
            .iter()
            .filter_map(|one| match one {
                Found::Message(message) => Some(&message.parts[0]),
                _ => None,
            })
            .collect();
        assert_eq!(parts.len(), 3, "{:#?}", layout.found);
        assert!(parts[0].file && parts[0].text);
        assert!(!parts[1].file && parts[1].text);
        assert!(parts[2].file && parts[2].text);
    }

    #[test]
    fn a_sticker_in_answer_is_one_message_with_what_it_answers() {
        let mut canvas = Canvas::new();
        // The bubble holds only what is answered and has no time; the sticker under it
        // has the time.
        let foot = canvas.bubble(114, 500, 600, 1, WHITE);
        drawing(&mut canvas, 150, foot + 70, 450, foot + 330);
        canvas.fill(480, foot + 320, 560, foot + 340, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(message) = &layout.found[0] else {
            panic!("a message")
        };
        assert_eq!(message.parts.len(), 2);
        assert!(message.parts[0].text && message.parts[0].under);
        assert!(message.parts[1].loose && !message.parts[1].under);
        assert!(message.time.is_some());
    }

    #[test]
    fn what_is_drawn_and_not_made_out_is_said_to_be_there() {
        let mut canvas = Canvas::new();
        // A card that runs out over the edge of the screen is on neither side.
        canvas.bubble(114, 400, 600, 1, WHITE);
        drawing(&mut canvas, 300, 700, 1080, 1100);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 2, "{:#?}", layout.found);
        let Found::Unread { frame } = &layout.found[1] else {
            panic!("something not made out: {:#?}", layout.found)
        };
        assert_eq!((frame.y0, frame.y1), (700, 1100));
    }

    #[test]
    fn how_far_the_list_went_is_told_by_the_pictures() {
        let look = |y: usize| {
            let mut canvas = Canvas::new();
            // Something that stands where it is while the list moves: it tells nothing.
            drawing(&mut canvas, 440, 290, 640, 350);
            canvas.bubble(114, y, 600, 1, WHITE);
            drawing(&mut canvas, 114, y + 150, 640, y + 450);
            let layout = Layout::of(&canvas.0, METRICS, None);
            marks(&canvas.0, &layout, false)
        };
        let (before, lower, same) = (look(500), look(800), look(500));
        assert_eq!(moved_by(&before, &lower), Some(300.0));
        assert_eq!(moved_by(&lower, &before), Some(-300.0));
        assert_eq!(moved_by(&before, &same), Some(0.0));
        // The same thing twice, one under the other: two distances are said as often. Which
        // of them it was is told by how far the finger went, and by nothing else.
        let alike = |tops: &[usize]| {
            let mut canvas = Canvas::new();
            for at in tops {
                drawing(&mut canvas, 114, *at, 640, at + 300);
            }
            let layout = Layout::of(&canvas.0, METRICS, None);
            marks(&canvas.0, &layout, false)
        };
        let (before, after) = (alike(&[400, 900]), alike(&[500, 1000, 1500]));
        assert_eq!(moved_by(&before, &after), None);
        assert_eq!(moved_near(&before, &after, Some(660.0)), Some(600.0));
        assert_eq!(moved_near(&before, &after, Some(110.0)), Some(100.0));
        assert_eq!(moved_near(&before, &after, Some(350.0)), None);
        // Nothing to tell it by: no word, rather than a guess.
        let empty = marks(
            &Canvas::new().0,
            &Layout::of(&Canvas::new().0, METRICS, None),
            false,
        );
        assert_eq!(moved_by(&empty, &empty), None);
    }

    /// What a list 500 rows high shows, from row 100 of a picture 700 high, when its top
    /// stands at `top` of a chat in which every row shows something of its own, but for a
    /// sticker 100 rows high that was sent at each of `stickers`.
    fn stretch_of_chat(top: i64, stickers: &[i64]) -> Vec<u64> {
        let mut all = vec![0u64; 700];
        for (y, mark) in all.iter_mut().enumerate().take(600).skip(100) {
            let at = top + y as i64 - 100;
            let shown = match stickers.iter().find(|s| (**s..**s + 100).contains(&at)) {
                Some(sticker) => 1_000_000 + at - sticker,
                None => at,
            };
            *mark = (shown as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        }
        all
    }

    #[test]
    fn a_look_is_found_again_by_one_taken_some_time_before() {
        let before = stretch_of_chat(5_000, &[]);
        // 380 on, towards the older messages: 120 rows of the two are the same ones.
        let on = stretch_of_chat(4_620, &[]);
        assert_eq!(stands_at(&before, &on), Some(380.0));
        assert_eq!(stands_at(&on, &before), Some(-380.0));
        // More than a screen on: nothing of it was seen.
        assert_eq!(stands_at(&before, &stretch_of_chat(4_400, &[])), None);
    }

    #[test]
    fn photos_one_after_another_do_not_say_where_a_look_stands() {
        // The same photo every 140 rows, as far as both looks reach: one lies over the
        // other 60 on, 200 on, 80 back, and nothing says which.
        let photos = |top: i64| -> Vec<u64> {
            let mut all = vec![0u64; 700];
            for (y, mark) in all.iter_mut().enumerate().take(600).skip(100) {
                let at = (top + y as i64).rem_euclid(140);
                if at < 120 {
                    *mark = (at as u64 + 7).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
                }
            }
            all
        };
        let (before, on) = (photos(5_000), photos(4_940));
        assert_eq!(stands_at(&before, &on), None);
        // Two looks in a row are told apart by how far the finger went.
        assert_eq!(moved_near(&before, &on, Some(220.0)), Some(200.0));
    }

    #[test]
    fn what_stands_in_a_chat_twice_does_not_say_where_a_look_stands() {
        // The same sticker far apart in the chat, in view in both looks: its rows say a
        // distance, as they would of two looks in a row, but nothing around it agrees.
        let before = stretch_of_chat(5_000, &[5_100]);
        let elsewhere = stretch_of_chat(1_000, &[1_300]);
        assert_eq!(moved_by(&before, &elsewhere), Some(200.0));
        assert_eq!(stands_at(&before, &elsewhere), None);
        // Seen again where it was, the look is found.
        let back = stretch_of_chat(4_900, &[5_100]);
        assert_eq!(stands_at(&before, &back), Some(100.0));
    }

    #[test]
    fn fields_inside_a_card_are_part_of_the_card() {
        let mut canvas = Canvas::new();
        // A card of one's own: a picture, with two fields of words in its right half.
        for y in 600..900 {
            for x in 500..1059 {
                let with = [
                    (60 + (x * 7 + y * 13) % 150) as u8,
                    (40 + (x * 3 + y * 5) % 120) as u8,
                    60,
                ];
                canvas.fill(x, y, x + 1, y + 1, with);
            }
        }
        canvas.fill(780, 660, 1059, 790, GREEN);
        canvas.fill(780, 850, 1059, 900, GREEN);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 1, "{:#?}", layout.found);
        let Found::Message(card) = &layout.found[0] else {
            panic!("a message")
        };
        assert_eq!(card.parts.len(), 1);
        assert!(!card.parts[0].text);
        assert_eq!((card.frame.y0, card.frame.y1), (600, 900));
    }

    #[test]
    fn the_words_of_a_card_under_its_picture_are_all_read() {
        let mut canvas = Canvas::new();
        // A picture, and right under it a field of the same width with a line across it:
        // what the card says, and its foot.
        canvas.fill(114, 600, 700, 900, [142, 182, 194]);
        canvas.fill(114, 900, 700, 1100, WHITE);
        canvas.fill(140, 930, 500, 960, BLACK);
        canvas.fill(114, 1100, 700, 1102, [230, 230, 230]);
        canvas.fill(114, 1102, 700, 1160, WHITE);
        canvas.fill(140, 1120, 300, 1145, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let Some(Found::Message(card)) = layout.found.first() else {
            panic!("a message: {:#?}", layout.found)
        };
        let field = card.parts.last().unwrap();
        assert_eq!((field.frame.y0, field.frame.y1), (900, 1160), "{card:#?}");
        assert_eq!(field.text_from, 900);
    }

    #[test]
    fn the_foot_of_a_card_is_told_from_an_answer() {
        let mut canvas = Canvas::new();
        let grey = [42, 42, 42];
        canvas.fill(0, 270, 1080, 2203, [26, 26, 26]);
        // What a note says, a line, and its foot: a word at the left, a sign at the right.
        canvas.fill(114, 600, 700, 760, grey);
        canvas.fill(114, 763, 700, 850, grey);
        canvas.fill(140, 790, 300, 820, WHITE);
        canvas.fill(660, 795, 672, 815, WHITE);
        let foot = Rect {
            x0: 114,
            y0: 763,
            x1: 700,
            y1: 850,
        };
        assert!(foot_of_a_card(&canvas.0, foot, grey, 1.0));
        // An answer under the message it answers: words from the left, no sign.
        canvas.fill(660, 795, 672, 815, grey);
        assert!(!foot_of_a_card(&canvas.0, foot, grey, 1.0));
        canvas.fill(140, 790, 672, 820, WHITE);
        assert!(!foot_of_a_card(&canvas.0, foot, grey, 1.0));
    }

    #[test]
    fn a_faint_texture_under_the_chat_does_not_hide_how_far_it_went() {
        // The same bubbles, 307 further down, on a wallpaper that is a little lighter or
        // darker from place to place and stays where it is.
        let look = |down: usize| {
            let mut canvas = Canvas::new();
            for y in 270..2203 {
                for x in 0..1080 {
                    let faint = ((x / 7 + y / 5) % 6) as u8;
                    let wall = [WALL[0] - faint, WALL[1] + faint, WALL[2] - faint];
                    canvas.fill(x, y, x + 1, y + 1, wall);
                }
            }
            for (at, lines) in [(500, 1), (720, 3), (1100, 2)] {
                canvas.bubble(114, at + down, 700 + at / 10, lines, WHITE);
            }
            // Words differ from row to row, as bars of one colour do not.
            for y in 0..120 {
                let x = 160 + (y * 37) % 400;
                canvas.fill(x, 1130 + y + down, x + 30, 1131 + y + down, GREEN);
            }
            let layout = Layout::of(&canvas.0, METRICS, None);
            marks(&canvas.0, &layout, false)
        };
        assert_eq!(moved_by(&look(0), &look(307)), Some(307.0));
        // A line two dots wide tells a row, too, where nothing else is in it.
        let mut canvas = Canvas::new();
        canvas.bubble(114, 500, 700, 1, WHITE);
        canvas.fill(300, 900, 302, 960, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        let told = marks(&canvas.0, &layout, false);
        assert!(told[900..960].iter().all(|mark| *mark != 0));
    }

    #[test]
    fn a_shade_over_the_last_rows_of_the_list_ends_it() {
        let look = |shade: bool| {
            let mut canvas = Canvas::new();
            // A text that goes on under the foot of the list.
            canvas.fill(114, 1500, 700, 2203, [42, 42, 42]);
            for line in 0..11 {
                canvas.fill(150, 1524 + line * 56, 600, 1564 + line * 56, WHITE);
            }
            if shade {
                for y in 2096..2203 {
                    for x in 0..1080 {
                        let was = pixel(&canvas.0, x, y);
                        canvas.fill(x, y, x + 1, y + 1, was.map(|part| part / 7));
                    }
                }
            }
            Layout::of(&canvas.0, METRICS, None)
        };
        let (plain, shaded) = (look(false), look(true));
        assert_eq!(plain.bottom, 2203);
        assert_eq!(shaded.bottom, 2096);
        let Some(Found::Message(message)) = shaded.found.last() else {
            panic!("a message: {:#?}", shaded.found)
        };
        assert_eq!(message.parts.len(), 1, "{message:#?}");
        assert_eq!(message.frame.y1, 2096);
    }

    #[test]
    fn a_card_is_told_from_a_photo_by_how_it_ends() {
        // What a poll says, on white, a thin line from edge to edge, and its foot.
        let card = |line: Colour, sign: Colour| {
            let mut canvas = Canvas::new();
            canvas.fill(114, 900, 700, 1400, WHITE);
            canvas.fill(140, 930, 500, 960, BLACK);
            canvas.fill(114, 1300, 700, 1301, line);
            canvas.fill(140, 1330, 300, 1360, BLACK);
            canvas.fill(660, 1335, 672, 1355, sign);
            canvas
        };
        let field = Rect {
            x0: 114,
            y0: 900,
            x1: 700,
            y1: 1400,
        };
        let faint = [243, 243, 243];
        assert!(ends_as_a_card(&card(faint, BLACK).0, field, WHITE, 1.0));
        // Without the line, or without the sign that it opens, it is none.
        assert!(!ends_as_a_card(&card(WHITE, BLACK).0, field, WHITE, 1.0));
        assert!(!ends_as_a_card(&card(faint, WHITE).0, field, WHITE, 1.0));
    }

    #[test]
    fn a_text_shown_only_in_part_is_told_from_a_card() {
        let grey = [42, 42, 42];
        // A long text, a thin line from edge to edge, and under it words where the text
        // begins and an arrow at the right.
        let shown = |line: Colour, arrow: Colour| {
            let mut canvas = Canvas::new();
            canvas.bubble(114, 700, 837, 10, grey);
            canvas.fill(114, 1297, 837, 1384, grey);
            canvas.fill(114, 1298, 837, 1299, line);
            canvas.fill(146, 1330, 270, 1362, [140, 140, 140]);
            canvas.fill(784, 1332, 796, 1354, arrow);
            canvas
        };
        let field = Rect {
            x0: 114,
            y0: 700,
            x1: 837,
            y1: 1384,
        };
        let (faint, arrow) = ([56, 56, 56], [140, 140, 140]);
        let part = shown(faint, arrow);
        assert_eq!(line_over_a_foot(&part.0, field, grey, 1.0), Some(1298));
        assert!(!foot_has_a_sign(&part.0, field, 1298, grey, 1.0));
        // Without the line or the arrow the text is all there.
        assert_eq!(
            line_over_a_foot(&shown(grey, arrow).0, field, grey, 1.0),
            None
        );
        assert_eq!(
            line_over_a_foot(&shown(faint, grey).0, field, grey, 1.0),
            None
        );
        // The foot of a card begins with its coloured sign, on a grey ground and on green.
        let mut card = shown(faint, arrow);
        card.fill(140, 1324, 177, 1361, [76, 196, 100]);
        assert!(foot_has_a_sign(&card.0, field, 1298, grey, 1.0));
        let mut own = Canvas::new();
        own.fill(114, 700, 837, 1384, GREEN);
        own.fill(146, 1330, 270, 1362, BLACK);
        assert!(!foot_has_a_sign(&own.0, field, 1298, GREEN, 1.0));
        own.fill(150, 1336, 166, 1350, WHITE);
        assert!(foot_has_a_sign(&own.0, field, 1298, GREEN, 1.0));
    }

    #[test]
    fn a_card_shows_only_a_part_where_its_words_end_in_one_sign_of_dots() {
        for cut in ["and so on…", "and so on ... ", "well..", "…"] {
            assert!(ends_in_dots(cut), "{cut}");
        }
        // Without them, and with more than one such sign, it is what somebody wrote.
        for whole in ["and so on", "and so on.", "well……", "well......", ""] {
            assert!(!ends_in_dots(whole), "{whole}");
        }
    }

    #[test]
    fn a_line_across_a_bubble_does_not_make_two_of_it() {
        let mut canvas = Canvas::new();
        // The message answered, a line, the answer: one bubble, and its words are the answer.
        let upper = canvas.bubble(500, 600, 1059, 1, GREEN);
        let foot = canvas.bubble(500, upper + 5, 1059, 2, GREEN);
        canvas.fill(397, foot - 36, 483, foot - 16, BLACK);
        // Two messages, each with its time, stay two.
        let first = canvas.bubble(500, foot + 200, 1059, 1, GREEN);
        canvas.fill(397, first - 36, 483, first - 16, BLACK);
        let second = canvas.bubble(500, first + 22, 1059, 1, GREEN);
        canvas.fill(397, second - 36, 483, second - 16, BLACK);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.found.len(), 3, "{:#?}", layout.found);
        let Found::Message(whole) = &layout.found[0] else {
            panic!("a message")
        };
        assert_eq!(whole.parts.len(), 1);
        assert_eq!(whole.parts[0].text_from, upper + 5);
        assert!(whole.time_sure);
    }

    #[test]
    fn a_time_is_hours_and_minutes() {
        assert!(is_time("4:59 PM"));
        assert!(is_time("23:20"));
        assert!(is_time("下午 3:07"));
        assert!(!is_time("2027"));
        assert!(!is_time("see you at 3:07 tomorrow"));
    }

    #[test]
    fn what_lies_over_the_list_is_told_on_a_wallpaper_with_a_picture() {
        let mut canvas = patterned();
        // An advertisement right across, and an announcement with a margin under it.
        canvas.fill(0, 270, 1080, 535, WHITE);
        canvas.fill(11, 545, 1069, 665, WHITE);
        let layout = Layout::of(&canvas.0, METRICS, None);
        assert_eq!(layout.free_from, 665);
    }

    #[test]
    fn lines_become_one_text_as_they_were_written() {
        let at = |x1, y0| Rect {
            x0: 0,
            y0,
            x1,
            y1: y0 + 40,
        };
        let lines = vec![
            (at(500, 0), "第一行寫滿了".to_string()),
            (at(200, 56), "接著的字".to_string()),
            (at(480, 112), "see you".to_string()),
            (at(300, 168), "there".to_string()),
        ];
        assert_eq!(joined(&lines, true), "第一行寫滿了接著的字\nsee you there");
    }

    #[test]
    fn a_title_loses_the_number_of_members() {
        assert_eq!(title_of("家人 (12)"), "家人");
        assert_eq!(title_of("家人（3）"), "家人");
        assert_eq!(title_of("計畫 (草稿)"), "計畫 (草稿)");
    }
}
