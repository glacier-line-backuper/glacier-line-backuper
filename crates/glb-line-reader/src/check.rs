//! The picture of the screen laid against what the app tells.
//!
//! LINE tells a screen reader what each row of a chat says. The same rows are on the screen as
//! pixels, and a reader of text can be shown those. Where both say the same, the row is as
//! sure as it gets; where they differ, one of them is wrong, and the chat says so for that
//! message. Nothing a row says is kept here: only how much of it the picture showed too.

use crate::line::Line;
use crate::line::parse::{self, Item};
use crate::ocr::{Agreement, Recognizer, TextLine, in_common, measure};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::Result;
use std::collections::HashMap;

/// How often a row the picture showed little of is looked at.
const TRIES: u8 = 3;

/// What LINE writes in place of something that is not text. Such a row is drawn as a picture,
/// so a reader of text finds nothing of it on the screen.
const NOT_TEXT: [&str; 20] = [
    "照片",
    "圖片",
    "影片",
    "貼圖",
    "檔案",
    "語音訊息",
    "相簿",
    "記事本",
    "位置訊息",
    "聯絡資訊",
    "通話",
    "Photo",
    "Video",
    "Sticker",
    "File",
    "Album",
    "Note",
    "Location",
    "写真",
    "スタンプ",
];

pub struct Check {
    recognizer: Box<dyn Recognizer>,
    /// For each message looked at, by its minute and text: how many characters the app told
    /// and how many of them the picture gave.
    rows: HashMap<(String, String), (usize, usize)>,
    /// The rows looked at already, by a mark of what they say.
    /// With how often: a row the picture showed little of is looked at again while it is in
    /// view (the list may still have been moving), up to [`TRIES`] times.
    looked: HashMap<u64, (u8, bool)>,
}

fn mark_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// What a row says.
fn told_by(row: &Node) -> Option<&str> {
    row.walk()
        .into_iter()
        .find(|node| node.role == Role::Text && !node.text().is_empty())
        .map(|node| node.text())
}

/// The characters of a text that a reader of text can be asked for: no spaces.
fn plain(text: &str) -> Vec<char> {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

impl Check {
    pub fn new(recognizer: Box<dyn Recognizer>) -> Self {
        Self {
            recognizer,
            rows: HashMap::new(),
            looked: HashMap::new(),
        }
    }

    /// Summed up over the messages looked at, each by its best look.
    pub fn agreement(&self) -> Agreement {
        let mut sum = Agreement::default();
        for (told, found) in self.rows.values() {
            sum.texts += 1;
            sum.exact += usize::from(found == told);
            sum.characters += told;
            sum.found += found;
            sum.read += found;
        }
        sum
    }

    /// How many rows were laid against the picture.
    pub fn rows(&self) -> usize {
        self.looked.len()
    }

    /// Lay the rows that are in view as a whole, and were not looked at before, against a
    /// picture of the list. The picture is only taken if there is such a row.
    pub fn look(&mut self, screen: &mut dyn Screen, rows: &[Node], list: Frame) -> Result<()> {
        let fresh: Vec<(&Node, &str)> = rows
            .iter()
            .filter(|row| row.frame.y >= list.y && row.frame.bottom() <= list.bottom())
            .filter_map(|row| Some((row, told_by(row)?)))
            .filter(|(_, told)| {
                !self
                    .looked
                    .get(&mark_of(told))
                    .is_some_and(|(tries, good)| *good || *tries >= TRIES)
            })
            .collect();
        if fresh.is_empty() {
            return Ok(());
        }
        let Some(picture) = screen.picture(list)? else {
            return Ok(());
        };
        // The list may have moved since it was read: then other rows stand there by now.
        if let (Some(first), Some(now)) = (rows.first(), screen.first_row(list))
            && (first.frame.y - now).abs() > 1.0
        {
            return Ok(());
        }
        // Where the words are, in the units the rows are told in.
        let words: Vec<TextLine> = self
            .recognizer
            .words(&picture.png)?
            .into_iter()
            .map(|word| TextLine {
                text: word.text,
                frame: Frame {
                    x: picture.left + word.frame.x / picture.scale,
                    y: picture.top + word.frame.y / picture.scale,
                    width: word.frame.width / picture.scale,
                    height: word.frame.height / picture.scale,
                },
            })
            .collect();
        for (row, told) in fresh {
            let tries = self.looked.entry(mark_of(told)).or_insert((0, true));
            tries.0 += 1;
            let Item::Message { text, time, .. } = parse::parse_row(told, &[]) else {
                continue;
            };
            // (LINE for Windows tells a photo by its name in brackets.)
            let word = text
                .split_once(", ")
                .map_or(text.as_str(), |(word, _)| word)
                .trim_matches(['[', ']']);
            if text == parse::MEDIA_PLACEHOLDER || NOT_TEXT.contains(&word) {
                continue;
            }
            let inside: Vec<&TextLine> = words
                .iter()
                .filter(|word| {
                    let middle = word.frame.y + word.frame.height / 2.0;
                    middle >= row.frame.y && middle <= row.frame.bottom()
                })
                .collect();
            let read = crate::ocr::written(inside);
            // Of the message itself: its text is what the chat keeps.
            let (said, shown) = (plain(&text), plain(&read));
            let found = in_common(&said, &shown);
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                // counts only: no word of the chat
                eprintln!(
                    "check: told {} read {} common {} row {:.0}x{:.0} at {:.0} of {:.0}..{:.0}",
                    said.len(),
                    shown.len(),
                    found,
                    row.frame.width,
                    row.frame.height,
                    row.frame.y,
                    list.y,
                    list.bottom()
                );
            }
            let entry = self
                .rows
                .entry((time.format("%H:%M").to_string(), text))
                .or_insert((0, 0));
            // The best of the looks at a row stands. (Messages that say the same in the same
            // minute share their mark.)
            let of = measure(said.len(), shown.len(), found);
            if entry.0 == 0 || found * entry.0 > entry.1 * of {
                *entry = (of, found);
            }
            if let Some(tries) = self.looked.get_mut(&mark_of(told)) {
                tries.1 = found * 100 >= of * 80;
            }
        }
        Ok(())
    }

    /// Write into each line how much of it the picture showed.
    pub fn mark(&self, lines: &mut [Line]) {
        for line in lines {
            if let Some(time) = &line.time
                && let Some((told, found)) = self.rows.get(&(time.clone(), line.text.clone()))
                && *told > 0
            {
                line.seen = Some((found * 100 / told).min(100) as u8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Picture;

    const LIST: Frame = Frame {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 600.0,
    };

    /// Shows one text at the height of the first row.
    struct Shows(&'static str);

    impl Recognizer for Shows {
        fn lines(&mut self, _png: &[u8]) -> Result<Vec<TextLine>> {
            Ok(vec![TextLine {
                text: self.0.to_string(),
                frame: Frame {
                    y: 110.0,
                    height: 20.0,
                    ..LIST
                },
            }])
        }
        fn describe(&self) -> String {
            String::new()
        }
    }

    /// A list whose first row stands here by now.
    struct List(f64);

    impl Screen for List {
        fn read(&mut self) -> Result<Node> {
            anyhow::bail!("not asked for")
        }
        fn rows_in_view(&mut self, _list: Frame) -> Result<Vec<Node>> {
            Ok(Vec::new())
        }
        fn press(&mut self, _handle: usize) -> Result<()> {
            Ok(())
        }
        fn scroll(&mut self, _list: Frame, _distance: f64) -> Result<bool> {
            Ok(false)
        }
        fn first_row(&mut self, _list: Frame) -> Option<f64> {
            Some(self.0)
        }
        fn picture(&mut self, _part: Frame) -> Result<Option<Picture>> {
            Ok(Some(Picture {
                png: Vec::new(),
                left: 0.0,
                top: 0.0,
                scale: 1.0,
            }))
        }
        fn describe(&self) -> String {
            String::new()
        }
    }

    fn row(text: &str) -> Node {
        Node {
            role: Role::Text,
            native_role: String::new(),
            label: text.to_string(),
            value: String::new(),
            frame: Frame {
                y: 100.0,
                height: 40.0,
                ..LIST
            },
            handle: 0,
            children: Vec::new(),
        }
    }

    #[test]
    fn a_list_that_moved_and_a_photo_are_not_laid_against_the_picture() {
        let text = "Alice, hello there, 上午 9:10";
        let mut check = Check::new(Box::new(Shows("something else")));
        // The list went on by half a row since: that picture says nothing about the row.
        check.look(&mut List(120.0), &[row(text)], LIST).unwrap();
        assert!(check.rows.is_empty() && check.looked.is_empty());
        check.look(&mut List(100.0), &[row(text)], LIST).unwrap();
        assert_eq!(check.rows.len(), 1);
        // LINE for Windows tells a photo by a name that stands nowhere on the screen.
        let mut check = Check::new(Box::new(Shows("something else")));
        check
            .look(&mut List(100.0), &[row("Alice, [照片], 上午 9:10")], LIST)
            .unwrap();
        assert!(check.rows.is_empty());
    }
}
