//! Giving the open chat a background of one colour, and telling the kinds of chats, on LINE
//! for Mac: the pressing for what [`crate::plain`] looks for.
//!
//! LINE's window tells of itself what its buttons are called, and they are asked to act, so
//! nothing depends on where the pointer is. Only the menu of the chat, its item for the
//! background, the tab with the colours, one colour and the button that closes are pressed;
//! where one of them is not surely found, what was opened is closed and nothing is changed.
//! The tabs over the chat list are the exception: asked to act they do nothing, so they are
//! clicked with the pointer, which is put back.

use super::*;
use crate::line::Window;
use crate::plain::{self, ChatKind, Colour, NOTHING_CHANGED, Plain, Swatch};
use crate::sight::{Desk, Rect};
use crate::ui::Picture;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: CfRef) -> CfRef;
    fn CGEventGetLocation(event: CfRef) -> Pair;
}

fn trace(what: &str) {
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        eprintln!("mac: {what}");
    }
}

/// The program whose window is the topmost at a place of the screen.
pub(super) fn owner_at(at: Pair) -> Option<i32> {
    /// `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`
    const ON_SCREEN: u32 = 1 | 16;
    /// Under the menu bar and what the system lays over everything.
    const ORDINARY: i64 = 20;
    // SAFETY: as in `window_on_screen`; the windows come in order, the front one first.
    unsafe {
        let list = Cf::new(CGWindowListCopyWindowInfo(ON_SCREEN, 0))?;
        (0..CFArrayGetCount(list.0))
            .map(|i| CFArrayGetValueAtIndex(list.0, i))
            .find_map(|window| {
                let number = |key: CfRef| {
                    let value = CFDictionaryGetValue(window, key);
                    let mut out: i64 = 0;
                    (!value.is_null()
                        && CFNumberGetValue(value, NUMBER_I64, (&raw mut out).cast()) != 0)
                        .then_some(out)
                };
                let bounds = CFDictionaryGetValue(window, kCGWindowBounds);
                let mut rect = [Pair::default(); 2];
                let there = !bounds.is_null()
                    && CGRectMakeWithDictionaryRepresentation(bounds, &raw mut rect) != 0
                    && (rect[0].a..rect[0].a + rect[1].a).contains(&at.a)
                    && (rect[0].b..rect[0].b + rect[1].b).contains(&at.b);
                (there && number(kCGWindowLayer)? < ORDINARY)
                    .then(|| number(kCGWindowOwnerPID))
                    .flatten()
            })
            .and_then(|pid| i32::try_from(pid).ok())
    }
}

/// A part of a picture that an element stands on, by where both are on the screen, and by
/// how many points the picture has for a unit of it.
fn part_of(frame: Frame, picture: &Picture) -> Rect {
    let at = |length: f64| (length * picture.scale).round().max(0.0) as usize;
    let (x, y) = (frame.x - picture.left, frame.y - picture.top);
    Rect {
        x0: at(x),
        y0: at(y),
        x1: at(x + frame.width),
        y1: at(y + frame.height),
    }
}

impl MacLine {
    /// The small window of LINE's that has a button of one of these names, waited for: the
    /// menu of a chat, or the window for its background.
    fn window_with(&mut self, names: &[&str]) -> Option<Node> {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(4) {
            sleep(Duration::from_millis(150));
            if let Some(found) = self
                .small_windows()
                .into_iter()
                .find(|w| plain::named(w, names).is_some())
            {
                return Some(found);
            }
        }
        None
    }

    /// LINE's windows other than the main one, as they tell of themselves. Their words are
    /// LINE's own.
    fn small_windows(&mut self) -> Vec<Node> {
        let Ok(main) = self.main_window() else {
            return Vec::new();
        };
        let place = |w: &Cf| {
            let at = pair_attribute(w.0, "AXPosition", AX_VALUE_POINT);
            let size = pair_attribute(w.0, "AXSize", AX_VALUE_SIZE);
            (at.a, at.b, size.a, size.b)
        };
        let of_main = place(&main);
        let windows = attribute(self.app.0, "AXWindows")
            .map(|array| elements(&array))
            .unwrap_or_default();
        windows
            .into_iter()
            .filter(|w| {
                let of = place(w);
                // The main window can also be one of the small ones: a window for a
                // background has the keyboard once it is open. The large one has lists.
                of.2 > 40.0 && of.3 > 40.0 && (of != of_main || of.2 < 500.0)
            })
            .map(|w| self.node(w, 0))
            .filter(|w| w.walk().iter().all(|n| n.role != Role::List))
            .collect()
    }

    /// Give the open chat a background of one colour, through what LINE's windows tell of
    /// themselves.
    pub fn plain_by_tree(&mut self, swatch: Swatch) -> Result<Plain> {
        self.begin()?;
        let picture = self.window_picture()?;
        let dark = plain::dark(&picture);
        let root = self.read()?;
        let messages = Window::of(&root)
            .message_list
            .map(|list| list.frame)
            .context("LINE's window shows no chat")?;
        let button = plain::menu_button(&root, messages, 1.0)
            .with_context(|| {
                format!(
                    "the button that opens the chat's menu was not found at the right end \
                     of its header: {NOTHING_CHANGED}"
                )
            })?
            .handle;
        self.press(button)?;
        let Some(menu) = self.window_with(plain::BACKGROUND) else {
            let opened = !self.small_windows().is_empty();
            if opened {
                // The same button closes the menu again.
                self.press(button)?;
            }
            bail!(
                "the chat's menu {}: {NOTHING_CHANGED}",
                if opened {
                    "has no item for its background"
                } else {
                    "did not open"
                }
            );
        };
        let item = plain::named(&menu, plain::BACKGROUND)
            .context("the item for the background")?
            .handle;
        self.press(item)?;
        let settings = self.window_with(plain::COLOURS).with_context(|| {
            format!("the window for the chat's background did not open: {NOTHING_CHANGED}")
        })?;
        let outcome = self.colour_by_tree(&settings, swatch, dark);
        if let Some(close) = settings.walk().into_iter().find(|n| {
            // The button of the window itself, which has no name: the small one at its
            // top left corner.
            n.role == Role::Button
                && n.label.is_empty()
                && n.frame.width <= 20.0
                && n.frame.y - settings.frame.y < 30.0
                && n.frame.x - settings.frame.x < 30.0
        }) {
            let _ = self.press(close.handle);
            sleep(Duration::from_millis(500));
        }
        outcome
    }

    fn colour_by_tree(&mut self, settings: &Node, swatch: Swatch, dark: bool) -> Result<Plain> {
        let tab = plain::named(settings, plain::COLOURS)
            .context("the tab for colours")?
            .handle;
        self.press(tab)?;
        sleep(Duration::from_millis(700));
        let told = self.window_with(plain::COLOURS).with_context(|| {
            format!("the window for the chat's background closed: {NOTHING_CHANGED}")
        })?;
        let buttons = plain::swatch_buttons(&told).with_context(|| {
            format!("the eight colours were not found in two rows of four: {NOTHING_CHANGED}")
        })?;
        let nth = swatch.at(dark);
        let (handle, frame) = (buttons[nth].handle, buttons[nth].frame);
        // Which colour is chosen is told by nothing but the picture: LINE frames it green.
        let seen = || -> Result<(bool, Colour)> {
            let taken = picture_of(told.frame)?;
            let at = part_of(frame, &taken);
            let picture = crate::vlm::Picture::decode(&taken.png)?;
            Ok((plain::framed(&picture, at), plain::colour_in(&picture, at)))
        };
        let (had_it, colour) =
            seen().with_context(|| format!("before a colour was pressed: {NOTHING_CHANGED}"))?;
        if !had_it {
            self.press(handle)?;
            sleep(Duration::from_millis(800));
            if !seen()?.0 {
                bail!(
                    "the colour was pressed, but LINE does not show it as chosen: look at \
                     the chat's background in LINE"
                );
            }
        }
        Ok(Plain {
            nth: nth + 1,
            colour,
            had_it,
        })
    }

    fn window_picture(&self) -> Result<crate::vlm::Picture> {
        let (window, _) = window_on_screen(self.pid).context("LINE has no window on the screen")?;
        crate::vlm::Picture::decode(&window_png(window)?)
    }

    /// The colour most of the open chat's list is drawn in, and how much of the list is of
    /// it: what a chat shows after its background was set.
    pub fn ground_of_chat(&mut self) -> Result<(Colour, f64)> {
        let (_, place) = window_on_screen(self.pid).context("LINE has no window on the screen")?;
        let whole = self.window_picture()?;
        let scale = f64::from(whole.width) / place.width.max(1.0);
        let desk = Desk::of(&whole).context("LINE's window shows no chat")?;
        Ok(plain::ground_of_chat(&desk.cut(&whole), scale))
    }

    /// Click in the middle of an element with the pointer itself, and put the pointer back.
    /// Only where one of LINE's windows is what lies there: nothing else is ever clicked.
    fn click_on(&self, frame: Frame) -> Result<()> {
        /// `kCGEventMouseMoved`, `kCGEventLeftMouseDown`, `kCGEventLeftMouseUp`
        const MOVE_AND_CLICK: [u32; 3] = [5, 1, 2];
        let at = Pair {
            a: frame.x + frame.width / 2.0,
            b: frame.y + frame.height / 2.0,
        };
        if owner_at(at) != Some(self.pid) {
            bail!(
                "something else lies over LINE's window where a click was to go: bring LINE's \
                 window in front and leave it free"
            );
        }
        // SAFETY: owned events, or null; posting copies a live event.
        unsafe {
            let was = Cf::new(CGEventCreate(std::ptr::null())).map(|e| CGEventGetLocation(e.0));
            for kind in MOVE_AND_CLICK {
                let event = Cf::new(CGEventCreateMouseEvent(std::ptr::null(), kind, at, 0))
                    .context("could not create a click")?;
                CGEventPost(SESSION_TAP, event.0);
                sleep(Duration::from_millis(60));
            }
            if let Some(was) = was {
                CGWarpMouseCursorPosition(was);
            }
        }
        Ok(())
    }

    fn choose_tab(&mut self, wanted: Option<ChatKind>) -> Result<bool> {
        let root = self.read()?;
        let Some((_, tab)) = plain::tabs(&root).into_iter().find(|(of, _)| *of == wanted) else {
            return Ok(false);
        };
        let frame = root
            .walk()
            .into_iter()
            .find(|n| n.handle == tab)
            .map(|n| n.frame)
            .context("the tab")?;
        self.click_on(frame)?;
        sleep(Duration::from_millis(900));
        Ok(true)
    }

    /// The rows of the chat list, from its top down, as each tells itself: the window tells
    /// only of those in view, so the list is turned on, for at most so many screens of it or
    /// until a row is the one looked for. The list is turned back to its top.
    fn rows_down(&mut self, screens: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<String>> {
        let root = self.read()?;
        let list = Window::of(&root)
            .chat_list
            .map(|list| list.frame)
            .context("LINE shows no chat list")?;
        let mut found: Vec<String> = Vec::new();
        let mut turned = 0;
        for screen in 0..screens {
            let before = found.len();
            for row in self.rows_in_view(list)? {
                let text = row.text().to_string();
                if !text.is_empty() && !found.contains(&text) {
                    found.push(text);
                }
            }
            if found[before..].iter().any(|row| wanted(row)) || found.len() == before {
                break;
            }
            if screen + 1 < screens {
                self.scroll(list, -(list.height - 150.0).max(100.0))?;
                turned += 1;
                sleep(Duration::from_millis(500));
                self.read()?;
            }
        }
        for _ in 0..turned + 1 {
            if turned > 0 {
                self.scroll(list, list.height)?;
                sleep(Duration::from_millis(120));
            }
        }
        Ok(found)
    }

    fn through_tabs(
        &mut self,
        screens: usize,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<(ChatKind, Vec<String>)>> {
        self.begin()?;
        let root = self.read()?;
        let tabs = plain::tabs(&root);
        if Window::of(&root).chat_list.is_none()
            || !tabs.iter().any(|(kind, _)| kind.is_none())
            || !tabs.iter().any(|(kind, _)| kind.is_some())
        {
            bail!(
                "LINE's window shows no chat list with the tabs that sort the chats by kind: \
                 is LINE signed in, and its main window open?"
            );
        }
        let mut found = Vec::new();
        let mut walk = || -> Result<()> {
            for (kind, _) in plain::TABS {
                if self.choose_tab(Some(kind))? {
                    let rows = self.rows_down(screens, wanted)?;
                    trace(&format!("{}: {} rows", kind.name(false), rows.len()));
                    found.push((kind, rows));
                }
            }
            Ok(())
        };
        let outcome = walk();
        // Back to every chat, whatever happened.
        let back = self.choose_tab(None);
        outcome?;
        back.context("the tab that shows every chat could not be chosen again")?;
        if found.is_empty() {
            bail!("none of the tabs that sort the chats by kind could be looked into");
        }
        Ok(found)
    }

    /// The rows of the chat list under each of the tabs that sort the chats by kind, as
    /// each row tells itself. The tab that shows every chat is chosen again afterwards.
    pub fn kinds(&mut self) -> Result<Vec<(ChatKind, Vec<String>)>> {
        self.through_tabs(60, &|_| false)
    }

    /// What kind the open chat is: the one kind whose tab lists a chat of its title. `None`
    /// where no tab or more than one does.
    pub fn kind_of_open_chat(&mut self) -> Result<Option<ChatKind>> {
        self.begin()?;
        let root = self.read()?;
        let title = Window::of(&root)
            .title
            .context("LINE's window shows no chat")?;
        let is_it = |row: &str| plain::is_row_of(row, &title);
        // The open chat is mostly one of the latest: a look at the top of each tab tells.
        for screens in [1, 12] {
            let kinds: Vec<ChatKind> = self
                .through_tabs(screens, &is_it)?
                .into_iter()
                .filter(|(_, rows)| rows.iter().any(|row| is_it(row)))
                .map(|(kind, _)| kind)
                .collect();
            match kinds.as_slice() {
                [one] => return Ok(Some(*one)),
                [] => continue,
                _ => return Ok(None),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_element_is_found_on_a_picture_of_twice_the_points() {
        let picture = Picture {
            png: Vec::new(),
            scale: 2.0,
            left: 1151.0,
            top: 37.0,
        };
        let colour = Frame {
            x: 1175.0,
            y: 123.0,
            width: 60.0,
            height: 102.0,
        };
        let part = part_of(colour, &picture);
        assert_eq!((part.x0, part.y0, part.x1, part.y1), (48, 172, 168, 376));
    }
}
