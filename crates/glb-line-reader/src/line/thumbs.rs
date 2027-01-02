//! The thumbnails LINE for Android keeps as files, laid against the pictures the screen showed.
//!
//! The files are named by a number only the app knows, in folders that are not called as the chats
//! are, and their times tell when they were fetched, not when the message was sent. So what a file
//! belongs to is told by what is on it alone: it has to look as the message does on screen, and no
//! other file may look nearly so.

use crate::ui::{Screen, Thumbnail};
use crate::vlm::Picture;
use anyhow::{Context as _, Result};
use chrono::NaiveDate;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SIDE: usize = 16;
/// How much alike a file and the screen have to be (1: the same). The same photo was seen at 0.99
/// and more, another one never over 0.94.
const ALIKE: f64 = 0.985;
/// And how much less alike every other file has to be.
const APART: f64 = 0.03;

/// So many of the newest files of a folder tell whether it is the one of a chat.
const TO_KNOW_A_FOLDER: usize = 12;
const FOLDERS: usize = 80;
const FILES: usize = 400;
/// So many files of a folder have to be pictures of a chat before the folder is taken for that
/// chat's. Three that are of no other folder are no chance: of 74 pictures of 12 chats none was
/// found in the folder of another. What may mislead are photos sent on out of another chat, and
/// those come together: so they have to be of two days, or twice as many.
const TO_TIE: usize = 3;
const DAYS_TO_TIE: usize = 2;
const TO_TIE_IN_A_DAY: usize = 6;
/// So many files are fetched at once.
const AT_ONCE: usize = 60;
/// A file larger than this is no thumbnail.
const LARGEST: u64 = 512 * 1024;

/// What a picture looks like, as light and dark in a few fields.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Looks {
    fields: Vec<f64>,
}

impl Looks {
    /// Of a picture of `width` by `height` dots, of which the middle part that is `ratio` times as
    /// wide as high is looked at. Of a video the very middle is left out: a sign to play it
    /// lies there on screen. Nothing where it is all of about one light.
    fn of(
        light: impl Fn(usize, usize) -> f64,
        (width, height): (usize, usize),
        ratio: f64,
        video: bool,
    ) -> Option<Self> {
        let (wide, high) = (width as f64, height as f64);
        let (wide, high) = if wide / high > ratio {
            (high * ratio, high)
        } else {
            (wide, wide / ratio)
        };
        let left = (width as f64 - wide) / 2.0;
        let top = (height as f64 - high) / 2.0;
        let edge = |from: f64, length: f64, n: usize, most: usize| {
            ((from + length * n as f64 / SIDE as f64).round() as usize).min(most)
        };
        let mut fields = Vec::with_capacity(SIDE * SIDE);
        for row in 0..SIDE {
            for column in 0..SIDE {
                if video && (5..11).contains(&row) && (4..12).contains(&column) {
                    continue;
                }
                let (from_x, to_x) = (
                    edge(left, wide, column, width),
                    edge(left, wide, column + 1, width),
                );
                let (from_y, to_y) = (
                    edge(top, high, row, height),
                    edge(top, high, row + 1, height),
                );
                let dots = (to_x - from_x) * (to_y - from_y);
                if dots == 0 {
                    return None;
                }
                let sum: f64 = (from_y..to_y)
                    .flat_map(|y| (from_x..to_x).map(move |x| (x, y)))
                    .map(|(x, y)| light(x, y))
                    .sum();
                fields.push(sum / dots as f64);
            }
        }
        let mean = fields.iter().sum::<f64>() / fields.len() as f64;
        for field in &mut fields {
            *field -= mean;
        }
        let length = fields.iter().map(|field| field * field).sum::<f64>().sqrt();
        if length < 6.0 * (fields.len() as f64).sqrt() {
            return None;
        }
        for field in &mut fields {
            *field /= length;
        }
        Some(Self { fields })
    }

    pub(super) fn of_picture(picture: &Picture, video: bool) -> Option<Self> {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let light = |x: usize, y: usize| {
            let at = (y * width + x) * 3;
            brightness(&picture.pixels[at..at + 3])
        };
        let ratio = width as f64 / height as f64;
        Self::of(light, (width, height), ratio, video)
    }

    fn like(&self, other: &Self) -> f64 {
        self.fields
            .iter()
            .zip(&other.fields)
            .map(|(a, b)| a * b)
            .sum()
    }
}

fn brightness(dot: &[u8]) -> f64 {
    0.299 * f64::from(dot[0]) + 0.587 * f64::from(dot[1]) + 0.114 * f64::from(dot[2])
}

/// A file as it came and its picture, light and dark only.
struct File {
    thumbnail: Thumbnail,
    bytes: Vec<u8>,
    width: usize,
    height: usize,
    light: Vec<u8>,
}

impl File {
    fn read(thumbnail: Thumbnail, bytes: Vec<u8>) -> Option<Self> {
        let mut decoder = jpeg_decoder::Decoder::new(&bytes[..]);
        let pixels = decoder.decode().ok()?;
        let told = decoder.info()?;
        let light = match told.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => pixels
                .as_chunks::<3>()
                .0
                .iter()
                .map(|dot| brightness(dot).round() as u8)
                .collect(),
            jpeg_decoder::PixelFormat::L8 => pixels,
            _ => return None,
        };
        Some(Self {
            thumbnail,
            bytes,
            width: usize::from(told.width),
            height: usize::from(told.height),
            light,
        })
    }

    fn looks(&self, ratio: f64, video: bool) -> Option<Looks> {
        let light = |x: usize, y: usize| f64::from(self.light[y * self.width + x]);
        Looks::of(light, (self.width, self.height), ratio, video)
    }
}

/// A picture of the chat on screen whose file is looked for.
#[derive(Debug, Clone)]
pub(super) struct Wanted {
    pub(super) looks: Looks,
    /// How many times as wide as high it is on screen.
    pub(super) ratio: f64,
    pub(super) video: bool,
}

/// The file of a picture.
pub(super) struct Found {
    pub(super) bytes: Vec<u8>,
    /// How many times as wide as high it is.
    pub(super) ratio: f64,
    /// The photo or video itself and the ending for it, where the app has that, too.
    pub(super) itself: Option<(Vec<u8>, &'static str)>,
}

/// Which of the files each of the pictures is, where that is certain.
fn lay(wanted: &[Wanted], files: &[&File]) -> Vec<Option<usize>> {
    wanted
        .iter()
        .map(|one| {
            let mut alike: Vec<(f64, usize)> = files
                .iter()
                .enumerate()
                .filter_map(|(at, file)| {
                    Some((file.looks(one.ratio, one.video)?.like(&one.looks), at))
                })
                .collect();
            alike.sort_by(|a, b| b.0.total_cmp(&a.0));
            let best = alike.first().filter(|best| best.0 >= ALIKE)?;
            let apart = alike.get(1).is_none_or(|next| next.0 <= best.0 - APART);
            apart.then_some(best.1)
        })
        .collect()
}

fn fetch(screen: &mut dyn Screen, wanted: Vec<Thumbnail>) -> Vec<File> {
    let files = screen.thumbnail_files(&wanted);
    wanted
        .into_iter()
        .zip(files)
        .filter_map(|(thumbnail, bytes)| File::read(thumbnail, bytes))
        .collect()
}

/// A picture a chat showed, and the day of its message where that is known.
#[derive(Debug, Clone)]
pub struct Pictured {
    pub(super) wanted: Wanted,
    pub(super) day: Option<NaiveDate>,
}

/// The pictures of one chat of the run.
pub struct ChatPictures {
    /// What the transcript of the chat is called, by which it is told from the others.
    pub transcript: String,
    pub title: String,
    pub pictures: Vec<Pictured>,
}

/// What is handed over of the folder of a chat.
#[derive(Serialize)]
pub struct Leftovers {
    pub format: &'static str,
    /// In the order of the numbers the app has for the messages.
    pub files: Vec<Leftover>,
    #[serde(skip)]
    pub transcript: String,
    #[serde(skip)]
    pub title: String,
}

#[derive(Serialize)]
pub struct Leftover {
    /// Its name in the folder of the transcripts.
    pub file: String,
    /// The photo or video itself, likewise, where the app has that and nothing else brought it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub itself: Option<String>,
    /// Whether it is a picture of a message of the transcript.
    pub of_message: bool,
    /// What it is known by in later runs, once it was stored.
    pub mark: String,
}

/// The folders of thumbnails, and which of them are of a chat of the run.
#[derive(Default)]
pub struct Collected {
    pub chats: Vec<Leftovers>,
    /// How many folders there are, and how many of them are of no chat for certain.
    pub folders: usize,
    pub left_out: usize,
}

/// A picture of a chat that is a file of a folder: the day of its message, the folder, and the
/// number of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hit {
    day: Option<NaiveDate>,
    folder: usize,
    number: u64,
}

/// What one chat showed: how many pictures, and for each that is in any folder where it is.
#[derive(Default)]
struct Laid {
    pictures: usize,
    hits: Vec<Vec<Hit>>,
}

impl Laid {
    /// The pictures that are in one folder alone. What was sent to several chats is in the
    /// folders of all of them and tells nothing.
    fn telling(&self) -> impl Iterator<Item = &Hit> {
        self.hits
            .iter()
            .filter(|hits| hits.len() == 1)
            .map(|hits| &hits[0])
    }
}

/// Which folder is whose, where that is certain: enough pictures of the chat are in it, and more
/// than half of all the chat showed, none is in another folder alone, and no picture of another
/// chat is in this one alone.
fn ties(chats: &[Laid]) -> Vec<Option<usize>> {
    let mut in_folder: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (chat, laid) in chats.iter().enumerate() {
        for hit in laid.telling() {
            in_folder.entry(hit.folder).or_default().insert(chat);
        }
    }
    chats
        .iter()
        .map(|laid| {
            let folder = laid.telling().next()?.folder;
            let files: BTreeSet<u64> = laid.telling().map(|hit| hit.number).collect();
            let days: BTreeSet<NaiveDate> = laid.telling().filter_map(|hit| hit.day).collect();
            let certain = laid.telling().all(|hit| hit.folder == folder)
                && files.len() >= TO_TIE
                && (days.len() >= DAYS_TO_TIE || files.len() >= TO_TIE_IN_A_DAY)
                && files.len() * 2 > laid.pictures
                && in_folder[&folder].len() == 1;
            certain.then_some(folder)
        })
        .collect()
}

/// The thumbnails by their folders: the newest of each first, and the folder with the newest of
/// all first, as the app numbers the messages of all chats together.
fn folders_of(screen: &mut dyn Screen) -> Vec<Vec<Thumbnail>> {
    let mut folders: BTreeMap<String, Vec<Thumbnail>> = BTreeMap::new();
    for one in screen.thumbnails() {
        if (1..=LARGEST).contains(&one.size) {
            folders.entry(one.folder.clone()).or_default().push(one);
        }
    }
    let mut folders: Vec<Vec<Thumbnail>> = folders.into_values().collect();
    for folder in &mut folders {
        folder.sort_by_key(|one| std::cmp::Reverse(one.number));
    }
    folders.sort_by_key(|folder| std::cmp::Reverse(folder[0].number));
    folders
}

/// A number worked out from which file it is, by which it is known in later runs. It is another
/// one once the app has more of the photo than it had.
fn mark_of(one: &Thumbnail) -> String {
    let whole = one.whole.sent.or(one.whole.shown).unwrap_or(0);
    let told = format!("{}/{}/{}/{whole}", one.folder, one.number, one.size);
    crate::known::number_of(&told)
}

/// The chats of a run are read: what the app still has of theirs as thumbnails, in `out`, with
/// those of no message that was read, but for those that were `taken` in an earlier run. Which message those are of is not known, nor of what day.
pub(super) fn collect(
    screen: &mut dyn Screen,
    chats: &[ChatPictures],
    taken: &BTreeSet<String>,
    out: &Path,
) -> Result<Collected> {
    let folders = folders_of(screen);
    let mut collected = Collected {
        folders: folders.len(),
        left_out: folders.len(),
        ..Collected::default()
    };
    if chats.iter().all(|chat| chat.pictures.len() < TO_TIE) {
        return Ok(collected);
    }
    let all: Vec<Wanted> = (chats.iter())
        .flat_map(|chat| chat.pictures.iter().map(|one| one.wanted.clone()))
        .collect();
    // The newest few of a folder tell whether it is worth looking at all of it.
    let newest = (folders.iter().take(FOLDERS))
        .flat_map(|folder| folder.iter().take(TO_KNOW_A_FOLDER).cloned())
        .collect();
    let newest = fetch(screen, newest);
    let mut hits: Vec<Vec<Hit>> = vec![Vec::new(); all.len()];
    for (at, folder) in folders.iter().enumerate().take(FOLDERS) {
        let of_it = |one: &&File| one.thumbnail.folder == folder[0].folder;
        let few: Vec<&File> = newest.iter().filter(of_it).collect();
        if lay(&all, &few).iter().all(Option::is_none) {
            continue;
        }
        let files = fetch(screen, folder.iter().take(FILES).cloned().collect());
        let files: Vec<&File> = files.iter().collect();
        for (hits, found) in hits.iter_mut().zip(lay(&all, &files)) {
            hits.extend(found.map(|found| Hit {
                day: None,
                folder: at,
                number: files[found].thumbnail.number,
            }));
        }
    }
    let mut hits = hits.into_iter();
    let laid: Vec<Laid> = chats
        .iter()
        .map(|chat| Laid {
            pictures: chat.pictures.len(),
            hits: (chat.pictures.iter().zip(&mut hits))
                .map(|(one, hits)| {
                    let dated = |hit| Hit {
                        day: one.day,
                        ..hit
                    };
                    hits.into_iter().map(dated).collect()
                })
                .collect(),
        })
        .collect();
    let tied = ties(&laid);
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        for (laid, tied) in laid.iter().zip(&tied) {
            let days: BTreeSet<_> = laid.telling().filter_map(|hit| hit.day).collect();
            eprintln!(
                "thumbnails: a chat showed {} pictures, {} in one folder alone, {} in several, \
                 {} folders, {} days, tied {}",
                laid.pictures,
                laid.telling().count(),
                laid.hits.iter().filter(|hits| hits.len() > 1).count(),
                laid.telling()
                    .map(|h| h.folder)
                    .collect::<BTreeSet<_>>()
                    .len(),
                days.len(),
                tied.is_some()
            );
            // Whether the numbers go with the time: of two days, how often the later has the
            // higher number.
            let all: Vec<&Hit> = laid.hits.iter().flatten().collect();
            let pairs = all.iter().flat_map(|a| all.iter().map(move |b| (a, b)));
            let (mut with, mut against) = (0, 0);
            for (a, b) in pairs.filter(|(a, b)| a.folder == b.folder && a.day < b.day) {
                if a.day.is_some() && a.number < b.number {
                    with += 1;
                } else if a.day.is_some() {
                    against += 1;
                }
            }
            eprintln!("thumbnails: numbers with the days {with}, against them {against}");
        }
    }
    for ((chat, laid), tied) in chats.iter().zip(&laid).zip(tied) {
        let Some(tied) = tied else { continue };
        let of_messages: BTreeSet<u64> = (laid.hits.iter().flatten())
            .filter(|hit| hit.folder == tied)
            .map(|hit| hit.number)
            .collect();
        let mut files: Vec<Leftover> = Vec::new();
        let mut folder = folders[tied].clone();
        folder.reverse();
        folder.retain(|one| !taken.contains(&mark_of(one)));
        for some in folder.chunks(AT_ONCE) {
            for (one, bytes) in some.iter().zip(screen.thumbnail_files(some)) {
                // (What is no picture is not kept as one.)
                if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
                    continue;
                }
                let stem = chat.transcript.trim_end_matches(".json");
                let file = format!("{stem}-thumb-{:06}.jpg", files.len() + 1);
                std::fs::write(out.join(&file), bytes)
                    .with_context(|| format!("{file} could not be written"))?;
                let of_message = of_messages.contains(&one.number);
                // (That of a message that was read came with the message.)
                let itself = (!of_message).then(|| screen.whole_file(one)).flatten();
                let itself = match itself {
                    Some(bytes) => crate::files::ending_of(&bytes)
                        .map(|ending| {
                            let whole = format!("{stem}-whole-{:06}.{ending}", files.len() + 1);
                            std::fs::write(out.join(&whole), bytes)
                                .with_context(|| format!("{whole} could not be written"))
                                .map(|()| whole)
                        })
                        .transpose()?,
                    None => None,
                };
                files.push(Leftover {
                    file,
                    itself,
                    of_message,
                    mark: mark_of(one),
                });
            }
        }
        collected.left_out -= 1;
        collected.chats.push(Leftovers {
            format: "glb-line-thumbnails/1",
            files,
            transcript: chat.transcript.clone(),
            title: chat.title.clone(),
        });
    }
    Ok(collected)
}

/// The folder most of these pictures of one chat are of, where that is clear.
fn folder_of(wanted: &[Wanted], files: &[File]) -> Option<String> {
    let mut times: BTreeMap<&str, usize> = BTreeMap::new();
    for at in lay(wanted, &files.iter().collect::<Vec<_>>())
        .into_iter()
        .flatten()
    {
        *times.entry(&files[at].thumbnail.folder).or_default() += 1;
    }
    let most = times.values().copied().max().unwrap_or(0);
    // (A photo may have been sent to several chats.)
    let mut best = times.iter().filter(|(_, times)| **times * 2 > most);
    match (best.next(), best.next()) {
        (Some((folder, _)), None) => Some(folder.to_string()),
        _ => None,
    }
}

/// The files LINE has, for one photo after another of the same chat.
#[derive(Default)]
pub(super) struct Shelf {
    looked: bool,
    folders: Vec<Vec<Thumbnail>>,
    /// The newest few of each folder, until one of them tells the folder of the chat.
    newest: Vec<File>,
    of_chat: Vec<File>,
}

impl Shelf {
    /// The photo itself and the ending for it, where it is certain which file it is. `seen` are
    /// the pictures of the chat so far, which tell its folder together.
    pub(super) fn itself(
        &mut self,
        screen: &mut dyn Screen,
        wanted: &Wanted,
        seen: &[Wanted],
    ) -> Option<(Vec<u8>, &'static str)> {
        if !self.looked {
            self.looked = true;
            self.folders = folders_of(screen);
            self.folders.truncate(FOLDERS);
            let any = |one: &Thumbnail| one.whole != Default::default();
            if !self.folders.iter().flatten().any(any) {
                self.folders.clear();
            }
            let newest = (self.folders.iter())
                .flat_map(|folder| folder.iter().take(TO_KNOW_A_FOLDER).cloned());
            self.newest = fetch(screen, newest.collect());
        }
        let found = |files: &[File]| {
            let all: Vec<&File> = files.iter().collect();
            lay(std::slice::from_ref(wanted), &all)[0]
        };
        if self.of_chat.is_empty() {
            let name = folder_of(seen, &self.newest)?;
            let folder = self.folders.iter().find(|all| all[0].folder == name)?;
            self.of_chat = fetch(screen, folder.iter().take(FILES).cloned().collect());
            self.newest.clear();
        }
        let bytes = screen.whole_file(&self.of_chat[found(&self.of_chat)?].thumbnail)?;
        let ending = crate::files::ending_of(&bytes)?;
        Some((bytes, ending))
    }
}

/// The files of these pictures of one chat, each where it is certain which it is.
pub(super) fn find(screen: &mut dyn Screen, wanted: &[Wanted]) -> Vec<Option<Found>> {
    let none = || wanted.iter().map(|_| None).collect::<Vec<_>>();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut folders = folders_of(screen);
    folders.truncate(FOLDERS);
    let newest = folders
        .iter()
        .flat_map(|folder| folder.iter().take(TO_KNOW_A_FOLDER).cloned())
        .collect();
    let files = fetch(screen, newest);
    let Some(folder) = folder_of(wanted, &files) else {
        return none();
    };
    let Some(mut all) = folders.into_iter().find(|one| one[0].folder == folder) else {
        return none();
    };
    all.truncate(FILES);
    let files = fetch(screen, all);
    lay(wanted, &files.iter().collect::<Vec<_>>())
        .into_iter()
        .map(|at| {
            let file = &files[at?];
            let itself = screen.whole_file(&file.thumbnail);
            Some(Found {
                bytes: file.bytes.clone(),
                ratio: file.width as f64 / file.height as f64,
                itself: itself.and_then(|bytes| {
                    let ending = crate::files::ending_of(&bytes)?;
                    Some((bytes, ending))
                }),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Whole;

    /// A made-up file: patches of light whose place its number tells.
    fn file(number: u64, width: usize, height: usize) -> File {
        let light = (0..width * height)
            .map(|at| {
                let (x, y) = (at % width * 8 / width, at / width * 8 / height);
                let patch = (x * 31 + y * 17 + number as usize * 7) * 2_654_435 % 251;
                patch as u8
            })
            .collect();
        File {
            thumbnail: Thumbnail {
                folder: "c".to_string(),
                number,
                size: 1,
                whole: Default::default(),
            },
            bytes: vec![number as u8],
            width,
            height,
            light,
        }
    }

    /// The same as the chat shows it: larger, and a little lighter.
    fn shown(file: &File, scale: usize, sign: bool) -> Picture {
        let (width, height) = (file.width * scale, file.height * scale);
        let pixels = (0..width * height).flat_map(|at| {
            let (x, y) = (at % width, at / width);
            let middle = x.abs_diff(width / 2) * 12 < width && y.abs_diff(height / 2) * 12 < height;
            let light = f64::from(file.light[y / scale * file.width + x / scale]);
            [if sign && middle {
                255
            } else {
                (light * 0.9 + 20.0) as u8
            }; 3]
        });
        Picture {
            width: width as u32,
            height: height as u32,
            pixels: pixels.collect(),
        }
    }

    fn wanted(picture: &Picture, video: bool) -> Wanted {
        Wanted {
            looks: Looks::of_picture(picture, video).unwrap(),
            ratio: f64::from(picture.width) / f64::from(picture.height),
            video,
        }
    }

    #[test]
    fn a_file_is_known_by_what_is_on_it_and_by_nothing_else() {
        let files: Vec<File> = (1..12).map(|number| file(number, 96, 64)).collect();
        let photo = wanted(&shown(&files[4], 2, false), false);
        let video = wanted(&shown(&files[7], 2, true), true);
        let other = wanted(&shown(&file(40, 96, 64), 2, false), false);
        assert_eq!(
            lay(&[photo, video, other], &files.iter().collect::<Vec<_>>()),
            [Some(4), Some(7), None]
        );
    }

    #[test]
    fn of_two_files_that_look_the_same_none_is_taken() {
        let files = [file(1, 96, 64), file(2, 96, 64), file(1, 96, 64)];
        let files: Vec<&File> = files.iter().collect();
        let photo = || wanted(&shown(files[0], 2, false), false);
        assert_eq!(lay(&[photo()], &files), [None]);
        assert_eq!(lay(&[photo()], &files[..2]), [Some(0)]);
    }

    #[test]
    fn a_picture_of_one_light_looks_like_nothing() {
        let grey = Picture {
            width: 100,
            height: 100,
            pixels: vec![120; 30_000],
        };
        assert!(Looks::of_picture(&grey, false).is_none());
    }

    fn day(n: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2026, 12, n)
    }

    /// What a chat showed: each picture as the day it is of and where it is found.
    fn laid(pictures: &[(u32, &[(usize, u64)])]) -> Laid {
        Laid {
            pictures: pictures.len(),
            hits: pictures
                .iter()
                .map(|(of, found)| {
                    (found.iter())
                        .map(|(folder, number)| Hit {
                            day: day(*of),
                            folder: *folder,
                            number: *number,
                        })
                        .collect()
                })
                .collect(),
        }
    }

    #[test]
    fn a_folder_is_a_chats_by_enough_pictures() {
        let own: &[(u32, &[(usize, u64)])] = &[(1, &[(4, 10)]), (1, &[(4, 11)]), (2, &[(4, 12)])];
        assert_eq!(ties(&[laid(own)]), [Some(4)]);
        // Two are too few, and so is the same file seen twice.
        assert_eq!(ties(&[laid(&own[1..])]), [None]);
        let twice: &[(u32, &[(usize, u64)])] = &[(1, &[(4, 10)]), (2, &[(4, 10)]), (2, &[(4, 12)])];
        assert_eq!(ties(&[laid(twice)]), [None]);
        // All of one day: they may have been sent on together out of another chat.
        let sent_on: &[(u32, &[(usize, u64)])] =
            &[(1, &[(4, 10)]), (1, &[(4, 11)]), (1, &[(4, 12)])];
        assert_eq!(ties(&[laid(sent_on)]), [None]);
        let mut many = sent_on.to_vec();
        many.push((1, &[(4, 13)]));
        many.push((1, &[(4, 14)]));
        assert_eq!(ties(&[laid(&many)]), [None]);
        many.push((1, &[(4, 15)]));
        assert_eq!(ties(&[laid(&many)]), [Some(4)]);
        // Most of what the chat showed is in no folder: this one may be another chat's.
        let mut few = own.to_vec();
        few.extend([(3, &[] as &[(usize, u64)]); 3]);
        assert_eq!(ties(&[laid(&few)]), [None]);
        assert_eq!(ties(&[Laid::default()]), [None]);
    }

    #[test]
    fn a_folder_two_chats_have_pictures_in_is_nobodys() {
        let own: &[(u32, &[(usize, u64)])] = &[(1, &[(4, 10)]), (1, &[(4, 11)]), (2, &[(4, 12)])];
        let other: &[(u32, &[(usize, u64)])] = &[
            (1, &[(5, 20)]),
            (2, &[(5, 21)]),
            (3, &[(5, 22)]),
            (3, &[(4, 13)]),
        ];
        assert_eq!(ties(&[laid(own), laid(other)]), [None, None]);
        // What was sent to both chats is in both folders, and takes nothing from either.
        let mut shared = other.to_vec();
        shared[3].1 = &[(4, 13), (5, 23)];
        assert_eq!(ties(&[laid(own), laid(&shared)]), [Some(4), Some(5)]);
        // But it does not tie a folder to a chat.
        let both: &[(u32, &[(usize, u64)])] = &[
            (1, &[(4, 10), (5, 1)]),
            (2, &[(4, 11), (5, 2)]),
            (3, &[(4, 12), (5, 3)]),
        ];
        assert_eq!(ties(&[laid(both)]), [None]);
    }

    /// A device that has made-up thumbnails as files: folder, number, and which picture.
    struct Device {
        held: Vec<(&'static str, u64, u8)>,
    }

    fn made_up(picture: u8) -> Vec<u8> {
        let path = format!(
            "{}/src/line/made_up_thumbs/{picture}.jpg",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(path).unwrap()
    }

    impl Screen for Device {
        fn read(&mut self) -> Result<crate::ui::Node> {
            unreachable!("the files alone are asked for")
        }
        fn rows_in_view(&mut self, _: crate::ui::Frame) -> Result<Vec<crate::ui::Node>> {
            unreachable!("the files alone are asked for")
        }
        fn press(&mut self, _: usize) -> Result<()> {
            unreachable!("the files alone are asked for")
        }
        fn scroll(&mut self, _: crate::ui::Frame, _: f64) -> Result<bool> {
            unreachable!("the files alone are asked for")
        }
        fn describe(&self) -> String {
            String::new()
        }
        fn thumbnails(&mut self) -> Vec<Thumbnail> {
            let told = |(folder, number, picture): &(&str, u64, u8)| Thumbnail {
                folder: folder.to_string(),
                number: *number,
                size: made_up(*picture).len() as u64,
                whole: Whole {
                    shown: matches!(number, 4 | 5 | 30).then_some(32),
                    sent: None,
                },
            };
            self.held.iter().map(told).collect()
        }
        fn thumbnail_files(&mut self, wanted: &[Thumbnail]) -> Vec<Vec<u8>> {
            let of = |one: &Thumbnail| {
                let held = self
                    .held
                    .iter()
                    .find(|held| held.0 == one.folder && held.1 == one.number);
                made_up(held.unwrap().2)
            };
            wanted.iter().map(of).collect()
        }
        fn whole_file(&mut self, of: &Thumbnail) -> Option<Vec<u8>> {
            // (Nobody but LINE can read what it has of 5.)
            match of.number {
                4 | 30 => Some(b"\x89PNG\r\n\x1a\n and so on".to_vec()),
                5 => Some(vec![7; 32]),
                _ => None,
            }
        }
    }

    /// A chat that showed these pictures, each on a day.
    fn chat(transcript: &str, showed: &[(u8, u32)]) -> ChatPictures {
        let pictures = showed.iter().map(|(picture, of)| {
            let thumbnail = Thumbnail {
                folder: String::new(),
                number: 0,
                size: 0,
                whole: Default::default(),
            };
            let file = File::read(thumbnail, made_up(*picture)).unwrap();
            Pictured {
                wanted: wanted(&shown(&file, 2, false), false),
                day: day(*of),
            }
        });
        ChatPictures {
            transcript: transcript.to_string(),
            title: "讀書會".to_string(),
            pictures: pictures.collect(),
        }
    }

    #[test]
    fn a_photo_the_app_has_as_a_file_need_not_be_opened() {
        let mut device = Device {
            held: vec![
                ("mine", 30, 3),
                ("mine", 4, 4),
                ("mine", 5, 5),
                ("whose", 41, 7),
            ],
        };
        let of = chat("", &[(3, 1), (4, 1), (5, 1), (7, 1), (6, 1)]);
        let mut shelf = Shelf::default();
        let seen: Vec<Wanted> = of.pictures.iter().map(|one| one.wanted.clone()).collect();
        let mut itself = |at: usize| shelf.itself(&mut device, &seen[at], &seen);
        assert!(itself(0).is_some_and(|(_, ending)| ending == "png"));
        assert!(itself(1).is_some());
        // One that only LINE can read, one of another chat, and one there is no file of.
        assert!((2..5).all(|at| itself(at).is_none()));
    }

    #[test]
    fn what_a_folder_has_beside_the_pictures_of_its_chat_is_collected_in_its_order() {
        let mut device = Device {
            held: vec![
                ("mine", 30, 3),
                ("mine", 4, 4),
                ("mine", 10, 1),
                ("mine", 20, 2),
                ("mine", 5, 5),
                ("whose", 40, 6),
                ("whose", 41, 7),
            ],
        };
        let chats = [
            chat("chat-0001.json", &[(1, 1), (2, 2), (3, 3)]),
            // Two pictures tie no folder.
            chat("chat-0002.json", &[(6, 1), (7, 2)]),
        ];
        let out = tempfile::tempdir().unwrap();
        let read = |device: &mut Device| {
            let all = collect(device, &chats, &BTreeSet::new(), out.path()).unwrap();
            assert_eq!((all.folders, all.left_out, all.chats.len()), (2, 1, 1));
            let of = &all.chats[0];
            assert_eq!(of.transcript, "chat-0001.json");
            let bytes = |file: &str| std::fs::read(out.path().join(file)).unwrap();
            (of.files.iter())
                .map(|one| (bytes(&one.file), one.of_message))
                .collect::<Vec<_>>()
        };
        let first = read(&mut device);
        // The photo itself comes along where the app has it, but for those of a message.
        let all = collect(&mut device, &chats, &BTreeSet::new(), out.path()).unwrap();
        let itself = |at: usize| all.chats[0].files[at].itself.as_deref();
        assert_eq!(itself(0), Some("chat-0001-whole-000001.png"));
        assert!((1..5).all(|at| itself(at).is_none()));
        // What was stored is not brought again.
        let taken = (all.chats[0].files[..3].iter().map(|one| one.mark.clone())).collect();
        let left = collect(&mut device, &chats, &taken, out.path()).unwrap();
        assert_eq!(left.chats[0].files.len(), 2);
        let told = |all: &[(u8, bool)]| -> Vec<(Vec<u8>, bool)> {
            all.iter().map(|(n, of)| (made_up(*n), *of)).collect()
        };
        let as_numbered = [(4, false), (5, false), (1, true), (2, true), (3, true)];
        assert_eq!(first, told(&as_numbered));
        assert_eq!(read(&mut device), first);
        // A file is gone from the device: the others are told all the same.
        device.held.remove(1);
        assert_eq!(read(&mut device), told(&as_numbered[1..]));
        // A third picture of the other chat was in this folder alone: it is nobody's.
        let chats = [
            chat("chat-0001.json", &[(1, 1), (2, 2), (3, 3)]),
            chat("chat-0002.json", &[(6, 1), (5, 2)]),
        ];
        let none = collect(&mut device, &chats, &BTreeSet::new(), out.path()).unwrap();
        assert_eq!((none.folders, none.left_out, none.chats.len()), (2, 2, 0));
    }
}
