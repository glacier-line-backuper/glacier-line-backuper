//! Giving a chat of LINE for Windows a background of one colour through LINE's own window,
//! and telling what kind a chat is: what is looked for in what the window tells of itself,
//! and in pictures of it. What presses, clicks and takes the pictures is in
//! `crate::windows`; nothing here touches a window.
//!
//! The way through LINE's window, as it was seen on LINE for Windows in Chinese (Taiwan),
//! dark theme, drawn at 100 %: the rightmost button of the chat's header opens a menu; its
//! item [`BACKGROUND`] opens a small window with the tabs colour / illustration / picture;
//! on the colour tab eight colours stand in two rows of four; a colour pressed is the
//! chat's background at once, and LINE draws a green frame around it.

use crate::sight::{Desk, Rect};
use crate::ui::{Frame, Node, Role};
use crate::vlm::Picture;

pub type Colour = [u8; 3];

/// The item of a chat's menu that opens the settings of its background, as LINE words it.
/// Only the first was seen on a real LINE; the others are how LINE is taken to word it in
/// English and Japanese. A wording that is missing is added here.
pub const BACKGROUND: &[&str] = &["背景設定", "Background settings", "背景デザイン"];
/// The item of a chat's menu that opens its settings, where the menu itself has none for
/// the background (a group, an OpenChat).
pub const CHAT_SETTINGS: &[&str] = &["設定", "Settings"];
/// The tab with the colours, in the window of the background.
pub const COLOURS: &[&str] = &["顏色", "Color", "Colour", "カラー"];
/// The button that closes the window of the background.
pub const CLOSE: &[&str] = &["關閉視窗", "Close window", "Close", "閉じる"];
/// The tab of the chat list that shows every chat.
pub const ALL: &[&str] = &["全部", "All", "すべて"];
/// The tabs of the chat list that show the chats of one kind.
pub const TABS: [(ChatKind, &[&str]); 4] = [
    (ChatKind::Friend, &["好友", "Friends", "友だち"]),
    (ChatKind::Group, &["群組", "Groups", "グループ"]),
    (
        ChatKind::Community,
        &["社群", "OpenChat", "オープンチャット"],
    ),
    (
        ChatKind::Official,
        &["官方帳號", "Official accounts", "公式アカウント"],
    ),
];

pub const NOTHING_CHANGED: &str = "nothing was changed";

/// What became of giving a chat a background of one colour.
#[derive(Debug, Clone, Copy)]
pub struct Plain {
    /// Which of the colours LINE offers, counted from 1.
    pub nth: usize,
    /// The colour as LINE shows it among those it offers.
    pub colour: Colour,
    /// Whether the chat had that colour already, so that nothing was pressed.
    pub had_it: bool,
}

/// The colours LINE offers, in the order it shows them: the first row, then the second.
/// The chat is then drawn in a shade close to the one chosen, not in it to the dot.
pub const OFFERED: [Colour; 8] = [
    [0xff, 0xff, 0xff],
    [0xf6, 0xd2, 0xe2],
    [0xff, 0xd6, 0xd6],
    [0xff, 0xe5, 0xca],
    [0xd8, 0xe2, 0xf1],
    [0xb1, 0xd6, 0xdc],
    [0xaa, 0xbb, 0xe6],
    [0x25, 0x29, 0x33],
];

/// The green LINE frames the chosen colour with.
const CHOSEN: Colour = [0x06, 0xc7, 0x55];

/// Which of the eight colours a chat is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swatch {
    /// The one that suits LINE's theme: the dark one in the dark theme, a light one else.
    Fitting,
    /// Counted from 1, the first row from the left, then the second.
    Nth(usize),
}

impl std::str::FromStr for Swatch {
    type Err = anyhow::Error;

    fn from_str(written: &str) -> anyhow::Result<Self> {
        match written.trim() {
            "" | "auto" => Ok(Self::Fitting),
            number => match number.parse::<usize>() {
                Ok(nth) if (1..=8).contains(&nth) => Ok(Self::Nth(nth)),
                _ => anyhow::bail!(
                    "a colour for the background is `auto` or a number from 1 to 8 (the \
                     colours LINE offers, the first row from the left, then the second), not \
                     `{written}`"
                ),
            },
        }
    }
}

impl Swatch {
    /// Which of the eight, counted from 0.
    pub fn at(self, dark: bool) -> usize {
        match self {
            Self::Fitting if dark => 7,
            Self::Fitting => 4,
            Self::Nth(nth) => nth.clamp(1, 8) - 1,
        }
    }
}

/// What kind a chat is, as LINE sorts its chats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    Friend,
    Group,
    /// An OpenChat.
    Community,
    /// An official account.
    Official,
}

impl ChatKind {
    pub fn name(self, chinese: bool) -> &'static str {
        match (self, chinese) {
            (Self::Friend, true) => "好友",
            (Self::Group, true) => "群組",
            (Self::Community, true) => "社群",
            (Self::Official, true) => "官方帳號",
            (Self::Friend, false) => "friend",
            (Self::Group, false) => "group",
            (Self::Community, false) => "community (OpenChat)",
            (Self::Official, false) => "official account",
        }
    }
}

fn is(label: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| label.trim().eq_ignore_ascii_case(name))
}

/// The tabs over the chat list that sort the chats by kind, as the window tells them: of
/// each what it shows (`None`: every chat) and what to press. Empty where LINE shows none.
pub fn tabs(root: &Node) -> Vec<(Option<ChatKind>, usize)> {
    let all = root.walk();
    let within: Vec<&Node> = match all.iter().find(|n| n.native_role == "TabBar") {
        Some(bar) => bar.walk(),
        // LINE for Mac tells of no bar: the tabs stand in one row with the one for every
        // chat. (A button at the window's left edge is called like one of them.)
        None => {
            let Some(every) = all
                .iter()
                .find(|n| n.native_role == "AXRadioButton" && is(&n.label, ALL))
            else {
                return Vec::new();
            };
            let row = every.frame.y;
            all.iter()
                .copied()
                .filter(|n| n.native_role == "AXRadioButton" && (n.frame.y - row).abs() < 2.0)
                .collect()
        }
    };
    within
        .into_iter()
        .filter(|n| n.role == Role::Button)
        .filter_map(|n| {
            if is(&n.label, ALL) {
                return Some((None, n.handle));
            }
            let (kind, _) = TABS.iter().find(|(_, names)| is(&n.label, names))?;
            Some((Some(*kind), n.handle))
        })
        .collect()
}

/// Whether a row of the chat list is the chat of this title: the row tells the title first,
/// then how many are in it, what was said last and when.
pub fn is_row_of(row: &str, title: &str) -> bool {
    let title = title.trim();
    !title.is_empty()
        && row
            .trim()
            .strip_prefix(title)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(','))
}

/// The title a row of the chat list tells first.
pub fn title_of_row(row: &str) -> &str {
    row.split(", ").next().unwrap_or(row).trim()
}

/// The button of the chat's header that opens its menu: the rightmost small button right
/// over the list of messages, at the right end of the header. The buttons of the window
/// itself (to close it, to make it small) stand higher and are never taken.
pub fn menu_button(root: &Node, messages: Frame, scale: f64) -> Option<&Node> {
    let right = messages.x + messages.width;
    // An announcement kept at the top of a chat lies between the header and the list of
    // messages, so the header is looked for further up than its own height: of the rows of
    // small buttons over the list, the nearest to it is the header's.
    let small: Vec<&Node> = root
        .walk()
        .into_iter()
        .filter(|n| {
            n.role == Role::Button
                && n.frame.bottom() <= messages.y + 1.0
                && n.frame.y >= messages.y - 120.0 * scale
                // Never the buttons of the window itself (to close it, to make it small).
                && n.frame.y >= root.frame.y + 45.0 * scale
                && n.frame.x >= messages.x
                && n.frame.x + n.frame.width <= right
                && n.frame.width <= 40.0 * scale
                && n.frame.height <= 40.0 * scale
                && n.frame.width >= 4.0
        })
        .collect();
    // The header has several small buttons in a row; an announcement has one (to unfold it).
    let in_row = |y: f64| {
        small
            .iter()
            .filter(|n| (n.frame.y - y).abs() <= 8.0 * scale)
            .count()
    };
    let lowest = |rows: &dyn Fn(f64) -> bool| {
        small
            .iter()
            .map(|n| n.frame.y)
            .filter(|y| rows(*y))
            .fold(f64::MIN, f64::max)
    };
    let mut row = lowest(&|y| in_row(y) >= 2);
    if row == f64::MIN {
        row = lowest(&|y| messages.y - y <= 60.0 * scale);
    }
    small
        .iter()
        .copied()
        .filter(|n| (n.frame.y - row).abs() <= 8.0 * scale)
        .max_by(|a, b| a.frame.x.total_cmp(&b.frame.x))
        .filter(|n| right - (n.frame.x + n.frame.width) <= 60.0 * scale)
}

/// The one button of a window that LINE calls by one of these names.
pub fn named<'a>(window: &'a Node, names: &[&str]) -> Option<&'a Node> {
    let mut found = window
        .walk()
        .into_iter()
        .filter(|n| n.role == Role::Button && is(&n.label, names));
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// The eight colours of the window of the background, as buttons: nameless, all of one
/// size, higher than wide, in two rows of four. In the order of [`OFFERED`]. `None` unless
/// exactly that is there.
pub fn swatch_buttons(window: &Node) -> Option<Vec<&Node>> {
    let mut buttons: Vec<&Node> = window
        .walk()
        .into_iter()
        .filter(|n| {
            n.role == Role::Button
                && n.label.trim().is_empty()
                && n.frame.width >= 30.0
                && n.frame.height > n.frame.width
        })
        .collect();
    if buttons.len() != 8 {
        return None;
    }
    buttons.sort_by(|a, b| {
        (a.frame.y, a.frame.x)
            .partial_cmp(&(b.frame.y, b.frame.x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let first = buttons[0].frame;
    let same = |a: f64, b: f64| (a - b).abs() <= 2.0;
    let fits = buttons.iter().enumerate().all(|(at, button)| {
        let (row, column) = (at / 4, at % 4);
        same(button.frame.width, first.width)
            && same(button.frame.height, first.height)
            && same(button.frame.y, buttons[row * 4].frame.y)
            && same(button.frame.x, buttons[column].frame.x)
    });
    let apart = buttons[4].frame.y >= first.bottom() - 2.0
        && (1..4).all(|at| buttons[at].frame.x >= buttons[at - 1].frame.x + first.width - 2.0);
    (fits && apart).then_some(buttons)
}

fn pixel(picture: &Picture, x: usize, y: usize) -> Colour {
    let at = (y * picture.width as usize + x) * 3;
    [
        picture.pixels[at],
        picture.pixels[at + 1],
        picture.pixels[at + 2],
    ]
}

fn near(a: Colour, b: Colour, by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
}

fn within(picture: &Picture, part: Rect) -> Rect {
    let (w, h) = (picture.width as usize, picture.height as usize);
    Rect {
        x0: part.x0.min(w),
        y0: part.y0.min(h),
        x1: part.x1.min(w),
        y1: part.y1.min(h),
    }
}

/// The commonest colour of a part of a picture, to within four, and how much of the part
/// is of it.
pub fn commonest(picture: &Picture, part: Rect) -> (Colour, f64) {
    let part = within(picture, part);
    let mut counts = std::collections::HashMap::<[u8; 3], usize>::new();
    for y in part.y0..part.y1 {
        for x in part.x0..part.x1 {
            *counts
                .entry(pixel(picture, x, y).map(|c| c & 0xfc))
                .or_default() += 1;
        }
    }
    let all = (part.width() * part.height()).max(1);
    counts
        .into_iter()
        .max_by_key(|(colour, seen)| (*seen, *colour))
        .map_or(([0; 3], 0.0), |(colour, seen)| {
            (colour.map(|c| c | 2), seen as f64 / all as f64)
        })
}

/// The stretches of true in a row of flags; stretches no further apart than `gap` are one.
fn runs(flags: impl Iterator<Item = bool>, gap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (at, flag) in flags.enumerate() {
        if !flag {
            continue;
        }
        match out.last_mut() {
            Some(last) if at <= last.1 + gap => last.1 = at + 1,
            _ => out.push((at, at + 1)),
        }
    }
    out
}

/// Whether LINE's window is in its dark theme: by the colour of LINE's own parts, at the
/// foot of the window.
pub fn dark(window: &Picture) -> bool {
    let (w, h) = (window.width as usize, window.height as usize);
    let (own, _) = commonest(
        window,
        Rect {
            x0: w / 2,
            y0: h.saturating_sub(30),
            x1: w,
            y1: h.saturating_sub(4),
        },
    );
    own.iter().map(|c| usize::from(*c)).sum::<usize>() < 3 * 128
}

/// Where to click in a picture of LINE's window to open the menu of the chat it shows: the
/// middle of the rightmost small drawing in the header of the chat. The drawings there stand
/// side by side with room between them, and a click between two does nothing.
pub fn menu_spot(window: &Picture, desk: &Desk, scale: f64) -> Option<(usize, usize)> {
    let px = |length: f64| (length * scale).round() as usize;
    let w = window.width as usize;
    let band = within(
        window,
        Rect {
            x0: desk.left + px(4.0),
            y0: desk.line + px(14.0),
            x1: w.saturating_sub(px(4.0)),
            y1: desk.line + px(58.0),
        },
    );
    if band.width() < px(100.0) || band.height() < px(20.0) {
        return None;
    }
    let (ground, _) = commonest(window, band);
    let inked = |x: usize, y: usize| !near(pixel(window, x, y), ground, 28);
    let columns = runs(
        (band.x0..band.x1).map(|x| (band.y0..band.y1).filter(|y| inked(x, *y)).count() >= 2),
        px(3.0),
    );
    let (from, to) = columns.last().copied()?;
    let (from, to) = (band.x0 + from, band.x0 + to);
    if to - from > px(30.0) || band.x1 - to > px(50.0) {
        return None;
    }
    let rows: Vec<usize> = (band.y0..band.y1)
        .filter(|y| (from..to).any(|x| inked(x, *y)))
        .collect();
    let (top, bottom) = (*rows.first()?, *rows.last()?);
    if bottom - top > px(30.0) || bottom - top < px(6.0) {
        return None;
    }
    Some(((from + to) / 2, (top + bottom) / 2))
}

/// What is written in a part of a picture on a ground of one colour: a box around each
/// stretch of writing, row by row. Writing further apart in a row than the row is high is
/// two stretches (the words of tabs side by side).
pub fn written(picture: &Picture, part: Rect) -> Vec<Rect> {
    let part = within(picture, part);
    let (ground, _) = commonest(picture, part);
    let inked = |x: usize, y: usize| !near(pixel(picture, x, y), ground, 40);
    let mut found = Vec::new();
    for (top, bottom) in runs(
        (part.y0..part.y1).map(|y| (part.x0..part.x1).any(|x| inked(x, y))),
        2,
    ) {
        let (top, bottom) = (part.y0 + top, part.y0 + bottom);
        let high = bottom - top;
        if !(7..=60).contains(&high) {
            continue;
        }
        for (left, right) in runs(
            (part.x0..part.x1).map(|x| (top..bottom).any(|y| inked(x, y))),
            high,
        ) {
            if right - left >= 6 {
                found.push(Rect {
                    x0: part.x0 + left,
                    y0: top,
                    x1: part.x0 + right,
                    y1: bottom,
                });
            }
        }
    }
    found
}

/// Whether what was read at a place is one of these names: the same once what is no letter
/// is left out, or the name with a little more around it.
pub fn reads_as(read: &str, names: &[&str]) -> bool {
    let bare = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let read = bare(read);
    names.iter().any(|name| {
        let name = bare(name);
        read == name || (read.contains(&name) && read.chars().count() <= name.chars().count() + 2)
    })
}

/// The eight colours in a picture of the window of the background: fields of one colour,
/// at least forty dots wide and high, in two rows of four. In the order of [`OFFERED`].
/// A colour like the window's own ground shows as no field (white on white); where it
/// stands is told by the others. `None` unless six fields or more stand as such a grid
/// and nothing else does.
pub fn swatches_in(picture: &Picture) -> Option<[Rect; 8]> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (ground, _) = commonest(
        picture,
        Rect {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
        },
    );
    // Fields that are being followed down the rows: where, of what colour, until which row.
    let mut open: Vec<(Rect, Colour)> = Vec::new();
    let mut fields: Vec<Rect> = Vec::new();
    for y in 0..h {
        let mut x = 0;
        let mut row: Vec<(usize, usize, Colour)> = Vec::new();
        while x < w {
            let colour = pixel(picture, x, y);
            let mut end = x + 1;
            while end < w && near(pixel(picture, end, y), colour, 3) {
                end += 1;
            }
            if end - x >= 40 && !near(colour, ground, 6) {
                row.push((x, end, colour));
            }
            x = end;
        }
        let mut still: Vec<(Rect, Colour)> = Vec::new();
        for (field, colour) in open.drain(..) {
            let goes_on = row.iter().any(|(x0, x1, c)| {
                x0.abs_diff(field.x0) <= 1 && x1.abs_diff(field.x1) <= 1 && near(*c, colour, 3)
            });
            if goes_on {
                still.push((Rect { y1: y + 1, ..field }, colour));
            } else if field.height() >= 40 {
                fields.push(field);
            }
        }
        for (x0, x1, colour) in row {
            let known = still
                .iter()
                .any(|(field, c)| x0.abs_diff(field.x0) <= 1 && near(*c, colour, 3));
            if !known {
                still.push((
                    Rect {
                        x0,
                        y0: y,
                        x1,
                        y1: y + 1,
                    },
                    colour,
                ));
            }
        }
        open = still;
    }
    fields.extend(
        open.into_iter()
            .map(|(field, _)| field)
            .filter(|field| field.height() >= 40),
    );
    if !(6..=8).contains(&fields.len()) {
        return None;
    }
    let clusters = |mut values: Vec<usize>| -> Vec<usize> {
        values.sort_unstable();
        let mut out: Vec<usize> = Vec::new();
        for value in values {
            if out.last().is_none_or(|last| value > last + 4) {
                out.push(value);
            }
        }
        out
    };
    let lefts = clusters(fields.iter().map(|f| f.x0).collect());
    let tops = clusters(fields.iter().map(|f| f.y0).collect());
    if lefts.len() != 4 || tops.len() != 2 {
        return None;
    }
    let mut wide: Vec<usize> = fields.iter().map(Rect::width).collect();
    let mut high: Vec<usize> = fields.iter().map(Rect::height).collect();
    wide.sort_unstable();
    high.sort_unstable();
    let (wide, high) = (wide[wide.len() / 2], high[high.len() / 2]);
    // All of one size, side by side without lying over each other, evenly apart.
    let alike = fields
        .iter()
        .all(|f| f.width().abs_diff(wide) <= 6 && f.height().abs_diff(high) <= 6);
    let steps: Vec<usize> = lefts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let even = steps
        .iter()
        .all(|step| step.abs_diff(steps[0]) <= 3 && *step >= wide);
    if !alike || !even || tops[1] < tops[0] + high {
        return None;
    }
    let mut grid = [Rect {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    }; 8];
    for (at, place) in grid.iter_mut().enumerate() {
        let (x0, y0) = (lefts[at % 4], tops[at / 4]);
        *place = Rect {
            x0,
            y0,
            x1: x0 + wide,
            y1: y0 + high,
        };
    }
    Some(grid)
}

/// Whether LINE drew its green frame around a field of a picture: the colour is chosen.
pub fn framed(picture: &Picture, at: Rect) -> bool {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let outer = Rect {
        x0: at.x0.saturating_sub(6),
        y0: at.y0.saturating_sub(6),
        x1: (at.x1 + 6).min(w),
        y1: (at.y1 + 6).min(h),
    };
    let inner = Rect {
        x0: at.x0 + 5,
        y0: at.y0 + 5,
        x1: at.x1.saturating_sub(5),
        y1: at.y1.saturating_sub(5),
    };
    let mut green = 0;
    for y in outer.y0..outer.y1 {
        for x in outer.x0..outer.x1 {
            let inside = x >= inner.x0 && x < inner.x1 && y >= inner.y0 && y < inner.y1;
            if !inside && near(pixel(picture, x, y), CHOSEN, 40) {
                green += 1;
            }
        }
    }
    // A frame one dot wide all around, at the least.
    green >= (at.width() + at.height()) * 2 * 9 / 10
}

/// The colour a field of a picture is filled with.
pub fn colour_in(picture: &Picture, at: Rect) -> Colour {
    let inner = Rect {
        x0: at.x0 + 8,
        y0: at.y0 + 8,
        x1: at.x1.saturating_sub(8),
        y1: at.y1.saturating_sub(8),
    };
    commonest(picture, inner).0
}

/// Where to click in a picture of the window of the background to close it: the middle of
/// what is drawn in its top right corner.
pub fn cross(picture: &Picture, scale: f64) -> Option<(usize, usize)> {
    let px = |length: f64| (length * scale).round() as usize;
    let w = picture.width as usize;
    let corner = within(
        picture,
        Rect {
            x0: w.saturating_sub(px(48.0)),
            y0: px(4.0),
            x1: w.saturating_sub(px(4.0)),
            y1: px(48.0),
        },
    );
    let (ground, _) = commonest(picture, corner);
    let mut drawn = (usize::MAX, usize::MAX, 0, 0, 0usize);
    for y in corner.y0..corner.y1 {
        for x in corner.x0..corner.x1 {
            if !near(pixel(picture, x, y), ground, 40) {
                drawn = (
                    drawn.0.min(x),
                    drawn.1.min(y),
                    drawn.2.max(x),
                    drawn.3.max(y),
                    drawn.4 + 1,
                );
            }
        }
    }
    let (x0, y0, x1, y1, dots) = drawn;
    (dots >= 8 && x1 - x0 <= px(30.0) && y1 - y0 <= px(30.0))
        .then(|| ((x0 + x1) / 2, (y0 + y1) / 2))
}

/// The colour most of the list of a chat is drawn in, in a picture of the chat cut out of
/// the window, and how much of the list is of it.
pub fn ground_of_chat(chat: &Picture, scale: f64) -> (Colour, f64) {
    let px = |length: f64| (length * scale).round() as usize;
    commonest(
        chat,
        Rect {
            x0: 0,
            y0: px(120.0),
            x1: (chat.width as usize).saturating_sub(px(8.0)),
            y1: (chat.height as usize).saturating_sub(px(8.0)),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: Role, class: &str, label: &str, frame: [f64; 4], children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: class.to_string(),
            label: label.to_string(),
            value: String::new(),
            frame: Frame {
                x: frame[0],
                y: frame[1],
                width: frame[2],
                height: frame[3],
            },
            handle: 0,
            children,
        }
    }

    /// Give every element a handle of its own, as a reading of a window does.
    fn numbered(mut root: Node) -> Node {
        fn number(node: &mut Node, next: &mut usize) {
            node.handle = *next;
            *next += 1;
            for child in &mut node.children {
                number(child, next);
            }
        }
        number(&mut root, &mut 0);
        root
    }

    /// LINE's window as it tells itself with a chat open, the texts of the chats left out:
    /// the places and kinds are those of a window 1092 wide and 781 high at (145, 9).
    fn window() -> Node {
        let button =
            |label: &str, frame: [f64; 4]| node(Role::Button, "LcButton", label, frame, vec![]);
        let tab = |label: &str, x: f64, wide: f64| {
            node(
                Role::Other,
                "TabButton",
                "",
                [x, 20.0, wide, 35.0],
                vec![node(
                    Role::Button,
                    "LcCheckBox",
                    label,
                    [x, 24.0, wide, 31.0],
                    vec![],
                )],
            )
        };
        let row = |label: &str, y: f64| {
            node(
                Role::Button,
                "Button",
                label,
                [207.0, y, 302.0, 71.0],
                vec![],
            )
        };
        numbered(node(
            Role::Window,
            "AllInOneWindow",
            "LINE",
            [145.0, 9.0, 1092.0, 781.0],
            vec![
                node(
                    Role::Other,
                    "LcTitleBar",
                    "",
                    [145.0, 9.0, 1092.0, 51.0],
                    vec![
                        button("xxxxx", [1160.0, 19.0, 24.0, 24.0]),
                        button("xxxxx", [1184.0, 19.0, 24.0, 24.0]),
                        button("xxxx", [1208.0, 19.0, 24.0, 24.0]),
                        node(
                            Role::Other,
                            "TabBar",
                            "",
                            [219.0, 20.0, 915.0, 40.0],
                            vec![
                                tab("全部", 219.0, 28.0),
                                tab("好友", 265.0, 28.0),
                                tab("群組", 311.0, 28.0),
                                tab("社群", 357.0, 28.0),
                                tab("官方帳號", 409.0, 54.0),
                                button("", [487.0, 24.0, 20.0, 20.0]),
                            ],
                        ),
                    ],
                ),
                // The rail at the left has a button of the same name as a tab.
                node(
                    Role::Button,
                    "LcCheckBox",
                    "好友",
                    [160.0, 46.0, 32.0, 32.0],
                    vec![],
                ),
                node(
                    Role::List,
                    "LcListView",
                    "",
                    [207.0, 118.0, 302.0, 592.0],
                    vec![
                        row(
                            "字字字, 2,496, 3, 字字字字字, 2026年12月29日, 字字字",
                            118.0,
                        ),
                        row("xxxx xx, 字字字, 2026年12月29日, xxxx xx", 189.0),
                    ],
                ),
                node(
                    Role::Other,
                    "ChatMessagePanel",
                    "",
                    [510.0, 60.0, 727.0, 730.0],
                    vec![
                        button("字字字, 217人", [522.0, 80.0, 202.0, 19.0]),
                        button("xxxx", [724.0, 78.0, 20.0, 24.0]),
                        button("xxxx", [1120.0, 78.0, 24.0, 24.0]),
                        button("xxx", [1179.0, 78.0, 24.0, 24.0]),
                        button("xxxx", [1208.0, 78.0, 16.0, 24.0]),
                        node(
                            Role::List,
                            "LcListView",
                            "",
                            [510.0, 117.0, 727.0, 543.0],
                            vec![],
                        ),
                    ],
                ),
            ],
        ))
    }

    const MESSAGES: Frame = Frame {
        x: 510.0,
        y: 117.0,
        width: 727.0,
        height: 543.0,
    };

    #[test]
    fn the_menu_of_a_chat_is_behind_the_rightmost_button_of_its_header() {
        let root = window();
        let button = menu_button(&root, MESSAGES, 1.0).unwrap();
        assert_eq!((button.frame.x, button.frame.y), (1208.0, 78.0));
        // Not the button over it that closes the window.
        assert_eq!(button.frame.width, 16.0);
    }

    #[test]
    fn an_announcement_under_the_header_does_not_hide_the_menu_button() {
        // As a window of LINE told it (places only): the buttons of the window itself,
        // the header's row, and under it an announcement with one button to unfold it.
        let small = |x: f64, y: f64, width: f64| {
            node(Role::Button, "LcButton", "", [x, y, width, 24.0], vec![])
        };
        let root = node(
            Role::Window,
            "AllInOneWindow",
            "",
            [354.0, 81.0, 1092.0, 781.0],
            vec![
                small(1369.0, 91.0, 24.0),
                small(1417.0, 91.0, 24.0),
                small(1329.0, 150.0, 24.0),
                small(1388.0, 150.0, 24.0),
                small(1417.0, 150.0, 16.0),
                node(
                    Role::Button,
                    "Button",
                    "",
                    [719.0, 189.0, 727.0, 56.0],
                    vec![],
                ),
                small(1410.0, 204.0, 16.0),
            ],
        );
        let messages = Frame {
            x: 719.0,
            y: 245.0,
            width: 727.0,
            height: 495.0,
        };
        let button = menu_button(&root, messages, 1.0).unwrap();
        assert_eq!((button.frame.x, button.frame.y), (1417.0, 150.0));
    }

    #[test]
    fn no_menu_button_is_taken_where_the_header_ends_far_from_the_edge() {
        let mut root = window();
        // The header without its last three buttons: what is left stands in its middle.
        root.children[3].children.drain(2..5);
        assert!(menu_button(&root, MESSAGES, 1.0).is_none());
    }

    #[test]
    fn the_tabs_over_the_chat_list_tell_the_kinds() {
        let root = window();
        let kinds: Vec<Option<ChatKind>> = tabs(&root).into_iter().map(|(kind, _)| kind).collect();
        assert_eq!(
            kinds,
            [
                None,
                Some(ChatKind::Friend),
                Some(ChatKind::Group),
                Some(ChatKind::Community),
                Some(ChatKind::Official)
            ]
        );
        // The button of the same name in the rail at the left is none of them.
        let rail = root.children[1].handle;
        assert!(tabs(&root).iter().all(|(_, handle)| *handle != rail));
    }

    #[test]
    fn a_row_of_the_chat_list_is_told_by_the_title_it_begins_with() {
        assert!(is_row_of(
            "字字字, 2,496, 3, 字字字字字, 2026年12月29日, 字字字",
            "字字字"
        ));
        assert!(is_row_of("xxxx xx", "xxxx xx"));
        assert!(!is_row_of("字字字字, 12, 字", "字字字"));
        assert!(!is_row_of("字字字, 12", ""));
        assert_eq!(title_of_row("xxxx xx, 字字字, 2026年12月29日"), "xxxx xx");
    }

    /// The window of the background as it tells itself: three tabs, the button that closes
    /// it, and the eight colours.
    fn settings(colours: usize) -> Node {
        let mut inside = vec![
            node(
                Role::Button,
                "LcButton",
                "關閉視窗",
                [1090.0, 210.0, 24.0, 24.0],
                vec![],
            ),
            node(
                Role::Button,
                "LcCheckBox",
                "顏色",
                [820.0, 250.0, 90.0, 30.0],
                vec![],
            ),
            node(
                Role::Button,
                "LcCheckBox",
                "插圖",
                [915.0, 250.0, 90.0, 30.0],
                vec![],
            ),
            node(
                Role::Button,
                "LcCheckBox",
                "圖片",
                [1010.0, 250.0, 90.0, 30.0],
                vec![],
            ),
        ];
        // Told in another order than they stand in.
        for at in (0..colours).rev() {
            let (row, column) = ((at / 4) as f64, (at % 4) as f64);
            inside.push(node(
                Role::Button,
                "LcButton",
                "",
                [826.0 + column * 72.0, 300.0 + row * 114.0, 60.0, 102.0],
                vec![],
            ));
        }
        numbered(node(
            Role::Window,
            "BgImageChangeWindow",
            "背景設定",
            [808.0, 200.0, 318.0, 392.0],
            inside,
        ))
    }

    #[test]
    fn the_eight_colours_are_the_nameless_buttons_in_two_rows_of_four() {
        let window = settings(8);
        let buttons = swatch_buttons(&window).unwrap();
        let places: Vec<(f64, f64)> = buttons.iter().map(|b| (b.frame.x, b.frame.y)).collect();
        assert_eq!(places[0], (826.0, 300.0));
        assert_eq!(places[3], (1042.0, 300.0));
        assert_eq!(places[7], (1042.0, 414.0));
        assert_eq!(named(&window, COLOURS).unwrap().label, "顏色");
        assert_eq!(named(&window, CLOSE).unwrap().label, "關閉視窗");
        assert!(named(&window, BACKGROUND).is_none());
    }

    #[test]
    fn anything_but_eight_colours_in_a_grid_is_not_taken() {
        assert!(swatch_buttons(&settings(7)).is_none());
        let mut window = settings(8);
        // One of them out of its place.
        window.children[5].frame.x += 30.0;
        assert!(swatch_buttons(&window).is_none());
    }

    #[test]
    fn the_colour_for_a_chat_is_named_by_its_number_or_fits_the_theme() {
        assert_eq!("auto".parse::<Swatch>().unwrap().at(true), 7);
        assert_eq!("auto".parse::<Swatch>().unwrap().at(false), 4);
        assert_eq!("3".parse::<Swatch>().unwrap().at(true), 2);
        assert!("9".parse::<Swatch>().is_err());
        assert!("blue".parse::<Swatch>().is_err());
    }

    fn canvas(w: usize, h: usize, ground: Colour) -> Picture {
        Picture {
            width: w as u32,
            height: h as u32,
            pixels: ground.repeat(w * h),
        }
    }

    fn fill(picture: &mut Picture, at: Rect, colour: Colour) {
        let w = picture.width as usize;
        for y in at.y0..at.y1 {
            for x in at.x0..at.x1 {
                picture.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&colour);
            }
        }
    }

    fn rect(x0: usize, y0: usize, wide: usize, high: usize) -> Rect {
        Rect {
            x0,
            y0,
            x1: x0 + wide,
            y1: y0 + high,
        }
    }

    /// A picture of the window of the background on its colour tab; `chosen` has the frame.
    fn settings_picture(chosen: Option<usize>) -> Picture {
        let mut picture = canvas(318, 392, [255, 255, 255]);
        // The words of the three tabs and the cross.
        for (at, wide) in [(30usize, 28usize), (140, 28), (250, 28)] {
            for stroke in 0..wide / 4 {
                fill(&mut picture, rect(at + stroke * 4, 62, 2, 13), [40, 40, 40]);
            }
        }
        for step in 0..12 {
            fill(
                &mut picture,
                rect(290 + step, 14 + step, 2, 1),
                [90, 90, 90],
            );
            fill(
                &mut picture,
                rect(301 - step, 14 + step, 2, 1),
                [90, 90, 90],
            );
        }
        for (at, colour) in OFFERED.iter().enumerate() {
            let place = rect(18 + (at % 4) * 72, 100 + (at / 4) * 114, 60, 102);
            if at == 0 {
                // White on white: a thin frame only.
                fill(&mut picture, place, [226, 226, 226]);
                fill(
                    &mut picture,
                    rect(place.x0 + 1, place.y0 + 1, 58, 100),
                    [255, 255, 255],
                );
            } else {
                fill(&mut picture, place, *colour);
            }
            if chosen == Some(at) {
                let around = rect(place.x0 - 2, place.y0 - 2, 64, 106);
                fill(&mut picture, around, CHOSEN);
                fill(
                    &mut picture,
                    place,
                    if at == 0 { [255, 255, 255] } else { *colour },
                );
            }
        }
        picture
    }

    #[test]
    fn the_colours_are_found_in_a_picture_also_the_white_one_on_white() {
        let picture = settings_picture(None);
        let grid = swatches_in(&picture).unwrap();
        assert_eq!(grid[0], rect(18, 100, 60, 102));
        assert_eq!(grid[7], rect(18 + 3 * 72, 214, 60, 102));
        assert!(near(colour_in(&picture, grid[6]), OFFERED[6], 4));
        assert!((0..8).all(|at| !framed(&picture, grid[at])));
    }

    #[test]
    fn the_chosen_colour_is_told_by_its_green_frame() {
        for chosen in [0, 3, 7] {
            let picture = settings_picture(Some(chosen));
            let grid = swatches_in(&picture).unwrap();
            let framed: Vec<usize> = (0..8).filter(|at| framed(&picture, grid[*at])).collect();
            assert_eq!(framed, [chosen]);
        }
    }

    #[test]
    fn a_window_that_shows_something_else_has_no_colours() {
        // The tab with pictures: one large field, and a few small ones.
        let mut picture = canvas(318, 392, [255, 255, 255]);
        fill(&mut picture, rect(18, 100, 280, 180), [120, 140, 90]);
        fill(&mut picture, rect(18, 300, 60, 60), [30, 30, 30]);
        assert!(swatches_in(&picture).is_none());
        // Five colours only.
        let mut picture = canvas(318, 392, [255, 255, 255]);
        for at in 0..5 {
            fill(
                &mut picture,
                rect(18 + (at % 4) * 72, 100 + (at / 4) * 114, 60, 102),
                OFFERED[at + 1],
            );
        }
        assert!(swatches_in(&picture).is_none());
    }

    #[test]
    fn the_words_of_the_tabs_and_the_cross_are_found_in_the_picture() {
        let picture = settings_picture(None);
        let words = written(&picture, rect(0, 50, 318, 40));
        assert_eq!(words.len(), 3);
        assert!(words[0].x0 >= 28 && words[0].x1 <= 60 && words[0].y0 == 62);
        let (x, y) = cross(&picture, 1.0).unwrap();
        assert!(
            (294..=298).contains(&x) && (18..=21).contains(&y),
            "{x} {y}"
        );
    }

    #[test]
    fn what_was_read_is_a_name_with_little_else_around_it() {
        assert!(reads_as("背景設定", BACKGROUND));
        assert!(reads_as(" 背景 設定 ", BACKGROUND));
        assert!(reads_as("Background Settings", BACKGROUND));
        assert!(!reads_as("詳細設定", BACKGROUND));
        assert!(!reads_as("聊天室的背景設定與其他", BACKGROUND));
        assert!(reads_as("顏色", COLOURS));
        assert!(!reads_as("圖片", COLOURS));
    }

    /// A picture of LINE's window, dark, a chat open: the header with drawings at its right.
    fn window_picture(drawings: &[usize]) -> (Picture, Desk) {
        let own = [45, 46, 48];
        let mut picture = canvas(1092, 781, own);
        fill(&mut picture, rect(0, 45, 1092, 1), [56, 57, 59]);
        fill(&mut picture, rect(364, 46, 1, 735), [74, 74, 74]);
        fill(&mut picture, rect(365, 107, 727, 1), [56, 57, 59]);
        // The title at the left of the header.
        fill(&mut picture, rect(380, 72, 140, 14), [230, 230, 230]);
        for x in drawings {
            // Three dots, one over the other, or a wider drawing.
            for dot in 0..3 {
                fill(&mut picture, rect(*x, 72 + dot * 7, 4, 4), [200, 200, 200]);
            }
        }
        let desk = Desk {
            left: 365,
            line: 45,
            bottom: 659,
        };
        (picture, desk)
    }

    #[test]
    fn the_menu_is_opened_at_the_rightmost_drawing_of_the_header() {
        let (picture, desk) = window_picture(&[990, 1020, 1069]);
        let (x, y) = menu_spot(&picture, &desk, 1.0).unwrap();
        assert!((1069..=1073).contains(&x), "{x}");
        assert!((72..=90).contains(&y), "{y}");
        assert!(dark(&picture));
    }

    #[test]
    fn a_header_with_nothing_drawn_at_its_right_end_has_no_menu_to_open() {
        let (picture, desk) = window_picture(&[700]);
        assert!(menu_spot(&picture, &desk, 1.0).is_none());
        let (picture, desk) = window_picture(&[]);
        assert!(menu_spot(&picture, &desk, 1.0).is_none());
    }

    #[test]
    fn the_ground_of_a_chat_is_what_most_of_its_list_is_drawn_in() {
        let mut chat = canvas(727, 660, [0x25, 0x29, 0x33]);
        fill(&mut chat, rect(60, 200, 300, 40), [60, 60, 60]);
        let (colour, share) = ground_of_chat(&chat, 1.0);
        assert!(near(colour, [0x25, 0x29, 0x33], 4));
        assert!(share > 0.9);
    }

    /// LINE for Mac as it tells itself with a chat open, the texts of the chats left out:
    /// the places are those of a window 1029 wide and 852 high at (168, 41).
    fn window_on_a_mac() -> Node {
        let tab = |label: &str, frame| node(Role::Button, "AXRadioButton", label, frame, vec![]);
        let button = |label: &str, frame| node(Role::Button, "AXButton", label, frame, vec![]);
        numbered(node(
            Role::Window,
            "AXWindow",
            "LINE",
            [168.0, 41.0, 1029.0, 852.0],
            vec![
                tab("全部", [242.0, 60.0, 28.0, 31.0]),
                tab("好友", [288.0, 60.0, 28.0, 31.0]),
                tab("群組", [334.0, 60.0, 28.0, 31.0]),
                tab("社群", [380.0, 60.0, 28.0, 31.0]),
                tab("官方帳號", [432.0, 60.0, 54.0, 31.0]),
                // At the left edge of the window, for the list of friends.
                tab("好友", [183.0, 77.0, 32.0, 32.0]),
                button("in the header", [1109.0, 113.0, 24.0, 24.0]),
                button("in the header", [1139.0, 113.0, 24.0, 24.0]),
                button("the menu", [1168.0, 113.0, 16.0, 24.0]),
                // Of the announcement under the header.
                button("", [1161.0, 167.0, 16.0, 24.0]),
            ],
        ))
    }

    #[test]
    fn the_tabs_of_line_for_mac_are_the_ones_in_a_row_with_every_chat() {
        let window = window_on_a_mac();
        let handles: Vec<_> = tabs(&window);
        let row: Vec<usize> = window.children[..5].iter().map(|n| n.handle).collect();
        assert_eq!(
            handles,
            vec![
                (None, row[0]),
                (Some(ChatKind::Friend), row[1]),
                (Some(ChatKind::Group), row[2]),
                (Some(ChatKind::Community), row[3]),
                (Some(ChatKind::Official), row[4]),
            ]
        );
    }

    #[test]
    fn the_menu_button_of_line_for_mac_is_found_over_an_announcement() {
        let window = window_on_a_mac();
        let messages = Frame {
            x: 533.0,
            y: 208.0,
            width: 664.0,
            height: 564.0,
        };
        assert_eq!(
            menu_button(&window, messages, 1.0).map(|n| n.label.as_str()),
            Some("the menu")
        );
    }
}
