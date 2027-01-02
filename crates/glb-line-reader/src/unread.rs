//! The mark of unread messages in a row of the list of chats, seen in a picture of it. LINE's
//! elements tell of it as well. That is not enough: when LINE names its parts anew the mark is
//! overlooked without any error, and a chat that is opened then is marked as read.

use std::collections::BTreeMap;

use crate::ui::Frame;
use crate::vlm::Picture;

/// How far apart the red, green and blue of a dot are at least where it is coloured. The time,
/// the pin and whatever else LINE draws beside the mark are grey.
const COLOURED: u8 = 60;
/// The part of a row the mark is in: at its right end, below the time.
const FROM_LEFT: f64 = 0.87;
const FROM_TOP: f64 = 0.40;
/// How much there is of it at least, by the height of the row squared. (It was about 0.05 on a
/// phone and on a Mac.)
const LEAST: f64 = 0.01;

/// How far a dot is from the ground at least to be something drawn upon it.
const DRAWN: u8 = 24;
/// How little is nothing, measured as `LEAST`.
const NOTHING: f64 = 0.002;

/// Whether the mark is drawn in a row, whose place is told in dots of the picture: `Some(false)`
/// only where nothing at all is drawn there. `None` where that cannot be told: there is
/// something grey, which may be the mark of a muted chat or a pin, or something else of colour
/// lies over that end of the row, as a round button of LINE does at the lower end of the list.
pub(crate) fn drawn(picture: &Picture, row: Frame) -> Option<bool> {
    let (wide, high) = (picture.width as usize, picture.height as usize);
    let within = |at: f64, most: usize| (at.round().max(0.0) as usize).min(most);
    let (left, right) = (
        within(row.x + row.width * FROM_LEFT, wide),
        within(row.x + row.width, wide),
    );
    let (top, bottom) = (
        within(row.y + row.height * FROM_TOP, high),
        within(row.bottom(), high),
    );
    if left >= right || top >= bottom {
        return None;
    }
    let (across, down) = (right - left, bottom - top);
    let dots: Vec<[u8; 3]> = (0..across * down)
        .map(|at| ((top + at / across) * wide + left + at % across) * 3)
        .map_while(|at| picture.pixels.get(at..at + 3)?.try_into().ok())
        .collect();
    if dots.len() < across * down {
        return None;
    }
    let mut often: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for dot in &dots {
        *often.entry(*dot).or_default() += 1;
    }
    let ground = often.into_iter().max_by_key(|(_, times)| *times)?.0;
    let drawn = |dot: &&[u8; 3]| (0..3).any(|i| dot[i].abs_diff(ground[i]) > DRAWN);
    let size = |dots: usize| dots as f64 / (row.height * row.height);
    if size(dots.iter().filter(drawn).count()) < NOTHING {
        return Some(false);
    }
    let coloured = |dot: &[u8; 3]| {
        dot.iter().max()
            > dot
                .iter()
                .min()
                .map(|l| l.saturating_add(COLOURED))
                .as_ref()
    };
    let mut open: Vec<bool> = dots.iter().map(coloured).collect();
    for from in 0..open.len() {
        if !std::mem::take(&mut open[from]) {
            continue;
        }
        // All that hangs together with it.
        let (mut dots, mut first, mut last) = (0usize, down, 0);
        let mut next = vec![from];
        while let Some(at) = next.pop() {
            let (x, y) = (at % across, at / across);
            (dots, first, last) = (dots + 1, first.min(y), last.max(y));
            let around = [
                (x > 0).then(|| at - 1),
                (x + 1 < across).then_some(at + 1),
                (y > 0).then(|| at - across),
                (y + 1 < down).then_some(at + across),
            ];
            for at in around.into_iter().flatten() {
                if std::mem::take(&mut open[at]) {
                    next.push(at);
                }
            }
        }
        // (What goes on above or below is no mark but something that lies over the row.)
        if size(dots) >= LEAST && first > 0 && last + 1 < down {
            return Some(true);
        }
    }
    None
}

/// The same for a picture of nothing but the row.
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn drawn_in(row: &crate::ui::Picture) -> Option<bool> {
    let picture = Picture::decode(&row.png).ok()?;
    let all = Frame {
        x: 0.0,
        y: 0.0,
        width: f64::from(picture.width),
        height: f64::from(picture.height),
    };
    drawn(&picture, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: [u8; 3] = [68, 172, 84];
    const GREY: [u8; 3] = [140, 145, 140];

    /// A list of rows 200 wide and 72 high on a dark ground.
    struct List(Picture);

    impl List {
        fn new(rows: u32) -> Self {
            let (width, height) = (200, rows * 72);
            let pixels = vec![40; (width * height * 3) as usize];
            List(Picture {
                width,
                height,
                pixels,
            })
        }

        fn fill(&mut self, x: usize, y: usize, width: usize, height: usize, with: [u8; 3]) {
            for at in (y..y + height).flat_map(|y| (x..x + width).map(move |x| (y * 200 + x) * 3)) {
                if let Some(dot) = self.0.pixels.get_mut(at..at + 3) {
                    dot.copy_from_slice(&with);
                }
            }
        }

        fn told(&self, row: usize) -> Option<bool> {
            let row = Frame {
                x: 0.0,
                y: row as f64 * 72.0,
                width: 200.0,
                height: 72.0,
            };
            drawn(&self.0, row)
        }
    }

    #[test]
    fn a_mark_of_unread_messages_is_seen_in_the_picture_of_a_row() {
        let mut list = List::new(3);
        // In every row a time, the coloured picture of the chat, a coloured sign in the
        // last message; the mark in the second.
        for y in [0, 72, 144] {
            list.fill(178, y + 10, 16, 8, GREY);
            list.fill(6, y + 8, 50, 54, [200, 40, 40]);
            list.fill(160, y + 40, 12, 12, [250, 200, 40]);
        }
        list.fill(178, 72 + 38, 16, 18, GREEN);
        assert_eq!(
            [0, 1, 2].map(|row| list.told(row)),
            [Some(false), Some(true), Some(false)]
        );
        // A grey one may be that of a muted chat, or a pin: neither is taken for nothing. Nor
        // is a little of a colour taken for a mark.
        list.fill(180, 38, 12, 16, GREY);
        list.fill(185, 144 + 40, 4, 4, GREEN);
        assert_eq!([0, 2].map(|row| list.told(row)), [None; 2]);
        // Outside the picture there is nothing to be told.
        assert_eq!(list.told(3), None);
    }

    #[test]
    fn a_button_over_the_list_is_no_mark() {
        let mut list = List::new(3);
        // It lies over the end of the second row and a little of the first. In the third it ends
        // above the place of the mark.
        list.fill(150, 66, 44, 90, GREEN);
        assert_eq!(
            [0, 1, 2].map(|row| list.told(row)),
            [None, None, Some(false)]
        );
        // A mark that is to be seen beside it is one.
        list.fill(196, 30, 3, 30, GREEN);
        assert_eq!(list.told(0), Some(true));
    }
}
