//! The albums and notes of a made-up chat, in a window that answers as LINE's does.

use super::shelf::*;
use crate::ocr::TextLine;
use crate::ui::Frame;
use anyhow::{Result, bail};
use chrono::FixedOffset;
use std::path::{Path, PathBuf};
use std::time::Duration;

struct MadeAlbum {
    name: String,
    /// What saving each item comes to: a file, no certain button, or nothing at all.
    items: Vec<char>,
}

#[derive(Clone, Default)]
struct MadeNote {
    author: &'static str,
    text: Vec<&'static str>,
    /// What is only there once the text is unfolded.
    more: Vec<&'static str>,
    photos: usize,
    card: bool,
    date: &'static str,
    comments: Vec<[&'static str; 3]>,
    unfolded: bool,
    commented: bool,
}

/// What a place in the list of notes does when it is clicked.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    More(usize),
    Photos(usize),
    Comments(usize),
    Field,
}

/// The texts, the photos and cards, what can be clicked, and where the list ends.
type Laid = (Vec<TextLine>, Vec<Block>, Vec<(f64, Spot)>, f64);

#[derive(Default)]
struct MadeShelf {
    albums: Vec<MadeAlbum>,
    notes: Vec<MadeNote>,
    tab: Option<Tab>,
    at: f64,
    item: Option<(String, Vec<char>, usize)>,
    saves: usize,
    behind: bool,
    closed: bool,
    /// The words in the field to write a comment are not recognized, or nothing of it is.
    dim_field: bool,
    no_field: bool,
    wrong_clicks: usize,
    /// The item after which LINE does not go on.
    stuck_at: Option<usize>,
    none: bool,
}

const TOP: f64 = 106.0;
const BOTTOM: f64 = 559.0;
const ALBUM: f64 = 366.0;

fn line(text: &str, x: f64, y: f64) -> TextLine {
    let width = text.chars().map(|c| if c.is_ascii() { 7.5 } else { 14.0 });
    TextLine {
        text: text.to_string(),
        frame: Frame {
            x,
            y,
            width: width.sum(),
            height: 14.0,
        },
    }
}

impl MadeShelf {
    /// Everything in the list of notes, as if the window were as high as all of it.
    fn laid(&self) -> Laid {
        let (mut lines, mut blocks, mut spots) = (Vec::new(), Vec::new(), Vec::new());
        let mut y = 160.0;
        for (at, note) in self.notes.iter().enumerate() {
            lines.push(line(note.author, 54.0, y + 14.0));
            y += 48.0;
            let mut text = note.text.clone();
            if note.unfolded {
                text.extend(&note.more);
            }
            for (n, said) in text.iter().enumerate() {
                let cut = !note.unfolded && !note.more.is_empty() && n + 1 == text.len();
                let said = if cut {
                    spots.push((y, Spot::More(at)));
                    format!("{said}… 顯示更多")
                } else {
                    said.to_string()
                };
                if !said.is_empty() {
                    lines.push(line(&said, 16.0, y));
                }
                y += 17.0;
            }
            let mut block = |height: f64, photos: bool, y: &mut f64| {
                let frame = Frame {
                    x: 17.0,
                    y: *y + 6.0,
                    width: 293.0,
                    height,
                };
                // (Words in a photo are no text of the note.)
                lines.push(line("Exit 出口 2020", 60.0, *y + 40.0));
                blocks.push(Block { frame, photos });
                *y += height + 12.0;
            };
            if note.card {
                block(93.0, false, &mut y);
            }
            if note.photos > 0 {
                spots.push((y, Spot::Photos(at)));
                block(254.0, true, &mut y);
            }
            y += 30.0;
            if !note.comments.is_empty() {
                spots.push((y, Spot::Comments(at)));
            }
            lines.push(line(note.date, 16.0, y + 18.0));
            y += 60.0;
            if note.commented {
                for [author, said, date] in &note.comments {
                    lines.push(line(author, 52.0, y));
                    lines.push(line(said, 52.0, y + 18.0));
                    lines.push(line(date, 52.0, y + 40.0));
                    y += 72.0;
                }
                if !self.dim_field && !self.no_field {
                    lines.push(line("請寫下您的留言", 26.0, y + 10.0));
                    lines.push(line("貼文", 274.0, y + 10.0));
                }
                spots.push((y, Spot::Field));
                y += 72.0;
            }
        }
        (lines, blocks, spots, y + 100.0)
    }

    fn shown(&self) -> Vec<(f64, f64)> {
        (0..self.albums.len())
            .map(|n| (TOP + n as f64 * ALBUM - self.at, ALBUM))
            .collect()
    }
}

impl Shelf for MadeShelf {
    fn open(&mut self, _title: &str) -> Result<bool> {
        Ok(!self.none)
    }

    fn close(&mut self) -> Result<()> {
        self.item = None;
        self.closed = true;
        Ok(())
    }

    fn show(&mut self, tab: Tab) -> Result<()> {
        assert!(self.item.is_none(), "an item lies over the window");
        self.tab = Some(tab);
        self.at = 0.0;
        Ok(())
    }

    fn albums(&mut self) -> Result<(Frame, Vec<Frame>)> {
        let row = |(y, height)| Frame {
            x: 0.0,
            y,
            width: 327.0,
            height,
        };
        let rows = match self.shown() {
            none if none.is_empty() => vec![row((TOP, 243.0))],
            some => some.into_iter().map(row).collect(),
        };
        Ok((row((TOP, 537.0)), rows))
    }

    fn look(&mut self) -> Result<View> {
        let (mut lines, mut blocks, spots, _) = self.laid();
        lines.iter_mut().for_each(|line| line.frame.y -= self.at);
        blocks.iter_mut().for_each(|block| block.frame.y -= self.at);
        lines.retain(|line| line.frame.bottom() > TOP - 4.0 && line.frame.y < 640.0);
        blocks.retain_mut(|block| {
            let (from, to) = (block.frame.y.max(TOP), block.frame.bottom().min(640.0));
            (block.frame.y, block.frame.height) = (from, to - from);
            to > from
        });
        Ok(View {
            top: TOP,
            bottom: BOTTOM,
            lines,
            blocks,
            fields: (spots.into_iter())
                .filter(|(_, spot)| *spot == Spot::Field && !self.no_field)
                .map(|(y, _)| Frame {
                    x: 17.0,
                    y: y - self.at,
                    width: 293.0,
                    height: 38.0,
                })
                .filter(|field| field.y > TOP && field.bottom() < 640.0)
                .collect(),
        })
    }

    fn turn(&mut self, down: f64) -> Result<Option<f64>> {
        let end = match self.tab {
            Some(Tab::Albums) => TOP + self.albums.len() as f64 * ALBUM,
            _ => self.laid().3,
        };
        let before = self.at;
        // (It goes a little further than it is told, and not beyond its end.)
        self.at = (before + (down * 1.03).round()).min((end - 643.0).max(0.0));
        Ok(Some(self.at - before))
    }

    fn click(&mut self, x: f64, y: f64) -> Result<()> {
        assert!(self.item.is_none() && y > TOP && y < 640.0);
        if self.tab == Some(Tab::Albums) {
            let Some(at) =
                (self.shown().iter()).position(|(from, _)| y > from + 16.0 && y < from + 310.0)
            else {
                bail!("no album there");
            };
            let album = &self.albums[at];
            if !album.items.is_empty() {
                self.item = Some((album.name.clone(), album.items.clone(), 1));
            }
            return Ok(());
        }
        let hit = (self.laid().2.into_iter()).find(|(top, spot)| {
            let y = y + self.at - top;
            match spot {
                Spot::More(_) => x > 60.0 && (0.0..14.0).contains(&y),
                Spot::Photos(_) => (6.0..260.0).contains(&y),
                Spot::Field => false,
                Spot::Comments(_) => (40.0..70.0).contains(&x) && (-9.0..9.0).contains(&y),
            }
        });
        match hit {
            Some((_, Spot::More(at))) => self.notes[at].unfolded = true,
            Some((_, Spot::Comments(at))) => self.notes[at].commented = true,
            // (The lower photos are not the first.)
            Some((_, Spot::Photos(at))) => {
                let of = self.notes[at].photos;
                self.item = Some(("LINE".to_string(), vec!['f'; of], of.min(3)));
            }
            Some((_, Spot::Field)) | None => self.wrong_clicks += 1,
        }
        Ok(())
    }

    fn comments_at(&mut self, date: f64) -> Option<CommentButton> {
        let y = date - 18.0;
        let spots = self.laid().2;
        let (_, spot) = (spots.into_iter()).find(|(top, spot)| {
            matches!(spot, Spot::Comments(_)) && (top - self.at - y).abs() < 2.0
        })?;
        let Spot::Comments(at) = spot else {
            return None;
        };
        Some(CommentButton {
            x: 54.0,
            y,
            count: self.notes[at].comments.len() as u64,
        })
    }

    fn item(&mut self) -> Option<Counted> {
        let (name, items, at) = self.item.as_ref()?;
        Some(Counted {
            name: name.clone(),
            at: *at,
            of: items.len(),
        })
    }

    fn step(&mut self, forward: bool) -> Result<bool> {
        let (_, items, at) = self.item.as_mut().expect("an item");
        let to = if forward { *at + 1 } else { *at - 1 };
        let there = (1..=items.len()).contains(&to);
        if forward && self.stuck_at == Some(*at) {
            anyhow::bail!("another window lies over the place");
        }
        if there {
            *at = to;
        }
        Ok(there)
    }

    fn save(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        let (_, items, at) = self.item.as_ref().expect("an item");
        match items[at - 1] {
            'f' => {
                self.saves += 1;
                Ok(Some(folder.join(format!("{name}.jpg"))))
            }
            '?' => Ok(None),
            _ => bail!("LINE saved no file"),
        }
    }

    fn close_item(&mut self) -> Result<()> {
        self.item = None;
        Ok(())
    }

    fn opens_comments(&self) -> bool {
        self.behind
    }

    fn wait(&self, _time: Duration) {}
}

fn album(name: &str, items: &str) -> MadeAlbum {
    MadeAlbum {
        name: name.to_string(),
        items: items.chars().collect(),
    }
}

/// Read it; what was found, the marks a server would write down, and how many items may still
/// be saved.
fn read(shelf: &mut MadeShelf, marks: &str, mut left: usize) -> (Vec<Found>, String, usize) {
    let seen = Seen::read(marks);
    let mut found = Vec::new();
    let mut reading = Reading {
        shelf,
        title: "一群人".to_string(),
        key: "一群人".to_string(),
        folder: PathBuf::from("/out"),
        prefix: "shelf-0001".to_string(),
        seen: &seen,
        left: &mut left,
        zone: FixedOffset::east_opt(8 * 3600).unwrap(),
        stop: &|| false,
        saved: 0,
    };
    reading
        .read(&mut |one| {
            found.push(one);
            Ok(())
        })
        .unwrap();
    assert!(shelf.closed);
    let mut all = marks.to_string();
    for one in &found {
        match one {
            Found::Album(album) => all += &format!("{}\n", album.mark),
            Found::Notes { notes, mark } => {
                for mark in notes.iter().map(|note| &note.mark).chain(mark) {
                    all += &format!("{mark}\n");
                }
            }
        }
    }
    (found, all, left)
}

fn albums(found: &[Found]) -> Vec<(&str, usize, usize, bool)> {
    (found.iter())
        .filter_map(|one| match one {
            Found::Album(album) => Some((
                album.name.as_str(),
                album.told,
                album.files.len(),
                album.all,
            )),
            Found::Notes { .. } => None,
        })
        .collect()
}

fn notes(found: &[Found]) -> Vec<&NoteFound> {
    (found.iter())
        .filter_map(|one| match one {
            Found::Notes { notes, .. } => Some(notes),
            Found::Album(_) => None,
        })
        .flatten()
        .collect()
}

fn gone_through(found: &[Found]) -> bool {
    matches!(found.last(), Some(Found::Notes { mark: Some(_), .. }))
}

#[test]
fn a_title_tells_the_album_and_where_in_it() {
    let told = Counted::told("旅行 (2026)(3/52)").unwrap();
    assert_eq!(
        (told.name.as_str(), told.at, told.of),
        ("旅行 (2026)", 3, 52)
    );
    for other in ["LINE", "旅行(2026)", "a(0/3)", "a(4/3)", "a(x/3)"] {
        assert_eq!(Counted::told(other), None, "{other}");
    }
}

#[test]
fn every_album_is_read_once_and_not_again() {
    let mut shelf = MadeShelf {
        albums: vec![
            album("貓", "fffff"),
            album("旅行", "f"),
            album("婚禮", "fff"),
            album("空", ""),
        ],
        ..MadeShelf::default()
    };
    let (found, marks, left) = read(&mut shelf, "", 100);
    assert_eq!(
        albums(&found),
        [
            ("貓", 5, 5, true),
            ("旅行", 1, 1, true),
            ("婚禮", 3, 3, true)
        ]
    );
    assert_eq!((left, shelf.saves), (91, 9));
    // (One that does not open may be one LINE has not fetched.)
    assert!(!gone_through(&found));
    shelf.albums.pop();
    let (found, marks, _) = read(&mut shelf, &marks, 100);
    assert!(albums(&found).is_empty() && gone_through(&found));
    assert!(Seen::read(&marks).has("一群人") && !Seen::read(&marks).has("別人"));
    // One photo more: the whole album again, as nothing tells where it was put.
    shelf.albums[1].items.push('f');
    let (found, ..) = read(&mut shelf, &marks, 100);
    assert_eq!(albums(&found), [("旅行", 2, 2, true)]);
}

#[test]
fn an_album_too_big_for_one_run_goes_on_with_the_next() {
    let mut shelf = MadeShelf {
        albums: vec![album("貓", "fffffff"), album("旅行", "ff")],
        ..MadeShelf::default()
    };
    let (found, marks, left) = read(&mut shelf, "", 4);
    assert_eq!((albums(&found), left), (vec![("貓", 7, 4, false)], 0));
    assert!(!gone_through(&found));
    let (found, marks, _) = read(&mut shelf, &marks, 4);
    // What the run before saved is not among these: nothing may be taken for gone.
    assert_eq!(albums(&found), [("貓", 7, 3, false), ("旅行", 2, 1, false)]);
    let (found, marks, _) = read(&mut shelf, &marks, 4);
    assert_eq!(albums(&found), [("旅行", 2, 1, false)]);
    assert!(gone_through(&found));
    let (found, ..) = read(&mut shelf, &marks, 4);
    assert!(albums(&found).is_empty());
}

#[test]
fn what_was_not_saved_never_counts_as_gone() {
    let mut shelf = MadeShelf {
        albums: vec![album("貓", "ff?f"), album("旅行", "fxf")],
        ..MadeShelf::default()
    };
    let (found, marks, _) = read(&mut shelf, "", 100);
    assert_eq!(albums(&found), [("貓", 4, 3, false), ("旅行", 3, 2, false)]);
    assert!(!gone_through(&found));
    // The one LINE failed to save is tried again, the one without a certain button is not.
    shelf.albums[1].items[1] = 'f';
    let (found, marks, _) = read(&mut shelf, &marks, 100);
    assert_eq!(albums(&found), [("旅行", 3, 3, true)]);
    assert!(gone_through(&found));
    // Fewer than before may be what LINE has fetched so far: only the second time it is so.
    shelf.albums[1].items.pop();
    let (found, marks, _) = read(&mut shelf, &marks, 100);
    assert_eq!(albums(&found), [("旅行", 2, 2, false)]);
    let (found, marks, _) = read(&mut shelf, &marks, 100);
    assert_eq!(albums(&found), [("旅行", 2, 2, true)]);
    assert!(albums(&read(&mut shelf, &marks, 100).0).is_empty());
}

#[test]
fn an_album_that_stops_in_the_middle_keeps_what_was_saved() {
    let mut shelf = MadeShelf {
        albums: vec![album("貓", "ffffff")],
        stuck_at: Some(4),
        ..MadeShelf::default()
    };
    let (found, marks, _) = read(&mut shelf, "", 100);
    assert_eq!(albums(&found), [("貓", 6, 4, false)]);
    assert!(!gone_through(&found));
    // The next time goes on behind them.
    shelf.stuck_at = None;
    let (found, ..) = read(&mut shelf, &marks, 100);
    assert_eq!(albums(&found), [("貓", 6, 2, false)]);
}

fn made_notes() -> Vec<MadeNote> {
    vec![
        MadeNote {
            author: "小美",
            text: vec!["第一行", "", "第三行"],
            more: vec!["後面的字", "最後一行"],
            date: "2026.9.25 上午 9:35",
            ..MadeNote::default()
        },
        MadeNote {
            author: "阿明",
            text: vec!["https://example.com/a"],
            card: true,
            date: "2026.8.1 下午 12:05",
            ..MadeNote::default()
        },
        MadeNote {
            author: "小美",
            photos: 5,
            date: "2026.7.2 下午 9:07",
            comments: vec![
                ["阿明", "好看", "2026.7.2 下午 9:10"],
                ["小美", "謝謝", "2026.7.3 上午 12:01"],
            ],
            ..MadeNote::default()
        },
        MadeNote {
            author: "Bob",
            text: vec!["last one"],
            date: "2025.1.9 上午 8:00",
            ..MadeNote::default()
        },
    ]
}

#[test]
fn notes_are_read_with_photos_and_comments() {
    let mut shelf = MadeShelf {
        notes: made_notes(),
        behind: true,
        ..MadeShelf::default()
    };
    let (found, marks, left) = read(&mut shelf, "", 100);
    let read_now = notes(&found);
    let told: Vec<(&str, String, &str, usize, usize)> = (read_now.iter())
        .map(|note| {
            let at = note.at.format("%Y-%m-%d %H:%M").to_string();
            let counts = (note.files.len(), note.comments.len());
            (
                note.author.as_str(),
                at,
                note.text.as_str(),
                counts.0,
                counts.1,
            )
        })
        .collect();
    let at = |at: &str| at.to_string();
    assert_eq!(
        told,
        [
            (
                "小美",
                at("2026-09-25 09:35"),
                "第一行\n\n第三行\n後面的字\n最後一行",
                0,
                0
            ),
            (
                "阿明",
                at("2026-08-01 12:05"),
                "https://example.com/a",
                0,
                0
            ),
            ("小美", at("2026-07-02 21:07"), "", 5, 2),
            ("Bob", at("2025-01-09 08:00"), "last one", 0, 0),
        ]
    );
    let comment = &read_now[2].comments[1];
    assert_eq!(
        (comment.author.as_str(), comment.text.as_str()),
        ("小美", "謝謝")
    );
    assert_eq!(
        comment.at.unwrap().to_rfc3339(),
        "2026-07-03T00:01:00+08:00"
    );
    assert_eq!((left, shelf.wrong_clicks), (95, 0));
    assert!(gone_through(&found));

    // Nothing is new: no photo is opened. Then somebody writes a comment.
    shelf.notes = made_notes();
    let (found, marks, left) = read(&mut shelf, &marks, 100);
    assert_eq!((notes(&found).len(), left), (0, 100));
    shelf.notes = made_notes();
    shelf.notes[2]
        .comments
        .push(["Bob", "nice", "2026.7.4 上午 9:00"]);
    let (found, ..) = read(&mut shelf, &marks, 100);
    assert_eq!(notes(&found).len(), 1);
    assert_eq!(notes(&found)[0].comments.len(), 3);
}

#[test]
fn comments_end_also_where_their_field_is_not_recognized() {
    for (dim_field, no_field) in [(true, false), (true, true)] {
        let mut shelf = MadeShelf {
            notes: made_notes(),
            behind: true,
            dim_field,
            no_field,
            ..MadeShelf::default()
        };
        // Two with comments, one after the other.
        shelf.notes[3].comments = vec![["阿明", "好", "2025.1.9 上午 8:10"]];
        let (found, ..) = read(&mut shelf, "", 100);
        let told: Vec<(&str, usize)> = (notes(&found).iter())
            .map(|note| (note.author.as_str(), note.comments.len()))
            .collect();
        assert_eq!(told, [("小美", 0), ("阿明", 0), ("小美", 2), ("Bob", 1)]);
    }
}

#[test]
fn in_front_no_comment_is_opened_and_the_note_comes_again() {
    let mut shelf = MadeShelf {
        notes: made_notes(),
        ..MadeShelf::default()
    };
    let (found, marks, _) = read(&mut shelf, "", 100);
    assert_eq!(notes(&found).len(), 4);
    assert!(!shelf.notes[2].commented && !gone_through(&found));
    shelf.behind = true;
    let (found, ..) = read(&mut shelf, &marks, 100);
    assert_eq!(notes(&found).len(), 1);
    assert_eq!(notes(&found)[0].comments.len(), 2);
}

#[test]
fn a_chat_without_albums_and_notes_is_done() {
    let mut empty = MadeShelf::default();
    assert!(gone_through(&read(&mut empty, "", 10).0));
    let mut none = MadeShelf {
        none: true,
        ..MadeShelf::default()
    };
    assert!(gone_through(&read(&mut none, "", 10).0));
}
