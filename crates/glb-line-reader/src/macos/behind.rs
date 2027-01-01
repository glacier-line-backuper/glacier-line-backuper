//! Reading LINE while its window stays behind other windows, or on another desktop.
//!
//! LINE goes on filling in its lists there. What it needs is the wheel turned for it alone:
//! the events of [`turn`] are sent to LINE's process and name its window and the place in it,
//! so the pointer stays where it is and nobody loses the keyboard. In a window that is
//! minimized, or of an app that is hidden, the list stands still while it goes on telling its
//! rows: that would look like the beginning of the chat, so the window is brought back first.
//!
//! LINE does not draw the window while others cover all of it, though: pictures of it show what
//! was there before, so nothing is read or kept from them.
//!
//! Nothing lies over LINE meanwhile, so the user may turn to it: a window that was moved is
//! followed, and a reading ends where another chat was opened.

use super::aside::Aside;
use super::{
    AX_VALUE_POINT, AX_VALUE_SIZE, AXUIElementSetAttributeValue, AXValueCreate, CFBooleanGetValue,
    CGEventCreateMouseEvent, CGEventPostToPid, CGEventSetIntegerValueField, CGEventSetLocation, Cf,
    CfRef, FIELD_WINDOW_THAT_CAN_HANDLE, FIELD_WINDOW_UNDER_POINTER, MacLine, OnScreen, Pair,
    all_windows, app_in_front, attribute, pair_attribute, set_flag, strokes, text_attribute,
};
use crate::line::{Window, strip_member_count};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use std::ffi::{c_char, c_void};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// The field of an event that holds the number of the window it is for.
const FIELD_WINDOW: u32 = 51;
/// Of a click: which one in a row it is.
const FIELD_CLICKS: u32 = 1;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
/// How much room there is around LINE's window on a display of its own.
const MARGIN: f64 = 40.0;
/// So long after the user left LINE its window is put aside again.
const LEFT_ALONE: Duration = Duration::from_secs(5);
/// Less than so much of something in view is not clicked.
const LEAST_TO_CLICK: f64 = 16.0;
/// A row of which at least so much is in view is clicked where it stands.
const SEEN_ENOUGH: f64 = 0.6;
/// How much further than needed the list is turned to get a row into view, and how often.
const INTO_VIEW: f64 = 20.0;
const TURNS_INTO_VIEW: usize = 3;
/// How often a look is taken again because the window moved or was drawn anew meanwhile.
const LOOKS: usize = 5;

/// What is known of a chat that is read behind other windows.
#[derive(Default)]
pub(super) struct Behind {
    /// LINE's window, once it was found: on another desktop, or after it was minimized, LINE
    /// itself may name none.
    window: Option<Cf>,
    /// Empty while the list of chats is read.
    title: String,
    /// The button over the messages that says whose chat it is.
    header: Option<Cf>,
    /// Where the messages are now; the reader goes on speaking of where they were first.
    list: Option<Frame>,
    /// Whether another chat was opened.
    pub(super) left: bool,
    /// The display LINE's window lies on, where macOS makes one.
    aside: Option<Aside>,
    /// Where the window was before.
    was: Option<Pair>,
    /// Whether the window lies there now, and since when the user has left LINE.
    is_aside: bool,
    left_alone: Option<Instant>,
}

type SetWindowLocation = unsafe extern "C" fn(CfRef, Pair);

/// The system's function that says where in its window an event is. It is in no header, so it
/// is looked for rather than linked: a system without it only cannot read this way.
fn set_window_location() -> Option<SetWindowLocation> {
    /// `RTLD_DEFAULT`: whatever is loaded.
    const EVERYWHERE: *mut c_void = -2isize as *mut c_void;
    // SAFETY: the name is a C string; the function takes an event and a point and returns
    // nothing, as every program that uses it has it.
    unsafe {
        let found = dlsym(EVERYWHERE, c"CGEventSetWindowLocation".as_ptr());
        (!found.is_null()).then(|| std::mem::transmute::<*mut c_void, SetWindowLocation>(found))
    }
}

fn same_size(a: Frame, b: Frame) -> bool {
    (a.width - b.width).abs() < 1.0 && (a.height - b.height).abs() < 1.0
}

/// How far a frame lies from another: right, and down.
fn way(from: Frame, to: Frame) -> (f64, f64) {
    (to.x - from.x, to.y - from.y)
}

fn shift(frame: &mut Frame, by: (f64, f64)) {
    frame.x += by.0;
    frame.y += by.1;
}

fn shift_all(node: &mut Node, by: (f64, f64)) {
    shift(&mut node.frame, by);
    for child in &mut node.children {
        shift_all(child, by);
    }
}

fn flag(element: CfRef, name: &str) -> bool {
    attribute(element, name)
        // SAFETY: the value is a boolean of the system, alive as long as `value`.
        .is_some_and(|value| unsafe { CFBooleanGetValue(value.0) } != 0)
}

impl MacLine {
    /// Leave LINE's window where it is, behind others or on another desktop, while it is read.
    pub fn behind(mut self) -> Result<Self> {
        set_window_location().context(
            "This version of macOS does not let LINE be read in the background. Read \
             it in front instead",
        )?;
        self.behind = Some(Behind::default());
        Ok(self)
    }

    /// LINE's window as it was found first, as long as it is there.
    pub(super) fn window_behind(&self) -> Option<Cf> {
        let window = self.behind.as_ref()?.window.as_ref()?;
        (text_attribute(window.0, "AXRole") == "AXWindow")
            .then(|| window.again())
            .flatten()
    }

    /// The window on the screen that is read, which holds `part`.
    fn window_around(&self, part: Frame) -> Option<OnScreen> {
        let own = self.window_behind().map(|window| frame_of(window.0));
        let all = all_windows();
        let ours = all.into_iter().filter(|window| window.process == self.pid);
        window_of(ours.collect(), part, own)
    }

    /// Get LINE's window ready to be read where it is.
    pub(super) fn begin_behind(&mut self) -> Result<()> {
        let window = self.main_window()?;
        if let Some(behind) = &mut self.behind {
            behind.window = Some(window);
        }
        self.bring_back()?;
        if std::env::var_os("GLB_READER_NO_DISPLAY").is_none() {
            let size = frame_of(self.main_window()?.0);
            let aside = Aside::new(size.width + 2.0 * MARGIN, size.height + 2.0 * MARGIN);
            if aside.is_none() {
                eprintln!("macOS made no display for LINE: only its text can be read");
            }
            if let Some(behind) = &mut self.behind {
                behind.aside = aside;
            }
            self.keep_aside()?;
        }
        Ok(())
    }

    /// Put LINE's window back where it was.
    pub(super) fn end_behind(&mut self) {
        let _ = self.move_aside(false);
        if let Some(behind) = &mut self.behind {
            behind.aside = None;
        }
    }

    /// Whether LINE draws its window while it is read, so that pictures of it are true.
    pub(super) fn is_drawn(&self) -> bool {
        self.behind.as_ref().is_none_or(|behind| behind.is_aside)
    }

    /// LINE's window lies on the display of its own, unless the user turns to LINE: then it is
    /// where they know it, until they have left LINE for a while.
    fn keep_aside(&mut self) -> Result<()> {
        let used = flag(self.app.0, "AXFrontmost");
        let Some(behind) = self.behind.as_mut().filter(|b| b.aside.is_some()) else {
            return Ok(());
        };
        if used {
            behind.left_alone = None;
            return self.move_aside(false);
        }
        let first = behind.was.is_none();
        let since = *behind.left_alone.get_or_insert_with(Instant::now);
        if first || since.elapsed() >= LEFT_ALONE {
            return self.move_aside(true);
        }
        Ok(())
    }

    fn move_aside(&mut self, aside: bool) -> Result<()> {
        let Some(behind) = self.behind.as_ref().filter(|b| b.is_aside != aside) else {
            return Ok(());
        };
        let window = self.main_window()?;
        let to = match (aside, &behind.aside, behind.was) {
            (true, Some(display), _) => {
                let place = display.place();
                Pair {
                    a: place.x + MARGIN,
                    b: place.y + MARGIN,
                }
            }
            (false, _, Some(was)) => was,
            _ => return Ok(()),
        };
        let now = pair_attribute(window.0, "AXPosition", AX_VALUE_POINT);
        put_at(window.0, to);
        std::thread::sleep(Duration::from_millis(300));
        let there = pair_attribute(window.0, "AXPosition", AX_VALUE_POINT);
        let moved = (there.a - to.a).abs() + (there.b - to.b).abs() < 60.0;
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!("LINE's window put aside {aside}: to {to:?}, is at {there:?}");
        }
        if let Some(behind) = &mut self.behind {
            if aside {
                behind.was = Some(now);
                behind.is_aside = moved;
                if !moved {
                    // It does not let itself be moved there: read as it lies.
                    put_at(window.0, now);
                    behind.aside = None;
                }
            } else {
                behind.is_aside = false;
            }
        }
        Ok(())
    }

    /// See that LINE's window is neither minimized nor hidden, without giving it the keyboard.
    /// `false` if it was: what was seen of it until now says nothing.
    pub(super) fn bring_back(&mut self) -> Result<bool> {
        let window = self.main_window()?;
        let (small, hidden) = (flag(window.0, "AXMinimized"), flag(self.app.0, "AXHidden"));
        if !small && !hidden {
            self.keep_aside()?;
            return Ok(true);
        }
        let front = app_in_front(self.pid);
        if hidden {
            set_flag(self.app.0, "AXHidden", false);
        }
        if small {
            set_flag(window.0, "AXMinimized", false);
        }
        std::thread::sleep(Duration::from_millis(700));
        // An app that is not hidden any more comes in front: the one that was there goes on.
        if hidden && let Some(front) = front {
            set_flag(front.0, "AXFrontmost", true);
        }
        Ok(false)
    }

    /// Click something in LINE, in events for LINE alone as in [`MacLine::turn`]: the pointer
    /// stays where it is and LINE behind the other windows. (Asked to press a chat through the
    /// accessibility interface, LINE opens it and comes to the front by itself.)
    pub(super) fn press_behind(&mut self, handle: usize) -> Result<()> {
        self.bring_back()?;
        let mut part = self.part_in_view(handle)?;
        for _ in 0..TURNS_INTO_VIEW {
            let place = frame_of(self.element(handle)?);
            let Some(list) = self.list_around(handle)? else {
                break;
            };
            if part.height >= place.height.min(list.height) * SEEN_ENOUGH {
                break;
            }
            // A row at the edge of the list: move it in, and a little further.
            let way = if place.y < list.y {
                list.y - place.y + INTO_VIEW
            } else {
                list.bottom() - place.bottom() - INTO_VIEW
            };
            self.turn(list, way.round() as i32)?;
            self.until_still(handle)?;
            part = self.part_in_view(handle)?;
        }
        if part.height < LEAST_TO_CLICK || part.width < LEAST_TO_CLICK {
            bail!("what is to be pressed in LINE is not in view");
        }
        // (The list may still glide from before.)
        if self.until_still(handle)? {
            part = self.part_in_view(handle)?;
        }
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            let list = self.list_around(handle)?;
            eprintln!("click in {part:?} of {list:?}");
        }
        let window = self
            .window_around(part)
            .context("LINE's window was not found")?;
        let set_window_location = set_window_location().context("the system lost a function")?;
        let middle = Pair {
            a: part.x + part.width / 2.0,
            b: part.y + part.height / 2.0,
        };
        for kind in [LEFT_DOWN, LEFT_UP] {
            // SAFETY: the event is made here and live until the end of the turn; posting
            // copies it.
            unsafe {
                let event = Cf::new(CGEventCreateMouseEvent(std::ptr::null(), kind, middle, 0))
                    .context("a click could not be made")?;
                CGEventSetIntegerValueField(event.0, FIELD_CLICKS, 1);
                for field in [
                    FIELD_WINDOW,
                    FIELD_WINDOW_UNDER_POINTER,
                    FIELD_WINDOW_THAT_CAN_HANDLE,
                ] {
                    CGEventSetIntegerValueField(event.0, field, window.number);
                }
                set_window_location(
                    event.0,
                    Pair {
                        a: middle.a - window.frame.x,
                        b: middle.b - window.frame.y,
                    },
                );
                CGEventPostToPid(self.pid, event.0);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    }

    /// Wait until an element stands still. Whether it moved meanwhile.
    fn until_still(&self, handle: usize) -> Result<bool> {
        let element = self.element(handle)?;
        let first = frame_of(element).y;
        let (mut last, mut still) = (first, 0);
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(25));
            let now = frame_of(element).y;
            still = if (now - last).abs() < 0.5 {
                still + 1
            } else {
                0
            };
            last = now;
            if still >= 6 {
                break;
            }
        }
        Ok((last - first).abs() >= 0.5)
    }

    /// The list an element is a row of.
    fn list_around(&self, handle: usize) -> Result<Option<Frame>> {
        let place = frame_of(self.element(handle)?);
        let frames = self.lists.iter().map(|(_, list)| frame_of(list.0));
        Ok(frames
            .filter(|list| {
                let middle = place.x + place.width / 2.0;
                (list.x..list.x + list.width).contains(&middle)
                    && place.y < list.bottom()
                    && place.bottom() > list.y
            })
            .min_by(|a, b| a.width.total_cmp(&b.width)))
    }

    /// Where an element is now, as far as its list shows it: under the edge of the list lies
    /// something else, which a click would go to.
    fn part_in_view(&self, handle: usize) -> Result<Frame> {
        let place = frame_of(self.element(handle)?);
        Ok(match self.list_around(handle)? {
            Some(list) => within(place, list),
            None => place,
        })
    }

    pub(super) fn reading_behind(&mut self, title: &str) {
        if let Some(behind) = &mut self.behind {
            // What was known of the chat before says nothing of this one.
            *behind = Behind {
                window: behind.window.take(),
                aside: behind.aside.take(),
                was: behind.was,
                is_aside: behind.is_aside,
                left_alone: behind.left_alone,
                title: title.to_string(),
                ..Behind::default()
            };
        }
    }

    /// Whether the chat is still the one that is read, by the button that was found for it.
    fn same_chat(&self) -> bool {
        self.behind.as_ref().is_some_and(|behind| {
            behind.header.as_ref().is_some_and(|header| {
                ["AXTitle", "AXDescription"].into_iter().any(|name| {
                    let says = text_attribute(header.0, name);
                    !says.is_empty() && strip_member_count(&says) == behind.title
                })
            })
        })
    }

    /// Where the messages are now, by the list itself.
    fn list_now(&self) -> Option<Frame> {
        let known = self.behind.as_ref()?.list?;
        let near = |frame: &Frame| (frame.x - known.x).abs() + (frame.y - known.y).abs();
        let (_, list) = self
            .lists
            .iter()
            .min_by(|a, b| near(&a.0).total_cmp(&near(&b.0)))?;
        let at = pair_attribute(list.0, "AXPosition", AX_VALUE_POINT);
        let size = pair_attribute(list.0, "AXSize", AX_VALUE_SIZE);
        Some(Frame {
            x: at.a,
            y: at.b,
            width: size.a,
            height: size.b,
        })
    }

    /// Look at the whole window again: which chat it shows, and where its messages are.
    fn find_chat(&mut self, asked: Frame) -> Result<()> {
        let root = self.read()?;
        let window = Window::of(&root);
        let list = window.message_list.map(|list| list.frame);
        let title = window.title.unwrap_or_default();
        let Some(behind) = &mut self.behind else {
            return Ok(());
        };
        let Some(list) = list else {
            behind.left = true;
            bail!("LINE's window was closed, or shows no chat any more");
        };
        if title != behind.title {
            behind.left = true;
            bail!("Another chat was opened in LINE");
        }
        if !same_size(list, asked) {
            bail!("LINE's window was given another size");
        }
        let header = root.walk().into_iter().find(|node| {
            node.role == Role::Button
                && node.frame.bottom() <= list.y + 1.0
                && node.frame.x >= list.x
                && strip_member_count(node.text()) == title
        });
        behind.list = Some(list);
        behind.header = header
            .and_then(|node| self.handles.get(node.handle))
            .and_then(Cf::again);
        Ok(())
    }

    /// The rows in view, told as if the window had stayed where it was first.
    pub(super) fn rows_behind(&mut self, asked: Frame) -> Result<Vec<Node>> {
        self.bring_back()?;
        if self.among_chats() {
            return Ok(self.rows_at_rest(asked));
        }
        for look in 0..LOOKS {
            if look > 0 || !self.same_chat() || self.list_now() != self.known_list() {
                if look > 0 {
                    std::thread::sleep(Duration::from_millis(200));
                }
                self.find_chat(asked)?;
            }
            let Some(list) = self.known_list() else {
                continue;
            };
            let mut rows = self.rows_at_rest(list);
            // Another chat may have been opened, or the window moved, while the rows were asked.
            if self.same_chat() && self.list_now() == Some(list) {
                let back = way(list, asked);
                rows.iter_mut().for_each(|row| shift_all(row, back));
                return Ok(rows);
            }
        }
        bail!("LINE's window kept changing while it was read")
    }

    /// Whether it is the list of chats that is read, and not a chat.
    fn among_chats(&self) -> bool {
        self.behind
            .as_ref()
            .is_some_and(|behind| behind.title.is_empty())
    }

    fn known_list(&self) -> Option<Frame> {
        self.behind.as_ref().and_then(|behind| behind.list)
    }

    /// Turn the wheel for LINE alone. `false` if its window cannot be told.
    pub(super) fn turn(&self, asked: Frame, pixels: i32) -> Result<bool> {
        let list = self.known_list().unwrap_or(asked);
        let Some(window) = self.window_around(list) else {
            return Ok(false);
        };
        let set_window_location = set_window_location().context("the system lost a function")?;
        let middle = Pair {
            a: list.x + list.width / 2.0,
            b: list.y + list.height / 2.0,
        };
        for event in strokes(pixels, self.rouse || pixels < 0)? {
            // SAFETY: `event` is live; posting copies it.
            unsafe {
                CGEventSetLocation(event.0, middle);
                CGEventSetIntegerValueField(event.0, FIELD_WINDOW, window.number);
                set_window_location(
                    event.0,
                    Pair {
                        a: middle.a - window.frame.x,
                        b: middle.b - window.frame.y,
                    },
                );
                CGEventPostToPid(self.pid, event.0);
            }
        }
        Ok(true)
    }
}

/// Move a window.
fn put_at(window: CfRef, to: Pair) -> bool {
    let name = Cf::string("AXPosition");
    // SAFETY: the point is read while the value is made; all objects are live.
    unsafe {
        Cf::new(AXValueCreate(AX_VALUE_POINT, (&raw const to).cast()))
            .is_some_and(|at| AXUIElementSetAttributeValue(window, name.0, at.0) == 0)
    }
}

/// Where an element is now.
fn frame_of(element: CfRef) -> Frame {
    let at = pair_attribute(element, "AXPosition", AX_VALUE_POINT);
    let size = pair_attribute(element, "AXSize", AX_VALUE_SIZE);
    Frame {
        x: at.a,
        y: at.b,
        width: size.a,
        height: size.b,
    }
}

/// The part of a row between the upper and the lower edge of its list.
fn within(row: Frame, list: Frame) -> Frame {
    let y = row.y.max(list.y);
    Frame {
        y,
        height: (row.bottom().min(list.bottom()) - y).max(0.0),
        ..row
    }
}

/// Which of LINE's windows holds a part of the screen, seen or not: the one that lies where the
/// window that is read does. LINE has others one does not see, and one of them may lie over a
/// part of the list: what is sent to that one is lost. Else the smallest.
fn window_of(windows: Vec<OnScreen>, part: Frame, own: Option<Frame>) -> Option<OnScreen> {
    let near = |a: f64, b: f64| (a - b).abs() < 2.0;
    let is_own = |window: &OnScreen| {
        own.is_some_and(|own| {
            near(window.frame.x, own.x)
                && near(window.frame.y, own.y)
                && near(window.frame.width, own.width)
                && near(window.frame.height, own.height)
        })
    };
    windows
        .into_iter()
        .filter(|window| window.layer == 0 && window.holds(part))
        .min_by(|a, b| {
            let other = (!is_own(a)).cmp(&!is_own(b));
            other.then(a.size().total_cmp(&b.size()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_can_tell_an_event_where_in_its_window_it_is() {
        assert!(set_window_location().is_some());
    }

    #[test]
    fn a_row_is_clicked_where_its_list_shows_it() {
        let frame = |y: f64, height: f64| Frame {
            x: 255.0,
            y,
            width: 302.0,
            height,
        };
        let list = frame(152.0, 660.0);
        assert_eq!(within(frame(300.0, 71.0), list), frame(300.0, 71.0));
        // The last row goes on under what lies below the list, the first over its upper edge.
        assert_eq!(within(frame(791.0, 71.0), list), frame(791.0, 21.0));
        assert_eq!(within(frame(91.0, 71.0), list), frame(152.0, 10.0));
        assert_eq!(within(frame(900.0, 71.0), list).height, 0.0);
    }

    #[test]
    fn a_click_goes_to_the_window_that_is_read_and_not_to_an_unseen_one_over_it() {
        let window = |number, width, height| OnScreen {
            number,
            process: 1,
            layer: 0,
            frame: Frame {
                x: 193.0,
                y: 40.0,
                width,
                height,
            },
        };
        let windows = || vec![window(1, 604.0, 421.0), window(2, 1029.0, 852.0)];
        let row = Frame {
            x: 255.0,
            y: 365.0,
            width: 302.0,
            height: 71.0,
        };
        let own = window(2, 1029.0, 852.0).frame;
        let chosen = |own| window_of(windows(), row, own).map(|window| window.number);
        assert_eq!(chosen(Some(own)), Some(2));
        assert_eq!(chosen(None), Some(1));
    }

    #[test]
    fn rows_of_a_window_that_moved_are_told_where_they_would_have_been() {
        let at = |x: f64, y: f64| Frame {
            x,
            y,
            width: 600.0,
            height: 500.0,
        };
        let (asked, now) = (at(300.0, 200.0), at(-900.0, 240.0));
        assert!(same_size(asked, now));
        let mut row = now;
        shift(&mut row, way(now, asked));
        assert_eq!(row, asked);
    }
}
