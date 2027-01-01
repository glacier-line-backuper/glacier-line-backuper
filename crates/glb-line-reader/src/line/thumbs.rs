//! The thumbnails LINE for Android keeps as files, laid against the pictures the screen showed.
//!
//! The files are named by a number only the app knows, in folders that are not called as the chats
//! are, and their times tell when they were fetched, not when the message was sent. So what a file
//! belongs to is told by what is on it alone: it has to look as the message does on screen, and no
//! other file may look nearly so.

use crate::ui::{Screen, Thumbnail};
use crate::vlm::Picture;
use std::collections::BTreeMap;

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
    light: Vec<f64>,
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
                .map(|dot| brightness(dot))
                .collect(),
            jpeg_decoder::PixelFormat::L8 => pixels.iter().map(|dot| f64::from(*dot)).collect(),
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
        let light = |x: usize, y: usize| self.light[y * self.width + x];
        Looks::of(light, (self.width, self.height), ratio, video)
    }
}

/// A picture of the chat on screen whose file is looked for.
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
}

/// Which of the files each of the pictures is, where that is certain.
fn lay(wanted: &[Wanted], files: &[File]) -> Vec<Option<usize>> {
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

/// The files of these pictures of one chat, each where it is certain which it is.
pub(super) fn find(screen: &mut dyn Screen, wanted: &[Wanted]) -> Vec<Option<Found>> {
    let none = || wanted.iter().map(|_| None).collect::<Vec<_>>();
    if wanted.is_empty() {
        return Vec::new();
    }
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
    // The app numbers the messages of all chats together: the chats with the newest first.
    folders.sort_by_key(|folder| std::cmp::Reverse(folder[0].number));
    folders.truncate(FOLDERS);
    let newest = folders
        .iter()
        .flat_map(|folder| folder.iter().take(TO_KNOW_A_FOLDER).cloned())
        .collect();
    let files = fetch(screen, newest);
    let mut times: BTreeMap<&str, usize> = BTreeMap::new();
    for at in lay(wanted, &files).into_iter().flatten() {
        *times.entry(&files[at].thumbnail.folder).or_default() += 1;
    }
    let most = times.values().copied().max().unwrap_or(0);
    // (A photo may have been sent to several chats.)
    let mut best = times.iter().filter(|(_, times)| **times * 2 > most);
    let (Some((folder, _)), None) = (best.next(), best.next()) else {
        return none();
    };
    let folder = folder.to_string();
    let Some(mut all) = folders.into_iter().find(|one| one[0].folder == folder) else {
        return none();
    };
    all.truncate(FILES);
    let files = fetch(screen, all);
    lay(wanted, &files)
        .into_iter()
        .map(|at| {
            let file = &files[at?];
            Some(Found {
                bytes: file.bytes.clone(),
                ratio: file.width as f64 / file.height as f64,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up file: patches of light whose place its number tells.
    fn file(number: u64, width: usize, height: usize) -> File {
        let light = (0..width * height)
            .map(|at| {
                let (x, y) = (at % width * 8 / width, at / width * 8 / height);
                let patch = (x * 31 + y * 17 + number as usize * 7) * 2_654_435 % 251;
                patch as f64
            })
            .collect();
        File {
            thumbnail: Thumbnail {
                folder: "c".to_string(),
                number,
                size: 1,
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
            let light = file.light[y / scale * file.width + x / scale];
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
            lay(&[photo, video, other], &files),
            [Some(4), Some(7), None]
        );
    }

    #[test]
    fn of_two_files_that_look_the_same_none_is_taken() {
        let files = [file(1, 96, 64), file(2, 96, 64), file(1, 96, 64)];
        let photo = || wanted(&shown(&files[0], 2, false), false);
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
}
