//! The stickers, photos and videos of a chat as the screen shows them, where the app tells which
//! element of a row is the picture (LINE on a phone): each is cut out of a picture of the screen
//! while the chat is read, and a photo is opened in LINE's own viewer, where it is larger, and
//! pictured there. What LINE saves itself takes the place of either.

use super::chats::stands_for;
use super::thumbs::{self, Looks, Pictured, Shelf, Wanted};
use super::{Entry, Line, Media, Seen};
use crate::keep::Shown;
use crate::ui::{Frame, InView, Opened, Screen};
use crate::vlm::{Picture, encode};
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Several photos sent at once, which the screen shows as one message.
pub(crate) const SEVERAL_PHOTOS: &str = "[照片（多張）]";

/// After so many photos in a row that the viewer did not show, no more are opened.
const NOT_HAD: usize = 3;

/// A picture that was had, and the row of the chat it is of.
#[derive(Debug)]
struct Had {
    /// Which row of the strip, as the strip numbers them.
    row: usize,
    /// Where in the chat that row is, once the chat is read.
    room: Option<(f64, f64)>,
    kind: &'static str,
    file: PathBuf,
    /// Whether nothing lay over it and it had something to show.
    clear: bool,
    /// Whether its turn to be opened in the viewer is over.
    asked: bool,
    /// Whether it is as the viewer showed it.
    large: bool,
    /// Whether it is the photo or video itself.
    whole: bool,
    /// What one photo or video looks like in the chat, and how many times as wide as high it is
    /// there, by which the file LINE keeps of it is known.
    looks: Option<(Looks, f64)>,
}

/// Gathers the pictures of one reading.
pub(super) struct Pictures {
    folder: PathBuf,
    name: String,
    had: Vec<Had>,
    files: usize,
    /// How many photos may still be opened in the viewer.
    left: usize,
    /// Whether one was, and the files LINE has, which are looked at from the second photo on:
    /// that takes about as long as to open one.
    opened: bool,
    shelf: Shelf,
    failed: usize,
    /// How far the list may be moved at most so that what is in view only in part now will be
    /// there as a whole.
    most: Option<f64>,
    /// How long all this took, which is not counted as reading.
    pub(super) took: Duration,
}

/// What a message of this text is a picture of.
fn pictured(text: &str) -> Option<&'static str> {
    if text == SEVERAL_PHOTOS {
        return Some("image");
    }
    stands_for(text).filter(|kind| matches!(*kind, "image" | "sticker" | "video"))
}

/// How much of a picture something lies over, from 0 to 1.
fn hidden(one: &InView) -> f64 {
    let frame = one.frame;
    let under = one.over.iter().map(|over| {
        let wide = (over.x + over.width).min(frame.x + frame.width) - over.x.max(frame.x);
        let high = over.bottom().min(frame.bottom()) - over.y.max(frame.y);
        wide.max(0.0) * high.max(0.0)
    });
    (under.sum::<f64>() / (frame.width * frame.height).max(1.0)).min(1.0)
}

/// Whether there is next to nothing on a picture: LINE has not drawn it yet.
fn is_blank(pixels: &[u8]) -> bool {
    let dots = pixels.as_chunks::<3>().0;
    let Some(first) = dots.get(dots.len() / 2) else {
        return true;
    };
    let other = dots
        .iter()
        .filter(|dot| (0..3).any(|colour| dot[colour].abs_diff(first[colour]) > 12))
        .count();
    other * 200 < dots.len()
}

/// The part of a picture of the list that `frame` of the screen is.
fn cut(shown: &Picture, part: (u32, u32, u32, u32), list: Frame, frame: Frame) -> Option<Picture> {
    let scale = f64::from(part.2) / list.width;
    let dot = |length: f64| (length * scale).round().max(0.0) as u32;
    let place = (
        part.0 + dot(frame.x - list.x),
        part.1 + dot(frame.y - list.y),
        dot(frame.width),
        dot(frame.height),
    );
    let (pixels, width, height) = shown.cut(place);
    (width >= 24 && height >= 24).then_some(Picture {
        width,
        height,
        pixels,
    })
}

impl Pictures {
    /// `opened` is how many photos may be opened in LINE's viewer.
    pub(super) fn new(folder: &Path, name: &str, opened: usize) -> Self {
        Self {
            folder: folder.to_path_buf(),
            name: name.to_string(),
            had: Vec::new(),
            files: 0,
            left: opened,
            opened: false,
            shelf: Shelf::default(),
            failed: 0,
            most: None,
            took: Duration::ZERO,
        }
    }

    fn write(&mut self, picture: &Picture) -> Result<PathBuf> {
        self.files += 1;
        let file = self
            .folder
            .join(format!("{}-picture-{:05}.png", self.name, self.files));
        let png = encode(&picture.pixels, picture.width, picture.height)?;
        std::fs::write(&file, png)
            .with_context(|| format!("{} could not be written", file.display()))?;
        Ok(file)
    }

    /// The photo or video itself takes the place of the picture that was had of it.
    fn take_itself(&mut self, at: usize, (bytes, ending): (Vec<u8>, &str)) -> bool {
        self.files += 1;
        let file = format!("{}-picture-{:05}.{ending}", self.name, self.files);
        let file = self.folder.join(file);
        let written = std::fs::write(&file, bytes).is_ok();
        if written {
            let had = &mut self.had[at];
            let _ = std::fs::remove_file(&had.file);
            (had.file, had.whole) = (file, true);
            (had.clear, had.asked) = (true, true);
        }
        written
    }

    /// Take what the latest look at the list shows and was not had yet. `rows` are the rows of
    /// that look, `ids` what the strip calls them. Photos are only opened with `may_open`.
    pub(super) fn look(
        &mut self,
        screen: &mut dyn Screen,
        list: Frame,
        rows: &[Seen],
        ids: &[usize],
        may_open: impl Fn() -> bool,
    ) {
        let in_view = screen.pictures_in_view();
        // Older rows come in from above: what the upper edge cuts, or lies under what floats
        // there, is whole in the next look if it does not go out below on the way.
        self.most = in_view
            .iter()
            .filter(|one| {
                let cut = one.frame.y <= list.y + 1.0;
                let middle = one.frame.y + one.frame.height / 2.0;
                cut || one.over.iter().any(|over| over.y < middle) && hidden(one) > 0.1
            })
            // (With some room for the rest of its row under it.)
            .map(|one| list.bottom() - one.frame.bottom() - list.height * 0.03)
            .filter(|room| *room > list.height * 0.15)
            .reduce(f64::min);
        if in_view.is_empty() {
            return;
        }
        let began = Instant::now();
        if let Err(error) = self.take(screen, list, rows, ids, &in_view, may_open)
            && std::env::var_os("GLB_READER_TRACE").is_some()
        {
            eprintln!("pictures: {error:#}");
        }
        self.took += began.elapsed();
    }

    fn take(
        &mut self,
        screen: &mut dyn Screen,
        list: Frame,
        rows: &[Seen],
        ids: &[usize],
        in_view: &[InView],
        may_open: impl Fn() -> bool,
    ) -> Result<()> {
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let mut shown: Option<(Picture, (u32, u32, u32, u32))> = None;
        for one in in_view {
            let frame = one.frame;
            let whole = frame.y >= list.y && frame.bottom() <= list.bottom();
            let Some(row) = rows
                .iter()
                .zip(ids)
                .find(|(row, _)| {
                    row.whole()
                        && frame.y >= row.top - 1.0
                        && frame.bottom() <= row.top + row.height + 1.0
                        && matches!(&row.entry, Entry::Item(super::Item::Message { text, .. })
                            if pictured(text) == Some(one.kind))
                })
                .map(|(_, id)| *id)
                .filter(|_| whole)
            else {
                continue;
            };
            // Something small over it is better than nothing, until it is seen clear.
            if hidden(one) > 0.25 {
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!("pictures: {:.0}% of one is covered", hidden(one) * 100.0);
                }
                continue;
            }
            let at = self.had.iter().position(|had| had.row == row);
            if at.is_none_or(|at| !self.had[at].clear) {
                if shown.is_none() {
                    let Some(Shown { dots, part, .. }) = screen.shown(list)? else {
                        return Ok(());
                    };
                    shown = Some((dots.picture()?, part));
                }
                let (picture, part) = shown.as_ref().expect("just taken");
                let Some(small) = cut(picture, *part, list, frame) else {
                    continue;
                };
                let blank = is_blank(&small.pixels);
                let clear = one.over.is_empty() && !blank;
                if !blank && (at.is_none() || clear) {
                    let file = self.write(&small)?;
                    let video = one.kind == "video";
                    let looks = (clear && (one.opens || video))
                        .then(|| Looks::of_picture(&small, video))
                        .flatten()
                        .map(|looks| (looks, f64::from(small.width) / f64::from(small.height)));
                    match at {
                        Some(at) => {
                            let _ = std::fs::remove_file(&self.had[at].file);
                            self.had[at].file = file;
                            self.had[at].clear = clear;
                            self.had[at].looks = looks;
                        }
                        None => self.had.push(Had {
                            row,
                            room: None,
                            kind: one.kind,
                            file,
                            clear,
                            asked: !one.opens,
                            large: false,
                            whole: false,
                            looks,
                        }),
                    }
                }
            }
            let Some(at) = self.had.iter().position(|had| had.row == row) else {
                continue;
            };
            if self.had[at].asked {
                continue;
            }
            let why_not = match () {
                () if !one.over.is_empty() => Some("something lies over it"),
                () if self.left == 0 => Some("as many as wanted were opened"),
                () if self.failed >= NOT_HAD => Some("the last ones did not come up"),
                () if !may_open() => Some("the list stands at its newest end"),
                () => None,
            };
            if let Some(why) = why_not {
                if trace {
                    eprintln!("pictures: a photo is not opened: {why}");
                }
                continue;
            }
            self.had[at].asked = true;
            if std::mem::replace(&mut self.opened, true)
                && let Some((looks, ratio)) = self.had[at].looks.clone()
            {
                let wanted = |(looks, ratio)| Wanted {
                    looks,
                    ratio,
                    video: false,
                };
                let seen = self.had.iter().filter_map(|had| had.looks.clone());
                let seen: Vec<Wanted> = seen.map(wanted).collect();
                let itself = self.shelf.itself(screen, &wanted((looks, ratio)), &seen);
                if trace {
                    let found = itself.is_some();
                    eprintln!(
                        "pictures: of {} seen, a file for this one: {found}",
                        seen.len()
                    );
                }
                if let Some(itself) = itself {
                    self.take_itself(at, itself);
                    continue;
                }
            }
            let opened = screen.photo_opened(frame).inspect_err(|_| self.left = 0)?;
            match opened {
                Opened::Photo(large) => {
                    self.failed = 0;
                    self.left -= 1;
                    if u64::from(large.width) * u64::from(large.height)
                        > (frame.width * frame.height) as u64
                        && !is_blank(&large.pixels)
                    {
                        let file = self.write(&large)?;
                        let _ = std::fs::remove_file(&self.had[at].file);
                        self.had[at].file = file;
                        self.had[at].clear = true;
                        self.had[at].large = true;
                    }
                }
                Opened::Covered => {}
                // (Another look may find it standing still.)
                Opened::Moved => {
                    self.had[at].asked = false;
                    if trace {
                        eprintln!("pictures: a photo is not opened: the list moved");
                    }
                }
                Opened::NotHad => {
                    self.failed += 1;
                    self.left -= 1;
                }
            }
        }
        Ok(())
    }

    /// How far the list is to be moved where it would be moved by `asked`.
    pub(super) fn step(&self, asked: f64) -> f64 {
        self.most.map_or(asked, |most| asked.min(most.floor()))
    }

    /// The chat is read: where LINE has the photo or video itself as a file, that is taken, and
    /// otherwise the small file it keeps of a picture where that shows more than the chat does
    /// (a video without the sign to play it, a photo the chat shows only a part of).
    pub(super) fn take_files(&mut self, screen: &mut dyn Screen) {
        let (at, wanted): (Vec<usize>, Vec<Wanted>) = self
            .had
            .iter()
            .enumerate()
            .filter(|(_, had)| !had.whole)
            .filter_map(|(at, had)| {
                let (looks, ratio) = had.looks.clone()?;
                let video = had.kind == "video";
                Some((
                    at,
                    Wanted {
                        looks,
                        ratio,
                        video,
                    },
                ))
            })
            .unzip();
        let found = thumbs::find(screen, &wanted);
        let (mut known, mut taken, mut itself) = (0, 0, 0);
        for ((at, wanted), found) in at.iter().zip(&wanted).zip(found) {
            let Some(found) = found else { continue };
            known += 1;
            if found
                .itself
                .is_some_and(|itself| self.take_itself(*at, itself))
            {
                itself += 1;
                continue;
            }
            let whole = (found.ratio / wanted.ratio - 1.0).abs() > 0.05;
            if self.had[*at].large || !(wanted.video || whole) {
                continue;
            }
            self.files += 1;
            let file = format!("{}-picture-{:05}.jpg", self.name, self.files);
            let file = self.folder.join(file);
            if std::fs::write(&file, &found.bytes).is_ok() {
                let _ = std::fs::remove_file(&self.had[*at].file);
                self.had[*at].file = file;
                taken += 1;
            }
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "pictures: of {} looked for, {known} have a file, {itself} the \
                 photo itself, {taken} a small one taken",
                wanted.len()
            );
        }
    }

    /// The chat is read: where in it each row is that a picture is of.
    pub(super) fn place(&mut self, room: impl Fn(usize) -> Option<(f64, f64)>) {
        for had in &mut self.had {
            had.room = room(had.row);
        }
    }

    /// Hand the pictures over with the lines they are of, whose places in the chat `rooms` are.
    /// What is of no line (of a day that was not wanted) goes. Returns what the photos and videos
    /// look like, those of no line as well.
    pub(super) fn hand_over(&mut self, lines: &mut [Line], rooms: &[(f64, f64)]) -> Vec<Pictured> {
        let mut pictured_ones = Vec::new();
        for had in std::mem::take(&mut self.had) {
            let line = lines.iter_mut().zip(rooms).find(|(line, room)| {
                line.media.is_none()
                    && line.time.is_some()
                    && pictured(&line.text) == Some(had.kind)
                    && had.room.is_some_and(|(top, bottom)| {
                        (top - room.0).abs() < 1.0 && (bottom - room.1).abs() < 1.0
                    })
            });
            if let Some((looks, ratio)) = had.looks {
                pictured_ones.push(Pictured {
                    wanted: Wanted {
                        looks,
                        ratio,
                        video: had.kind == "video",
                    },
                    day: line.as_ref().map(|(line, _)| line.date),
                });
            }
            let file = had.file.file_name().map(|n| n.to_string_lossy());
            match (line, file) {
                (Some((line, _)), Some(file)) => {
                    line.media = Some(Media {
                        file: file.into_owned(),
                        kind: had.kind,
                        name: None,
                        preview: !had.whole,
                    });
                }
                _ => {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        let near = had.room.map(|(top, _)| {
                            let off = rooms.iter().map(|room| (room.0 - top).abs());
                            off.fold(f64::INFINITY, f64::min)
                        });
                        eprintln!("pictures: one is of no line, the nearest is {near:?} away");
                    }
                    let _ = std::fs::remove_file(&had.file);
                }
            }
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            let none = lines
                .iter()
                .zip(rooms)
                .filter(|(line, _)| line.media.is_none() && pictured(&line.text).is_some())
                .map(|(_, room)| (room.1 - room.0).round());
            eprintln!(
                "pictures: rows without one, how high: {:?}",
                none.collect::<Vec<_>>()
            );
        }
        pictured_ones
    }
}

/// Nothing came of the reading: its pictures go with it.
impl Drop for Pictures {
    fn drop(&mut self) {
        for had in &self.had {
            let _ = std::fs::remove_file(&had.file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keep::Dots;
    use crate::line::{Options, Reader};
    use crate::ui::{Node, Role};

    const LIST: Frame = Frame {
        x: 0.0,
        y: 100.0,
        width: 400.0,
        height: 600.0,
    };
    const HIGH: f64 = 100.0;

    /// A made-up phone: a day and under it messages of one height, each a sticker, a photo,
    /// several photos or a text, each picture in colours of its own.
    struct Phone {
        kinds: Vec<&'static str>,
        /// How far the list stands above its newest end.
        back: f64,
        in_view: Vec<InView>,
        /// Which were opened, by their number.
        opened: Vec<usize>,
        /// Of these the viewer shows nothing.
        gone: Vec<usize>,
        /// Something small lies over the list here.
        button: Vec<Frame>,
    }

    impl Phone {
        fn new(kinds: &[&'static str]) -> Self {
            Self {
                kinds: kinds.to_vec(),
                back: 0.0,
                in_view: Vec::new(),
                opened: Vec::new(),
                gone: Vec::new(),
                button: Vec::new(),
            }
        }

        fn whole(&self) -> f64 {
            (self.kinds.len() + 1) as f64 * HIGH
        }

        fn top(&self, row: usize) -> f64 {
            LIST.bottom() + self.back - self.whole() + row as f64 * HIGH
        }

        /// What is at a place: the number of a message, and how far down in its row.
        fn at(&self, y: f64) -> Option<(usize, f64)> {
            let down = y - self.top(1);
            let row = (down / HIGH).floor();
            (row >= 0.0 && row < self.kinds.len() as f64).then(|| (row as usize, down % HIGH))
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

    /// Two colours that tell the number of a message.
    fn colour(number: usize, left: bool) -> [u8; 3] {
        [if left { 200 } else { 40 }, number as u8 * 5, 90]
    }

    fn picture_of(row: f64) -> Frame {
        Frame {
            x: 50.0,
            y: row + 10.0,
            width: 120.0,
            height: 80.0,
        }
    }

    impl Screen for Phone {
        fn read(&mut self) -> Result<Node> {
            let title = made(Role::Text, "header_title", "Alice", LIST, vec![]);
            let list = made(Role::List, "chathistory_message_list", "", LIST, vec![]);
            Ok(made(Role::Window, "", "", LIST, vec![title, list]))
        }
        fn rows_in_view(&mut self, _list: Frame) -> Result<Vec<Node>> {
            let mut rows = Vec::new();
            for row in 0..=self.kinds.len() {
                let top = self.top(row).max(LIST.y);
                let bottom = (self.top(row) + HIGH).min(LIST.bottom());
                if bottom - top < 1.0 {
                    continue;
                }
                let frame = Frame {
                    y: top,
                    height: bottom - top,
                    ..LIST
                };
                if row == 0 {
                    let day = made(Role::Text, "", "2026年3月1日", frame, vec![]);
                    rows.push(made(
                        Role::Other,
                        "chat_ui_row_date_indicator",
                        "",
                        frame,
                        vec![day],
                    ));
                    continue;
                }
                let mut parts = Vec::new();
                let whole = picture_of(self.top(row));
                let in_list = Frame {
                    y: whole.y.max(LIST.y),
                    height: whole.bottom().min(LIST.bottom()) - whole.y.max(LIST.y),
                    ..whole
                };
                if in_list.height > 0.0 {
                    let (id, text) = match self.kinds[row - 1] {
                        "sticker" => ("chat_ui_row_sticker_view", ""),
                        "photo" => (crate::android::PHOTO, ""),
                        "several" => ("chathistory_row_msg_grid_image_root", ""),
                        text => ("chat_ui_message_text", text),
                    };
                    parts.push(made(Role::Other, id, text, in_list, vec![]));
                }
                if bottom == self.top(row) + HIGH {
                    let time = format!("上午 9:{:02}", row - 1);
                    parts.push(made(
                        Role::Text,
                        "chat_ui_row_timestamp",
                        &time,
                        frame,
                        vec![],
                    ));
                }
                let id = "chat_ui_row_swipeable_framelayout";
                rows.push(made(Role::Other, id, "", frame, parts));
            }
            self.in_view = rows.iter().flat_map(crate::line::phone::pictures).collect();
            for one in &mut self.in_view {
                let place = one.frame;
                one.over = self
                    .button
                    .iter()
                    .copied()
                    .filter(|b| {
                        b.x < place.x + place.width
                            && place.x < b.x + b.width
                            && b.y < place.bottom()
                            && place.y < b.bottom()
                    })
                    .collect();
            }
            Ok(rows)
        }
        fn press(&mut self, _handle: usize) -> Result<()> {
            Ok(())
        }
        fn scroll(&mut self, _list: Frame, distance: f64) -> Result<bool> {
            let most = self.whole() - LIST.height;
            self.back = (self.back + distance).clamp(0.0, most);
            Ok(true)
        }
        fn waits_for_rest(&self) -> bool {
            true
        }
        fn tells_pictures(&self) -> bool {
            true
        }
        fn pictures_in_view(&self) -> Vec<InView> {
            self.in_view.clone()
        }
        fn shown(&mut self, list: Frame) -> Result<Option<Shown>> {
            let (width, height) = (400, 700);
            let mut pixels = Vec::new();
            for dot in 0..width * height {
                let (x, y) = (f64::from(dot % width), f64::from(dot / width));
                let button = self
                    .button
                    .iter()
                    .any(|b| x >= b.x && x < b.x + b.width && y >= b.y && y < b.bottom());
                pixels.extend(match self.at(y) {
                    _ if button => [0; 3],
                    Some((number, down))
                        if (50.0..170.0).contains(&x) && (10.0..90.0).contains(&down) =>
                    {
                        colour(number, x < 110.0)
                    }
                    _ => [255; 3],
                });
            }
            let picture = Picture {
                width,
                height,
                pixels,
            };
            Ok(Some(Shown::of(Dots::Plain(picture), list, 0.0, 0.0, 1.0)))
        }
        fn photo_opened(&mut self, place: Frame) -> Result<Opened> {
            let (number, _) = self.at(place.y).expect("a message");
            assert_eq!(self.kinds[number], "photo");
            self.opened.push(number);
            if self.gone.contains(&number) {
                return Ok(Opened::NotHad);
            }
            let pixels = (0..300 * 200).flat_map(|dot| colour(number, dot % 300 < 150));
            Ok(Opened::Photo(Picture {
                width: 300,
                height: 200,
                pixels: pixels.collect(),
            }))
        }
        fn describe(&self) -> String {
            "a made-up phone".to_string()
        }
    }

    /// Read the chat; of every message the kind and size of its picture, which has to be its own.
    fn read(phone: &mut Phone, opened: usize) -> Vec<Option<(&'static str, u32, u32)>> {
        let folder = tempfile::tempdir().unwrap();
        let kinds = phone.kinds.len();
        let mut reader = Reader::new(phone, "line-test", Options::default(), Default::default())
            .take_pictures(folder.path(), "chat-0001", opened);
        let read = reader.read_open_chat().unwrap();
        drop(reader);
        assert_eq!(read.lines.len(), kinds);
        let mut files = 0;
        let had = read.lines.iter().enumerate().map(|(number, line)| {
            let media = line.media.as_ref()?;
            files += 1;
            assert!(media.preview);
            let png = std::fs::read(folder.path().join(&media.file)).unwrap();
            let picture = Picture::decode(&png).unwrap();
            assert_eq!(picture.pixels[..3], colour(number, true), "of {number}");
            Some((media.kind, picture.width, picture.height))
        });
        let had = had.collect();
        // What took the place of another, or is of no line, is not left behind.
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), files);
        had
    }

    #[test]
    fn every_picture_goes_to_its_message_and_photos_come_as_the_viewer_shows_them() {
        let kinds = ["photo", "sticker", "hello", "photo", "several"].repeat(4);
        let mut phone = Phone::new(&kinds);
        let had = read(&mut phone, 40);
        for (number, had) in had.iter().enumerate() {
            let small = match kinds[number] {
                "sticker" => Some(("sticker", 120, 80)),
                "several" => Some(("image", 120, 80)),
                // At the newest end a new message may move the list: none is opened there.
                "photo" if number >= 18 => Some(("image", 120, 80)),
                "photo" => Some(("image", 300, 200)),
                _ => None,
            };
            assert_eq!(*had, small, "message {number}");
        }
        let mut once = phone.opened.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(once.len(), phone.opened.len());
    }

    #[test]
    fn only_so_many_photos_are_opened_and_none_after_some_that_did_not_come() {
        let mut phone = Phone::new(&["photo"; 30]);
        let had = read(&mut phone, 5);
        assert_eq!(phone.opened.len(), 5);
        assert_eq!(had.iter().flatten().count(), 30);
        assert_eq!(had.iter().flatten().filter(|had| had.1 == 300).count(), 5);

        let mut phone = Phone::new(&["photo"; 30]);
        phone.gone = (0..30).collect();
        let had = read(&mut phone, 40);
        assert_eq!(phone.opened.len(), NOT_HAD);
        assert!(had.iter().all(|had| *had == Some(("image", 120, 80))));
    }

    #[test]
    fn a_picture_something_lay_over_is_taken_anew_where_it_is_seen_clear() {
        let mut phone = Phone::new(&["sticker"; 20]);
        phone.button = vec![Frame {
            x: 150.0,
            y: 640.0,
            width: 40.0,
            height: 40.0,
        }];
        assert!(read(&mut phone, 0).iter().all(Option::is_some));
    }

    #[test]
    fn the_list_goes_no_further_than_every_picture_comes_out_from_under_what_floats_over_it() {
        let mut phone = Phone::new(&["sticker"; 20]);
        // Half of the list, which is less than a step leaves in view of every row.
        phone.button = vec![Frame {
            x: 0.0,
            y: 100.0,
            width: 400.0,
            height: 350.0,
        }];
        let had = read(&mut phone, 0);
        // (The oldest stand under it for good.)
        assert!(had[3..].iter().all(Option::is_some), "{had:?}");
    }

    #[test]
    fn a_picture_line_has_not_drawn_yet_is_known_by_its_one_colour() {
        assert!(is_blank(&[200; 300]));
        let half = [[200; 150], [90; 150]].concat();
        assert!(!is_blank(&half));
    }
}
