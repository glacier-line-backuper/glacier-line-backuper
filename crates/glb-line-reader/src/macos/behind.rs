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

use super::{
    AX_VALUE_POINT, AX_VALUE_SIZE, AXUIElementCreateApplication, CFBooleanGetValue,
    CGEventPostToPid, CGEventSetIntegerValueField, CGEventSetLocation, Cf, CfRef, MacLine,
    OnScreen, Pair, all_windows, app_in_front, attribute, pair_attribute, set_flag, strokes,
    text_attribute,
};
use crate::line::{Window, strip_member_count};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use std::ffi::{c_char, c_void};
use std::time::{Duration, Instant};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
}

unsafe extern "C" {
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// The field of an event that holds the number of the window it is for.
const FIELD_WINDOW: u32 = 51;
/// How long after a press LINE may still come to the front for it.
const COMES_FORWARD: Duration = Duration::from_millis(900);
/// So long no key was pressed before something in LINE is, and so long that is waited for.
const HANDS_OFF: f64 = 1.2;
const WAITS_FOR_HANDS: Duration = Duration::from_secs(120);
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

    /// Get LINE's window ready to be read where it is.
    pub(super) fn begin_behind(&mut self) -> Result<()> {
        let window = self.main_window()?;
        if let Some(behind) = &mut self.behind {
            behind.window = Some(window);
        }
        self.bring_back()?;
        Ok(())
    }

    /// See that LINE's window is neither minimized nor hidden, without giving it the keyboard.
    /// `false` if it was: what was seen of it until now says nothing.
    pub(super) fn bring_back(&mut self) -> Result<bool> {
        let window = self.main_window()?;
        let (small, hidden) = (flag(window.0, "AXMinimized"), flag(self.app.0, "AXHidden"));
        if !small && !hidden {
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

    /// Press something in LINE and leave the user's app in front. LINE comes to the front a
    /// moment after a chat is opened in it, so it is waited for, and the app that was there is
    /// given its place back. An app the user turns to meanwhile, LINE as well if it was in front
    /// before, is left alone.
    pub(super) fn press_behind(&mut self, handle: usize) -> Result<()> {
        // By the order of the windows: not every app answers the system whether it is in front.
        let front = front_process().filter(|process| *process != self.pid);
        // (A click sent to LINE alone leaves the front as it is, but does not always open a chat.)
        if front.is_some() {
            until_nobody_types()?;
        }
        self.perform(handle, "AXPress")?;
        let Some(front) = front else { return Ok(()) };
        let began = Instant::now();
        while began.elapsed() < COMES_FORWARD {
            std::thread::sleep(Duration::from_millis(15));
            if front_process() == Some(self.pid) {
                // SAFETY: creates an owned reference to the app; a process that ended meanwhile
                // only makes setting the flag fail.
                let app = Cf::new(unsafe { AXUIElementCreateApplication(front) });
                let given = app.is_some_and(|app| set_flag(app.0, "AXFrontmost", true));
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!(
                        "LINE came forward after {:?}, given back: {given}",
                        began.elapsed()
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn reading_behind(&mut self, title: &str) {
        if let Some(behind) = &mut self.behind {
            // What was known of the chat before says nothing of this one.
            *behind = Behind {
                window: behind.window.take(),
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
        let Some(window) = window_of(self.pid, list) else {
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

/// Wait until the user makes a pause in typing. While LINE comes to the front it gets the keys,
/// and what is typed would end up in the chat, and be sent by the return key.
fn until_nobody_types() -> Result<()> {
    /// The keyboard itself, not what programs make up; a key that goes down.
    const HARDWARE: i32 = 1;
    const KEY_DOWN: u32 = 10;
    let began = Instant::now();
    // SAFETY: takes two numbers and gives one.
    while unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, KEY_DOWN) } < HANDS_OFF {
        if began.elapsed() > WAITS_FOR_HANDS {
            bail!("somebody was typing all the time, so no chat was opened in LINE");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// The process whose ordinary window is the front one.
fn front_process() -> Option<i32> {
    super::windows_on_screen()
        .into_iter()
        .find(|window| window.layer == 0)
        .map(|window| window.process)
}

/// The window of a process that holds a part of the screen, seen or not: the smallest, since
/// a window of LINE's that has nothing to do with the chat may lie around it.
fn window_of(pid: i32, part: Frame) -> Option<OnScreen> {
    all_windows()
        .into_iter()
        .filter(|window| window.process == pid && window.layer == 0 && window.holds(part))
        .min_by(|a, b| a.size().total_cmp(&b.size()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_can_tell_an_event_where_in_its_window_it_is() {
        assert!(set_window_location().is_some());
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
