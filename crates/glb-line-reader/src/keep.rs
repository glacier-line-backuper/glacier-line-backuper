//! The screens a chat was read from, handed over beside its transcript (`--keep-screens`), so
//! that whoever reads the backup can go back and look at what LINE showed.
//!
//! Only the part of the screen the messages are in is kept. The pictures are written while
//! the chat is read, by a thread of their own, into a folder that is called unfinished until
//! the reading is done; a reading goes from the newest message back, so their names count
//! down, and the folder is in the order of the chat whenever it breaks off. In the end the
//! pictures that show nothing the others do not show are taken out, and the rest are numbered
//! from the oldest on.

use crate::line::parse::MEDIA_PLACEHOLDER;
use crate::line::{Media, Transcript, stands_for};
use crate::ui::Frame;
use crate::vlm::Picture;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

/// A picture as it came: packed by the system, or as its dots.
pub enum Dots {
    Png(Vec<u8>),
    Plain(Picture),
}

impl Dots {
    pub fn picture(self) -> Result<Picture> {
        match self {
            Dots::Png(png) => Picture::decode(&png),
            Dots::Plain(picture) => Ok(picture),
        }
    }
}

/// What a look at the messages showed.
pub struct Shown {
    pub dots: Dots,
    /// The part of the picture the messages are in: left, top, width, height, in its dots.
    pub part: (u32, u32, u32, u32),
    /// Where that part is from its upper to its lower edge, in the units rows are told in.
    pub from: f64,
    pub to: f64,
}

impl Shown {
    /// The place `area` of a picture that has `scale` dots for a unit and begins at
    /// (`left`, `top`) of the screen.
    pub fn of(dots: Dots, area: Frame, left: f64, top: f64, scale: f64) -> Self {
        let dot = |length: f64| (length * scale).round().max(0.0) as u32;
        Self {
            dots,
            part: (
                dot(area.x - left),
                dot(area.y - top),
                dot(area.width),
                dot(area.height),
            ),
            from: area.y,
            to: area.bottom(),
        }
    }
}

/// Two places closer than this are the same.
const SAME: f64 = 3.0;

/// One kept picture, by places in the chat: what it covers, and the rows it shows whole.
#[derive(Debug, Clone)]
struct Shot {
    id: u32,
    from: f64,
    to: f64,
    /// Which stretch of the chat it was seen in, where the chat is read in stretches.
    stretch: usize,
    rows: Vec<(f64, f64)>,
}

/// The kept pictures with what each shows of the chat.
#[derive(Debug, Default)]
pub struct Shots {
    all: Vec<Shot>,
}

fn same_row(a: (f64, f64), b: (f64, f64)) -> bool {
    let shared = a.1.min(b.1) - a.0.max(b.0);
    shared * 2.0 > (a.1 - a.0).max(b.1 - b.0)
}

/// How much of the way `from`..`to` the given ways leave open.
fn left_open(from: f64, to: f64, mut ways: Vec<(f64, f64)>) -> f64 {
    ways.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut at, mut open) = (from, 0.0);
    for (start, end) in ways {
        if start > at {
            open += start.min(to) - at;
        }
        at = at.max(end);
        if at >= to {
            return open;
        }
    }
    open + (to - at)
}

impl Shots {
    /// Whether a look over `from`..`to` that shows these rows whole shows anything the kept
    /// pictures do not: a row, or a good part of a message too high to be seen whole.
    pub fn wants(&self, from: f64, to: f64, rows: &[(f64, f64)]) -> bool {
        let near: Vec<&Shot> = self
            .all
            .iter()
            .filter(|shot| shot.from < to && shot.to > from)
            .collect();
        rows.iter().any(|row| {
            !near
                .iter()
                .any(|shot| shot.rows.iter().any(|known| same_row(*known, *row)))
        }) || left_open(from, to, near.iter().map(|s| (s.from, s.to)).collect()) > (to - from) * 0.3
    }

    pub fn add(&mut self, id: u32, from: f64, to: f64, stretch: usize, rows: Vec<(f64, f64)>) {
        self.all.push(Shot {
            id,
            from,
            to,
            stretch,
            rows,
        });
    }

    /// What stands at this place now is not what the pictures show there.
    pub fn forget(&mut self, row: (f64, f64)) {
        for shot in &mut self.all {
            shot.rows.retain(|known| !same_row(*known, row));
        }
    }

    /// The places of a stretch (or of all) turned out to lie `by` further on, in `into`.
    pub fn laid(&mut self, stretch: Option<usize>, into: usize, by: f64) {
        for shot in self
            .all
            .iter_mut()
            .filter(|shot| stretch.is_none_or(|stretch| shot.stretch == stretch))
        {
            shot.stretch = into;
            shot.from += by;
            shot.to += by;
            for row in &mut shot.rows {
                row.0 += by;
                row.1 += by;
            }
        }
    }

    /// Leave out what the others show as well, and put the rest in the order of the chat.
    pub fn thin(&mut self) {
        self.all.sort_by(|a, b| a.from.total_cmp(&b.from));
        let mut at = 0;
        while at < self.all.len() {
            let one = &self.all[at];
            let others: Vec<&Shot> = self
                .all
                .iter()
                .enumerate()
                .filter(|(other, shot)| *other != at && shot.from < one.to && shot.to > one.from)
                .map(|(_, shot)| shot)
                .collect();
            let known = one.rows.iter().all(|row| {
                others
                    .iter()
                    .any(|shot| shot.rows.iter().any(|other| same_row(*row, *other)))
            });
            let ways = others.iter().map(|shot| (shot.from, shot.to)).collect();
            if known && left_open(one.from, one.to, ways) <= SAME.min((one.to - one.from) * 0.01) {
                self.all.remove(at);
            } else {
                at += 1;
            }
        }
    }

    /// A picture that shows the whole row, and where in it, from 0 at its top to 1.
    fn whole(&self, row: (f64, f64)) -> Option<(u32, f64, f64)> {
        self.all.iter().find_map(|shot| {
            let high = shot.to - shot.from;
            let seen = *shot.rows.iter().find(|known| same_row(**known, row))?;
            let inside = seen.0 >= shot.from - SAME && seen.1 <= shot.to + SAME && high > 0.0;
            let at = |place: f64| ((place - shot.from) / high).clamp(0.0, 1.0);
            inside.then(|| (shot.id, at(seen.0), at(seen.1)))
        })
    }

    /// The pictures a row is seen in: those that show it whole, or, if none does, all that
    /// show a part of it.
    fn showing(&self, row: (f64, f64)) -> Vec<u32> {
        let whole: Vec<u32> = self
            .all
            .iter()
            .filter(|shot| shot.rows.iter().any(|known| same_row(*known, row)))
            .map(|shot| shot.id)
            .collect();
        if !whole.is_empty() {
            return whole;
        }
        let least = ((row.1 - row.0) * 0.05).min(SAME);
        self.all
            .iter()
            .filter(|shot| row.1.min(shot.to) - row.0.max(shot.from) > least)
            .map(|shot| shot.id)
            .collect()
    }
}

/// The part of a row of a chat that is the sticker or the photo (left, top, width, height):
/// the largest of what stands on the one colour behind it, beside which there are the face,
/// the name and the time. Nothing where there is no such colour (on a patterned wallpaper the
/// name, the face and the time could not be told from it) or nothing large enough is drawn.
fn drawn(pixels: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    /// Less than this is no sticker.
    const LEAST: u32 = 24;
    let (wide, high) = (width as usize, height as usize);
    let dots = pixels.as_chunks::<3>().0;
    if width < LEAST || height < LEAST || dots.len() != wide * high {
        return None;
    }
    let (ground, times) = most_common(dots)?;
    if times * 4 < dots.len() {
        return None;
    }
    let on_it = |x: usize, y: usize| {
        let dot = dots[y * wide + x];
        (0..3).any(|colour| dot[colour].abs_diff(ground[colour]) > 12)
    };
    // The stretch with the most on it, where stretches are parted by `room` of nothing; with
    // `last_one` the last of those that have much on them.
    let largest = |full: Vec<usize>, room: usize, last_one: bool| {
        let (mut best, mut best_has) = (None, 0);
        let (mut began, mut last, mut has) = (None, 0, 0);
        for (at, times) in full.iter().copied().chain([0]).enumerate() {
            let ends = at == full.len() || (began.is_some() && at > last + room && times > 0);
            let enough = if last_one { best_has / 4 } else { best_has };
            if ends && has > enough {
                best = began.map(|began| (began, last + 1));
                best_has = best_has.max(has);
            }
            if ends {
                (began, has) = (None, 0);
            }
            if times > 0 {
                began.get_or_insert(at);
                last = at;
                has += times;
            }
        }
        best
    };
    let room = (wide / 100).max(3);
    let down = |x: usize, rows: (usize, usize)| (rows.0..rows.1).filter(|y| on_it(x, *y)).count();
    let across = |y: usize, part: (usize, usize)| (part.0..part.1).filter(|x| on_it(*x, y)).count();
    let part = largest((0..wide).map(|x| down(x, (0, high))).collect(), room, false)?;
    // What an answer repeats of the message it answers stands over the sticker.
    let rows = largest((0..high).map(|y| across(y, part)).collect(), room, true)?;
    // A name over the sticker may be wider than it.
    let inner = (part.0..part.1).map(|x| down(x, rows)).collect();
    let inner = largest(inner, room, false)?;
    let part = (part.0 + inner.0, part.0 + inner.1);
    let size = ((part.1 - part.0) as u32, (rows.1 - rows.0) as u32);
    (size.0 >= LEAST && size.1 >= LEAST).then_some((part.0 as u32, rows.0 as u32, size.0, size.1))
}

/// The photo in a picture of its row, as a PNG file. `None` where its edges cannot be told, or
/// what is there is too small to be one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // (only the Mac asks for it)
pub(crate) fn photo_of(row: &Picture) -> Result<Option<Vec<u8>>> {
    let Some(part) = drawn(&row.pixels, row.width, row.height) else {
        return Ok(None);
    };
    let (pixels, width, height) = row.cut(part);
    if width < 60 || height < 60 {
        return Ok(None);
    }
    pack(&pixels, width, height).map(Some)
}

/// The colour most of these dots have, and how many have it.
fn most_common(dots: &[[u8; 3]]) -> Option<([u8; 3], usize)> {
    let mut counted: HashMap<[u8; 3], usize> = HashMap::new();
    for dot in dots {
        *counted.entry(*dot).or_default() += 1;
    }
    counted
        .into_iter()
        .max_by_key(|(dot, times)| (*times, *dot))
}

/// Whether what was cut out of a row, of which LINE tells only that it is a photo, a sticker or
/// a file, can only be a sticker: the colour behind the row shows through beside it, which it
/// does not beside a photo, and no one other colour fills it as it fills the bubble of a file.
fn is_sticker(row: &[u8], row_width: u32, part: &[u8], (width, height): (u32, u32)) -> bool {
    let Some((ground, _)) = most_common(row.as_chunks::<3>().0) else {
        return false;
    };
    let dots = part.as_chunks::<3>().0;
    let through = dots.iter().filter(|dot| **dot == ground).count();
    let drawn: Vec<[u8; 3]> = dots.iter().filter(|dot| **dot != ground).copied().collect();
    let most = most_common(&drawn).map_or(0, |(_, times)| times);
    width <= 2 * height
        && height <= 2 * width
        && width * 2 <= row_width
        && through * 20 >= dots.len()
        && most * 10 <= drawn.len() * 7
}

/// What the writing thread wrote: how many bytes of each picture, and what went wrong first.
#[derive(Default)]
struct Written {
    bytes: HashMap<u32, usize>,
    failed: usize,
    error: Option<String>,
}

/// Writes the pictures of one reading.
pub struct Keeper {
    out: PathBuf,
    /// What the files of this chat are called.
    name: String,
    part: PathBuf,
    asked: u32,
    pictures: Option<SyncSender<(u32, Shown)>>,
    writer: Option<JoinHandle<Written>>,
    written: Written,
    /// The numbers of the pictures that stay, the oldest first.
    order: Vec<u32>,
    /// The stickers and photos to be cut out of them.
    small: Vec<Small>,
    /// Whether any are.
    cuts: bool,
}

/// A sticker or a photo as the chat shows it: which line it is, and the part of which kept
/// picture, by its height from 0 to 1, its row is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Small {
    line: usize,
    kind: &'static str,
    /// Whether LINE does not say that it is one of this kind.
    guessed: bool,
    id: u32,
    from: f64,
    to: f64,
}

fn unfinished_name(id: u32) -> String {
    format!("{:06}.png", 999_999u32.saturating_sub(id))
}

/// What a picture is called in the end, counted from 0.
fn final_name(at: usize) -> String {
    format!("{:04}.png", at + 1)
}

/// The pictures of a further part of a chat go to those of the first: `transcript`, the further
/// part, then names them by what they are called there.
pub fn move_together(
    out: &Path,
    first: &str,
    part: usize,
    transcript: &mut Transcript,
) -> Result<()> {
    let Some(folder) = transcript.screens.take() else {
        return Ok(());
    };
    let from = out.join(&folder);
    let called = |name: &str| format!("part{part}-{name}");
    for entry in std::fs::read_dir(&from)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        std::fs::rename(from.join(&name), out.join(first).join(called(&name)))?;
    }
    std::fs::remove_dir(&from)?;
    for line in &mut transcript.lines {
        for name in &mut line.screens {
            *name = called(name);
        }
    }
    transcript.screens = Some(first.to_string());
    Ok(())
}

/// The folder of the pictures of a chat, beside its transcript.
fn folder_name(chat: &str) -> String {
    format!("{chat}-screens")
}

impl Keeper {
    /// `name` is what the folder of the pictures is called by, beside what else the reader
    /// hands over.
    pub fn new(out: &Path, name: &str) -> Self {
        Self {
            out: out.to_path_buf(),
            name: name.to_string(),
            part: PathBuf::new(),
            asked: 0,
            pictures: None,
            writer: None,
            written: Written::default(),
            order: Vec::new(),
            small: Vec::new(),
            cuts: true,
        }
    }

    /// Whether stickers and photos are to be cut out of the kept pictures.
    pub fn cuts(&mut self, cuts: bool) {
        self.cuts = cuts;
    }

    /// The chat is about to be read.
    pub fn open(&mut self) {
        let called = folder_name(&self.name);
        // What an earlier reading that broke off has left is not touched.
        let mut part = self.out.join(format!("{called} (unfinished)"));
        let mut nth = 2;
        while part.exists() {
            part = self.out.join(format!("{called} (unfinished {nth})"));
            nth += 1;
        }
        self.part = part.clone();
        // A few at most wait to be packed: each is several megabytes until then.
        let (pictures, to_write) = sync_channel::<(u32, Shown)>(3);
        self.pictures = Some(pictures);
        self.writer = Some(std::thread::spawn(move || {
            let mut written = Written::default();
            for (id, shown) in to_write {
                match write(&part, id, shown) {
                    Ok(bytes) => {
                        written.bytes.insert(id, bytes);
                    }
                    Err(error) => {
                        written.failed += 1;
                        written.error.get_or_insert_with(|| format!("{error:#}"));
                    }
                }
            }
            written
        }));
    }

    /// Keep one picture; the number it is known by from here on.
    pub fn keep(&mut self, shown: Shown) -> u32 {
        let id = self.asked;
        self.asked += 1;
        if let Some(pictures) = &self.pictures {
            // Where nobody writes any more the picture is missing in what was written.
            let _ = pictures.send((id, shown));
        }
        id
    }

    /// Wait until every picture is written.
    fn settle(&mut self) {
        self.pictures = None;
        if let Some(writer) = self.writer.take() {
            self.written = writer.join().unwrap_or_default();
        }
    }

    /// The chat is read: say in each of its lines which pictures show it. `rows` are the
    /// places of the lines in the chat, in the measure of `shots`. With `only_lines`,
    /// pictures that show none of the lines are left out (days before the first one wanted).
    pub fn name_in(
        &mut self,
        transcript: &mut Transcript,
        mut shots: Shots,
        rows: &[(f64, f64)],
        only_lines: bool,
    ) {
        self.settle();
        shots
            .all
            .retain(|shot| self.written.bytes.contains_key(&shot.id));
        if only_lines {
            let wanted: std::collections::HashSet<u32> =
                rows.iter().flat_map(|row| shots.showing(*row)).collect();
            shots.all.retain(|shot| wanted.contains(&shot.id));
        }
        shots.thin();
        self.order = shots.all.iter().map(|shot| shot.id).collect();
        let names: HashMap<u32, String> = self
            .order
            .iter()
            .enumerate()
            .map(|(at, id)| (*id, final_name(at)))
            .collect();
        for (line, row) in transcript.lines.iter_mut().zip(rows) {
            line.screens = shots
                .showing(*row)
                .iter()
                .filter_map(|id| names.get(id).cloned())
                .collect();
        }
        self.small = (transcript.lines.iter().zip(rows).enumerate())
            .filter(|(_, (line, _))| self.cuts && line.media.is_none() && line.time.is_some())
            .filter_map(|(at, (line, row))| {
                let guessed = line.text == MEDIA_PLACEHOLDER;
                let kind = if guessed {
                    "sticker"
                } else {
                    stands_for(&line.text)?
                };
                matches!(kind, "sticker" | "image").then_some(())?;
                let (id, from, to) = shots.whole(*row)?;
                Some(Small {
                    line: at,
                    kind,
                    guessed,
                    id,
                    from,
                    to,
                })
            })
            .collect();
        transcript.screens = Some(folder_name(&self.name));
    }

    /// Cut the stickers and photos out of the kept pictures, each as a file of its line. They
    /// are as small as the chat shows them; what LINE saves itself takes their place.
    fn cut_small(&self, folder: &Path, transcript: &mut Transcript) -> Result<()> {
        let mut open: Option<(u32, Picture)> = None;
        for small in &self.small {
            let Some(at) = self.order.iter().position(|id| *id == small.id) else {
                continue;
            };
            if open.as_ref().is_none_or(|(id, _)| *id != small.id) {
                let png = std::fs::read(folder.join(final_name(at)))?;
                open = Some((small.id, Picture::decode(&png)?));
            }
            let (Some((_, picture)), Some(line)) = (&open, transcript.lines.get_mut(small.line))
            else {
                continue;
            };
            let high = f64::from(picture.height);
            let (from, to) = ((small.from * high).ceil(), (small.to * high).floor());
            let row = (0, from as u32, picture.width, (to - from).max(0.0) as u32);
            let (pixels, width, height) = picture.cut(row);
            let Some(part) = drawn(&pixels, width, height) else {
                continue;
            };
            let row = Picture {
                width,
                height,
                pixels,
            };
            let (pixels, width, height) = row.cut(part);
            if small.guessed && !is_sticker(&row.pixels, row.width, &pixels, (width, height)) {
                continue;
            }
            let file = format!("{}-small-{:05}.png", self.name, small.line);
            std::fs::write(self.out.join(&file), pack(&pixels, width, height)?)?;
            line.media = Some(Media {
                file,
                kind: small.kind,
                name: None,
                preview: true,
            });
        }
        Ok(())
    }

    /// Put the pictures under their last names, and hand the small ones over with their lines.
    pub fn finish(&mut self, transcript: &mut Transcript) -> Result<()> {
        let folder = self.out.join(folder_name(&self.name));
        std::fs::create_dir_all(&folder)
            .with_context(|| format!("the folder {} could not be made", folder.display()))?;
        for (at, id) in self.order.iter().enumerate() {
            std::fs::rename(
                self.part.join(unfinished_name(*id)),
                folder.join(final_name(at)),
            )?;
        }
        for id in self.written.bytes.keys() {
            if !self.order.contains(id) {
                let _ = std::fs::remove_file(self.part.join(unfinished_name(*id)));
            }
        }
        // Only if nothing else is in it.
        let _ = std::fs::remove_dir(&self.part);
        // The chat is worth more than its stickers.
        if let Err(error) = self.cut_small(&folder, transcript) {
            eprintln!("the stickers could not be cut out: {error:#}");
        }
        if let Some(error) = &self.written.error {
            eprintln!("{} screens could not be kept: {error}", self.written.failed);
        }
        Ok(())
    }

    /// Nothing came of the reading: its pictures, which are readable chats, go with it.
    pub fn discard(&mut self) {
        self.settle();
        for id in self.written.bytes.keys() {
            let _ = std::fs::remove_file(self.part.join(unfinished_name(*id)));
        }
        let _ = std::fs::remove_dir(&self.part);
    }
}

fn write(folder: &Path, id: u32, shown: Shown) -> Result<usize> {
    let picture = shown.dots.picture()?;
    let (pixels, width, height) = picture.cut(shown.part);
    anyhow::ensure!(width > 0 && height > 0, "a picture without the messages");
    let png = pack(&pixels, width, height)?;
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join(unfinished_name(id)), &png)?;
    Ok(png.len())
}

/// A picture as a small PNG: of 256 colours, which writing and bubbles do not need and photos
/// do well enough with. It takes about a quarter of the room of all colours.
fn pack(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let (palette, dots) = few_colours(pixels);
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_palette(palette);
    encoder.set_compression(png::Compression::Balanced);
    // Numbers of colours next to each other say nothing about each other.
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&dots)?;
    writer.finish()?;
    Ok(png)
}

/// Which of 32768 shades a dot is of: colours that hardly differ are counted together.
fn shade(dot: &[u8]) -> usize {
    usize::from(dot[0] >> 3) << 10 | usize::from(dot[1] >> 3) << 5 | usize::from(dot[2] >> 3)
}

/// The 256 colours (at most) a picture is best told in, and each of its dots as one of them:
/// the shades it has are parted in two again and again, where the most dots lie furthest
/// apart, and each part is given its mean colour.
fn few_colours(pixels: &[u8]) -> (Vec<u8>, Vec<u8>) {
    // A picture that has no more colours than that keeps them as they are.
    let mut own: HashMap<&[u8; 3], u8> = HashMap::new();
    for dot in pixels.as_chunks::<3>().0 {
        if !own.contains_key(dot) {
            if own.len() == 256 {
                own.clear();
                break;
            }
            own.insert(dot, own.len() as u8);
        }
    }
    if !own.is_empty() {
        let mut palette = vec![0; own.len() * 3];
        for (dot, at) in &own {
            palette[usize::from(*at) * 3..][..3].copy_from_slice(dot.as_slice());
        }
        return (
            palette,
            pixels
                .as_chunks::<3>()
                .0
                .iter()
                .map(|dot| own[dot])
                .collect(),
        );
    }
    /// How many dots, and their red, green and blue summed up.
    type Sum = [u64; 4];
    let mut shades: Vec<Sum> = vec![[0; 4]; 1 << 15];
    for dot in pixels.as_chunks::<3>().0 {
        let sum = &mut shades[shade(dot)];
        sum[0] += 1;
        for colour in 0..3 {
            sum[colour + 1] += u64::from(dot[colour]);
        }
    }
    let mean = |n: usize, colour: usize| shades[n][colour + 1] as f64 / shades[n][0] as f64;
    // How far a part spreads in the colour it spreads most in, by the dots it has.
    let spread = |part: &[usize]| -> (f64, usize) {
        (0..3)
            .map(|colour| {
                let (mut dots, mut sum, mut squares) = (0.0, 0.0, 0.0);
                for n in part {
                    let (count, value) = (shades[*n][0] as f64, mean(*n, colour));
                    dots += count;
                    sum += count * value;
                    squares += count * value * value;
                }
                (squares - sum * sum / dots, colour)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((0.0, 0))
    };
    let all: Vec<usize> = (0..shades.len()).filter(|n| shades[*n][0] > 0).collect();
    if all.is_empty() {
        return (vec![0; 3], Vec::new());
    }
    let mut parts = vec![(spread(&all), all)];
    while parts.len() < 256 {
        let Some(widest) = (0..parts.len())
            .filter(|at| parts[*at].1.len() > 1)
            .max_by(|a, b| parts[*a].0.0.total_cmp(&parts[*b].0.0))
        else {
            break;
        };
        let ((_, colour), mut part) = parts.swap_remove(widest);
        part.sort_by(|a, b| mean(*a, colour).total_cmp(&mean(*b, colour)));
        // Parted at its mean, with at least one shade on either side.
        let dots: f64 = part.iter().map(|n| shades[*n][0] as f64).sum();
        let sum: f64 = part
            .iter()
            .map(|n| shades[*n][0] as f64 * mean(*n, colour))
            .sum();
        let middle = part
            .partition_point(|n| mean(*n, colour) < sum / dots)
            .clamp(1, part.len() - 1);
        let upper = part.split_off(middle);
        parts.push((spread(&part), part));
        parts.push((spread(&upper), upper));
    }
    let mut palette = Vec::with_capacity(parts.len() * 3);
    let mut which = vec![0u8; shades.len()];
    for (at, (_, part)) in parts.iter().enumerate() {
        let dots: u64 = part.iter().map(|n| shades[*n][0]).sum();
        for colour in 0..3 {
            let sum: u64 = part.iter().map(|n| shades[*n][colour + 1]).sum();
            palette.push(((sum + dots / 2) / dots) as u8);
        }
        for n in part {
            which[*n] = at as u8;
        }
    }
    let dots = pixels
        .as_chunks::<3>()
        .0
        .iter()
        .map(|dot| which[shade(dot)])
        .collect();
    (palette, dots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{FORMAT, Line};
    use crate::ui::{Node, Role, Screen};

    fn shots(list: &[(f64, f64)]) -> Shots {
        // A chat of rows 10 high; every picture shows the rows that lie in it whole.
        let mut all = Shots::default();
        for (id, (from, to)) in list.iter().enumerate() {
            let rows = (0..100)
                .map(|n| (n as f64 * 10.0, n as f64 * 10.0 + 10.0))
                .filter(|row| row.0 >= *from && row.1 <= *to)
                .collect();
            all.add(id as u32, *from, *to, 0, rows);
        }
        all
    }

    /// A row of a chat: a ground, a face, a name over the sticker, the sticker, a time.
    fn row_with_sticker(ground: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let within = |x: u32, y: u32, part: (u32, u32, u32, u32)| {
            (part.0..part.0 + part.2).contains(&x) && (part.1..part.1 + part.3).contains(&y)
        };
        (0..200u32 * 600)
            .flat_map(|at| {
                let (x, y) = (at % 600, at / 600);
                if within(x, y, (10, 10, 40, 40)) {
                    [200, 40, 40]
                } else if within(x, y, (70, 10, 180, 12)) && x % 3 > 0 {
                    [20, 20, 20]
                } else if within(x, y, (70, 40, 130, 150)) {
                    [(x % 250) as u8, 180, (y % 250) as u8]
                } else if within(x, y, (215, 176, 40, 10)) && x % 3 > 0 {
                    [90, 90, 90]
                } else {
                    ground(x, y)
                }
            })
            .collect()
    }

    #[test]
    fn a_sticker_is_cut_out_of_its_row() {
        let plain = row_with_sticker(|_, _| [140, 171, 216]);
        assert_eq!(drawn(&plain, 600, 200), Some((70, 40, 130, 150)));
        // Nothing tells it, or the name over it, from a patterned wallpaper.
        let pattern = row_with_sticker(|x, y| [(x * 7 % 251) as u8, (y * 5 % 241) as u8, 90]);
        assert_eq!(drawn(&pattern, 600, 200), None);
        // In an answer the message it answers stands over the sticker, in a bubble that has
        // more on it than the sticker.
        let answer: Vec<u8> = (0..300u32 * 600)
            .flat_map(|at| {
                let (x, y) = (at % 600, at / 600);
                let quoted = (70..470).contains(&x) && (10..110).contains(&y);
                let sticker = (70..200).contains(&x) && (130..280).contains(&y);
                match (quoted, sticker) {
                    (true, _) => [255; 3],
                    (_, true) => [(x % 250) as u8, 180, (y % 250) as u8],
                    _ => [140, 171, 216],
                }
            })
            .collect();
        assert_eq!(drawn(&answer, 600, 300), Some((70, 130, 130, 150)));
        // A row with nothing on it, and one of a time alone.
        assert_eq!(drawn(&[255; 600 * 200 * 3], 600, 200), None);
        assert_eq!(drawn(&[255; 10 * 10 * 3], 10, 10), None);
    }

    #[test]
    fn a_row_of_no_told_kind_gives_a_sticker_only_where_it_can_be_nothing_else() {
        let ground = [140, 171, 216];
        let row = vec![ground; 600 * 200].concat();
        let part = |dot: &dyn Fn(u32, u32) -> [u8; 3]| -> Vec<u8> {
            (0..130 * 150)
                .flat_map(|at| dot(at % 130, at / 130))
                .collect()
        };
        let colours = |x: u32, y: u32| [x as u8, 180, y as u8];
        let round = |x: u32, y: u32| (x.abs_diff(65).pow(2) + y.abs_diff(75).pow(2)) < 65 * 65;
        let sticker = part(&|x, y| if round(x, y) { colours(x, y) } else { ground });
        let photo = part(&|x, y| colours(x, y));
        let bubble = part(&|x, y| if round(x, y) { [255; 3] } else { ground });
        let is = |part: &[u8]| is_sticker(&row, 600, part, (130, 150));
        assert!(is(&sticker));
        assert!(!is(&photo) && !is(&bubble));
        assert!(!is_sticker(&row, 200, &sticker, (130, 150)));
    }

    #[test]
    fn stickers_are_handed_over_with_their_lines() {
        let folder = tempfile::tempdir().unwrap();
        let mut keeper = Keeper::new(folder.path(), "chat-0001");
        keeper.open();
        let area = Frame {
            x: 0.0,
            y: 100.0,
            width: 300.0,
            height: 100.0,
        };
        let picture = Picture {
            width: 600,
            height: 200,
            pixels: row_with_sticker(|_, _| [140, 171, 216]),
        };
        let id = keeper.keep(Shown::of(Dots::Plain(picture), area, 0.0, 100.0, 2.0));
        let mut shots = Shots::default();
        shots.add(id, 0.0, 100.0, 0, vec![(0.0, 100.0)]);
        let mut read = Transcript {
            lines: vec![line("[貼圖]"), line("好")],
            ..Transcript::default()
        };
        keeper.name_in(&mut read, shots, &[(0.0, 100.0), (100.0, 120.0)], false);
        keeper.finish(&mut read).unwrap();
        let media = read.lines[0].media.as_ref().expect("the sticker");
        assert_eq!((media.kind, media.preview), ("sticker", true));
        let png = std::fs::read(folder.path().join(&media.file)).unwrap();
        let cut = Picture::decode(&png).unwrap();
        assert_eq!((cut.width, cut.height), (130, 150));
        assert!(read.lines[1].media.is_none());
    }

    #[test]
    fn a_look_that_shows_nothing_new_is_not_kept() {
        let kept = shots(&[(50.0, 100.0)]);
        assert!(!kept.wants(50.0, 100.0, &[(50.0, 60.0), (90.0, 100.0)]));
        assert!(kept.wants(40.0, 90.0, &[(40.0, 50.0), (50.0, 60.0)]));
        // In the middle of a message higher than the list no row is whole.
        assert!(kept.wants(20.0, 70.0, &[]));
        assert!(!kept.wants(48.0, 98.0, &[]));
    }

    #[test]
    fn pictures_the_others_make_needless_are_taken_out() {
        // Taken from the newest end back, by half a list each time.
        let mut all = shots(&[(60.0, 100.0), (40.0, 80.0), (20.0, 60.0), (0.0, 40.0)]);
        all.thin();
        let left: Vec<u32> = all.all.iter().map(|shot| shot.id).collect();
        // 0..40, and what is left when 20..60 is known by its neighbours, oldest first.
        assert_eq!(left, vec![3, 1, 0]);
        for n in 0..10 {
            assert!(
                !all.showing((n as f64 * 10.0, n as f64 * 10.0 + 10.0))
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_message_higher_than_the_list_is_seen_in_every_picture_of_it() {
        let mut all = Shots::default();
        all.add(0, 60.0, 100.0, 0, vec![]);
        all.add(1, 30.0, 70.0, 0, vec![]);
        all.add(2, 0.0, 40.0, 0, vec![(0.0, 9.0)]);
        assert_eq!(all.showing((10.0, 95.0)), vec![0, 1, 2]);
        assert_eq!(all.showing((0.0, 9.0)), vec![2]);
    }

    #[test]
    fn a_stretch_that_is_laid_to_another_takes_its_pictures_along() {
        let mut all = Shots::default();
        all.add(0, 0.0, 40.0, 0, vec![(0.0, 10.0)]);
        all.add(1, -10_040.0, -10_000.0, 1, vec![(-10_040.0, -10_030.0)]);
        all.laid(Some(1), 0, 10_000.0);
        assert_eq!(all.showing((-40.0, -30.0)), vec![1]);
        assert_eq!(all.showing((0.0, 10.0)), vec![0]);
    }

    /// A made-up picture: 8 wide, 6 high, each row of its own grey.
    fn made_up(shade: u8) -> Picture {
        Picture {
            width: 8,
            height: 6,
            pixels: (0..6u8).flat_map(|y| [shade + y; 24]).collect(),
        }
    }

    fn line(text: &str) -> Line {
        Line {
            date: chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            time: Some("09:00".to_string()),
            sender: Some(String::new()),
            text: text.to_string(),
            ..Line::default()
        }
    }

    fn transcript(lines: Vec<Line>) -> Transcript {
        Transcript {
            format: FORMAT,
            source: "line-android".to_string(),
            title: "a/b <&>".to_string(),
            reached_start: true,
            lines,
            ..Transcript::default()
        }
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("glb-keep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn keep(keeper: &mut Keeper, shade: u8) -> u32 {
        keeper.keep(Shown {
            dots: Dots::Plain(made_up(shade)),
            part: (0, 1, 8, 4),
            from: 0.0,
            to: 4.0,
        })
    }

    #[test]
    fn pictures_are_cut_to_the_messages_numbered_from_the_oldest_and_named_in_the_lines() {
        let out = folder("whole");
        let mut keeper = Keeper::new(&out, "chat-0001-tree");
        keeper.open();
        let mut shots = Shots::default();
        // The newest first, as a chat is read.
        let new = keep(&mut keeper, 100);
        shots.add(new, 10.0, 20.0, 0, vec![(10.0, 20.0)]);
        let old = keep(&mut keeper, 50);
        shots.add(old, 0.0, 10.0, 0, vec![(0.0, 10.0)]);
        let mut read = transcript(vec![line("old <b>"), line("new")]);
        keeper.name_in(&mut read, shots, &[(0.0, 10.0), (10.0, 20.0)], false);
        keeper.finish(&mut read).unwrap();
        let kept = out.join("chat-0001-tree-screens");
        assert_eq!(read.screens.as_deref(), Some("chat-0001-tree-screens"));
        assert_eq!(names(&kept), ["0001.png", "0002.png"]);
        assert_eq!(read.lines[0].screens, ["0001.png"]);
        assert_eq!(read.lines[1].screens, ["0002.png"]);
        let first = Picture::decode(&std::fs::read(kept.join("0001.png")).unwrap()).unwrap();
        assert_eq!((first.width, first.height), (8, 4));
        assert_eq!((first.pixels[0], first.pixels[3 * 8 * 3]), (51, 54));
        // Nothing unfinished is left behind.
        assert_eq!(names(&out), ["chat-0001-tree-screens"]);
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn pictures_of_days_that_were_not_wanted_are_not_kept() {
        let out = folder("since");
        let mut keeper = Keeper::new(&out, "chat");
        keeper.open();
        let mut shots = Shots::default();
        for (n, from) in [20.0, 10.0, 0.0].into_iter().enumerate() {
            let id = keep(&mut keeper, 40 * n as u8);
            shots.add(id, from, from + 10.0, 0, vec![(from, from + 10.0)]);
        }
        let mut read = transcript(vec![line("new")]);
        keeper.name_in(&mut read, shots, &[(20.0, 30.0)], true);
        keeper.finish(&mut read).unwrap();
        assert_eq!(names(&out.join("chat-screens")), ["0001.png"]);
        assert_eq!(read.lines[0].screens, ["0001.png"]);
        assert!(!keeper.part.exists());
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn a_picture_is_told_in_few_colours_that_are_near_its_own() {
        // Every shade of two colours, over a plain field with writing.
        let mut pixels = Vec::new();
        for y in 0..64u8 {
            for x in 0..64u8 {
                pixels.extend([x * 4, y * 4, 128]);
            }
        }
        for n in 0..4096 {
            let ink = n % 7 == 0;
            pixels.extend(if ink { [17; 3] } else { [250, 240, 230] });
        }
        let (palette, dots) = few_colours(&pixels);
        assert!(palette.len() <= 256 * 3 && dots.len() * 3 == pixels.len());
        let packed = Picture::decode(&pack(&pixels, 64, 128).unwrap()).unwrap();
        let far = |from: usize, to: usize| {
            (from..to)
                .map(|n| pixels[n].abs_diff(packed.pixels[n]))
                .max()
                .unwrap()
        };
        assert!(far(0, 64 * 64 * 3) <= 24, "{}", far(0, 64 * 64 * 3));
        assert_eq!(far(64 * 64 * 3, pixels.len()), 0);
    }

    #[test]
    fn a_reading_that_breaks_off_leaves_no_pictures_behind() {
        let out = folder("broken");
        let mut keeper = Keeper::new(&out, "chat");
        keeper.open();
        for shade in [90, 60, 30] {
            keep(&mut keeper, shade);
        }
        keeper.discard();
        assert!(names(&out).is_empty());
        std::fs::remove_dir_all(&out).unwrap();
    }

    /// A made-up app: a chat of rows of many heights, one higher than the list, each drawn in
    /// a grey of its own.
    struct App {
        /// How high each row is, the oldest first; the first is the divider of the day.
        rows: Vec<f64>,
        /// How far the list stands above its newest end.
        back: f64,
        tells_all: bool,
        /// How many of the older messages LINE has not fetched yet: it fetches some when the
        /// list stands at its beginning. The divider of the day always stands over the rest.
        unfetched: usize,
        pictures: usize,
    }

    const LIST: Frame = Frame {
        x: 100.0,
        y: 50.0,
        width: 100.0,
        height: 200.0,
    };

    impl App {
        fn new(tells_all: bool) -> Self {
            let mut rows = vec![20.0];
            rows.extend((0..14).map(|n| 30.0 + f64::from(n * 7 % 5) * 12.0));
            rows[6] = if tells_all { 150.0 } else { 90.0 };
            Self {
                rows,
                back: 0.0,
                tells_all,
                unfetched: 0,
                pictures: 0,
            }
        }

        fn high(&self) -> f64 {
            self.rows[0] + self.rows[1 + self.unfetched..].iter().sum::<f64>()
        }

        /// Which of all the rows the one with this number in the list is.
        fn which(&self, n: usize) -> usize {
            if n == 0 { 0 } else { n + self.unfetched }
        }

        fn frames(&self) -> Vec<Frame> {
            let mut y = LIST.bottom() + self.back - self.high();
            let mut frames = Vec::new();
            for height in self
                .rows
                .iter()
                .take(1)
                .chain(&self.rows[1 + self.unfetched..])
            {
                let frame = Frame {
                    y,
                    height: *height,
                    ..LIST
                };
                frames.push(frame);
                y += height;
            }
            frames
        }
    }

    fn node(role: Role, label: &str, frame: Frame, children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: String::new(),
            label: label.to_string(),
            value: String::new(),
            frame,
            handle: 0,
            children,
        }
    }

    impl Screen for App {
        fn tells_all_rows(&self) -> bool {
            self.tells_all
        }

        fn read(&mut self) -> Result<Node> {
            let whole = Frame {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 300.0,
            };
            let chats = Frame { x: 0.0, ..LIST };
            let title = Frame {
                y: 10.0,
                height: 20.0,
                ..LIST
            };
            let parts = vec![
                node(Role::List, "", chats, vec![]),
                node(Role::Button, "chat", title, vec![]),
                node(Role::List, "", LIST, vec![]),
            ];
            Ok(node(Role::Window, "", whole, parts))
        }

        fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
            let told = |frame: &Frame| {
                self.tells_all || (frame.y < list.bottom() && frame.bottom() > list.y)
            };
            Ok(self
                .frames()
                .iter()
                .enumerate()
                .filter(|(_, frame)| told(frame))
                .map(|(n, frame)| {
                    let said = match self.which(n) {
                        0 => "2026年3月1日".to_string(),
                        n => format!("Alice, message {n}, 下午 1:{n:02}"),
                    };
                    node(
                        Role::Row,
                        "",
                        *frame,
                        vec![node(Role::Text, &said, *frame, vec![])],
                    )
                })
                .collect())
        }

        fn press(&mut self, _handle: usize) -> Result<()> {
            Ok(())
        }

        fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
            let most = self.high() - list.height;
            if distance > 0.0 && self.back >= most && self.unfetched > 0 {
                self.unfetched = self.unfetched.saturating_sub(4);
            }
            let most = self.high() - list.height;
            self.back = (self.back + distance).clamp(0.0, most);
            Ok(true)
        }

        fn waits_for_rest(&self) -> bool {
            true
        }

        fn shown(&mut self, list: Frame) -> Result<Option<Shown>> {
            self.pictures += 1;
            let mut pixels = vec![255; 200 * 300 * 3];
            for (n, frame) in self.frames().iter().enumerate() {
                for y in frame.y.max(0.0) as usize..frame.bottom().clamp(0.0, 300.0) as usize {
                    pixels[y * 600..(y + 1) * 600].fill(self.which(n) as u8);
                }
            }
            let picture = Picture {
                width: 200,
                height: 300,
                pixels,
            };
            Ok(Some(Shown::of(Dots::Plain(picture), list, 0.0, 0.0, 1.0)))
        }

        fn describe(&self) -> String {
            "a made-up app".to_string()
        }
    }

    /// Read the made-up chat with its screens kept: every message is whole in the pictures
    /// named with it, and the pictures follow each other as the chat does.
    fn every_message_is_in_its_picture(tells_all: bool, unfetched: usize) {
        let out = folder(match (tells_all, unfetched) {
            (false, _) => "strip",
            (true, 0) => "all",
            (true, _) => "fetched",
        });
        let read = |keeper: Option<Keeper>| {
            let mut app = App::new(tells_all);
            app.unfetched = unfetched;
            let options = crate::line::Options::default();
            let mut reader =
                crate::line::Reader::new(&mut app, "line-test", options, Default::default());
            if let Some(keeper) = keeper {
                reader = reader.keep_screens(keeper);
            }
            let read = reader.read_open_chat().unwrap();
            let keeper = reader.keeper();
            drop(reader);
            (read, keeper, app)
        };
        let (transcript, keeper, app) = read(Some(Keeper::new(&out, "chat")));
        let mut transcript = transcript;
        keeper.unwrap().finish(&mut transcript).unwrap();
        let kept = out.join("chat-screens");
        let pictures = names(&kept).len();
        assert_eq!(transcript.lines.len(), 14);
        assert!(transcript.reached_start && transcript.gaps == 0);
        assert!(pictures <= app.pictures && pictures >= 4);
        let mut oldest_shown = 0;
        for at in 0..pictures {
            let png = std::fs::read(kept.join(final_name(at))).unwrap();
            // By its lowest row: the day stands at the top of more than one.
            let last = *Picture::decode(&png).unwrap().pixels.last().unwrap();
            assert!(last >= oldest_shown, "picture {at} is out of order");
            oldest_shown = last;
        }
        for (n, line) in transcript.lines.iter().enumerate() {
            assert_eq!(line.text, format!("message {}", n + 1));
            assert!(!line.screens.is_empty(), "{} has no picture", line.text);
            let mut shown = 0.0;
            for name in &line.screens {
                let png = std::fs::read(kept.join(name)).unwrap();
                let picture = Picture::decode(&png).unwrap();
                assert_eq!((picture.width, picture.height), (100, 200));
                let high = picture
                    .pixels
                    .as_chunks::<300>()
                    .0
                    .iter()
                    .filter(|row| row[0] == n as u8 + 1)
                    .count();
                assert!(high > 0, "{} is not in {name}", line.text);
                shown += high as f64;
            }
            // (One nearly as high as the list may be in two pictures, a part in each.)
            assert!(shown >= app.rows[n + 1], "{} is not whole", line.text);
        }
        // Without the option the same is read, no picture is taken, and nothing of it is in
        // the file.
        let (plain, _, app) = read(None);
        assert_eq!(app.pictures, 0);
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("screens"));
        let mut without = transcript;
        without.screens = None;
        for line in &mut without.lines {
            line.screens.clear();
        }
        assert_eq!(serde_json::to_string(&without).unwrap(), json);
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn a_chat_read_screen_by_screen_names_the_picture_of_every_message() {
        every_message_is_in_its_picture(false, 0);
    }

    #[test]
    fn a_chat_that_tells_all_its_rows_is_gone_through_and_names_the_picture_of_every_message() {
        every_message_is_in_its_picture(true, 0);
    }

    #[test]
    fn pictures_stay_with_their_messages_where_line_fetches_older_ones_on_the_way() {
        every_message_is_in_its_picture(true, 8);
    }
}
