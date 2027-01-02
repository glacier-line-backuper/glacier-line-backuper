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
use super::is_file_panel;
use super::{
    AX_VALUE_POINT, AX_VALUE_SIZE, AXUIElementCreateApplication, AXUIElementGetPid,
    AXUIElementSetAttributeValue, AXValueCreate, CFBooleanGetValue, CFGetTypeID,
    CGEventCreateKeyboardEvent, CGEventCreateMouseEvent, CGEventPostToPid, CGEventSetFlags,
    CGEventSetIntegerValueField, CGEventSetLocation, Cf, CfRef, FIELD_WINDOW_THAT_CAN_HANDLE,
    FIELD_WINDOW_UNDER_POINTER, MacLine, OnScreen, Pair, all_windows, app_in_front, attribute,
    below, elements, pair_attribute, set_flag, strokes, text_attribute, windows_on_screen,
};
use crate::line::{Window, strip_member_count};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use std::ffi::OsStr;
use std::ffi::{c_char, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLGetTypeID() -> usize;
    fn CFURLCreateFilePathURL(kind: CfRef, address: CfRef, error: *mut CfRef) -> CfRef;
    fn CFURLGetFileSystemRepresentation(
        address: CfRef,
        resolve: u8,
        path: *mut u8,
        most: isize,
    ) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
}

unsafe extern "C" {
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
}

/// The field of an event that holds the number of the window it is for.
const FIELD_WINDOW: u32 = 51;
/// Of a click: which one in a row it is.
const FIELD_CLICKS: u32 = 1;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
/// How much room there is around LINE's window on a display of its own.
const MARGIN: f64 = 40.0;
/// So long after the user left LINE its window is put aside again.
const LEFT_ALONE: Duration = Duration::from_secs(5);
/// So long LINE has to be in front for the user to have turned to it.
const TURNED_TO: Duration = Duration::from_millis(700);
/// So long no key was pressed before LINE may come to the front, and so long that is waited for.
const HANDS_OFF: f64 = 1.2;
const WAITS_FOR_HANDS: Duration = Duration::from_secs(120);
/// So long after a file is there LINE may still come to the front to tell it.
const AFTER_SAVING: Duration = Duration::from_millis(1500);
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
    /// Since when LINE is in front.
    turned_to: Option<Instant>,
    /// Sends LINE back where it comes to the front by itself.
    guard: Option<KeptFront>,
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

/// What the window server itself knows of the app in front, and can do about it. LINE's own
/// answer comes too early: it takes itself for no longer in front while it still is.
#[derive(Clone, Copy)]
struct Server {
    front: unsafe extern "C" fn(*mut Serial) -> i32,
    to_front: unsafe extern "C" fn(*const Serial, u32, u32) -> i32,
    of_process: unsafe extern "C" fn(i32, *mut Serial) -> i32,
}

/// The number the window server has for a process.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Serial {
    high: u32,
    low: u32,
}

impl Server {
    /// None of it is in a header: a system without one of these goes the slower way.
    fn of_system() -> Option<Self> {
        const NOW: i32 = 2;
        const EVERYWHERE: *mut c_void = -2isize as *mut c_void;
        // SAFETY: the names are C strings; the functions take and give what is written in the
        // types, as the programs that use them have them.
        unsafe {
            let sky = dlopen(
                c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight".as_ptr(),
                NOW,
            );
            if sky.is_null() {
                return None;
            }
            let front = dlsym(sky, c"_SLPSGetFrontProcess".as_ptr());
            let to_front = dlsym(sky, c"_SLPSSetFrontProcessWithOptions".as_ptr());
            let of_process = dlsym(EVERYWHERE, c"GetProcessForPID".as_ptr());
            if [front, to_front, of_process].iter().any(|f| f.is_null()) {
                return None;
            }
            Some(Self {
                front: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut Serial) -> i32>(
                    front,
                ),
                to_front: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(*const Serial, u32, u32) -> i32,
                >(to_front),
                of_process: std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(i32, *mut Serial) -> i32,
                >(of_process),
            })
        }
    }

    fn serial(&self, process: i32) -> Option<Serial> {
        let mut serial = Serial::default();
        // SAFETY: the number is written here.
        (unsafe { (self.of_process)(process, &mut serial) } == 0).then_some(serial)
    }

    fn in_front(&self) -> Option<Serial> {
        let mut serial = Serial::default();
        // SAFETY: the number is written here.
        (unsafe { (self.front)(&mut serial) } == 0).then_some(serial)
    }

    /// Put an app in front, with the window given, as if the user had chosen it.
    fn put_in_front(&self, app: Serial, window: u32) {
        const BY_USER: u32 = 0x200;
        // SAFETY: the number is live for the call.
        unsafe { (self.to_front)(&app, window, BY_USER) };
    }
}

fn same_size(a: Frame, b: Frame) -> bool {
    (a.width - b.width).abs() < 1.0 && (a.height - b.height).abs() < 1.0
}

fn same_place(a: Frame, b: Frame) -> bool {
    same_size(a, b) && (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0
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
            if behind.guard.is_none() {
                behind.guard = KeptFront::of_user(self.pid);
            }
        }
        self.bring_back()?;
        let made = (self.behind.as_ref()).is_some_and(|behind| behind.aside.is_some());
        if !made && std::env::var_os("GLB_READER_NO_DISPLAY").is_none() {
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
            behind.guard = None;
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
            let since = *behind.turned_to.get_or_insert_with(Instant::now);
            if behind.was.is_some() && since.elapsed() < TURNED_TO {
                return Ok(());
            }
            return self.move_aside(false);
        }
        behind.turned_to = None;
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
        // An item of a menu, or a button of another window of LINE's that lies over this one:
        // where it is.
        let own = frame_of(self.main_window()?.0);
        let place = frame_of(self.element(handle)?);
        let middle = Pair {
            a: place.x + place.width / 2.0,
            b: place.y + place.height / 2.0,
        };
        if let Some(window) = self.uppermost(middle)
            && !same_place(window.frame, own)
        {
            return self.post_click(&window, middle, 1, false);
        }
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
        let middle = Pair {
            a: part.x + part.width / 2.0,
            b: part.y + part.height / 2.0,
        };
        self.post_click(&window, middle, 1, false)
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

    /// Click a place in whichever of LINE's windows lies uppermost there, in events for LINE
    /// alone.
    pub(super) fn click_behind(&self, at: Pair, twice: bool, right: bool) -> Result<()> {
        let window = self
            .uppermost(at)
            .context("LINE has no window at the place to be clicked")?;
        self.post_click(&window, at, if twice { 2 } else { 1 }, right)
    }

    /// Which of LINE's windows on the screen lies over the others at a place.
    pub(super) fn uppermost(&self, at: Pair) -> Option<OnScreen> {
        let spot = Frame {
            x: at.a,
            y: at.b,
            width: 0.0,
            height: 0.0,
        };
        windows_on_screen()
            .into_iter()
            .find(|window| window.process == self.pid && window.holds(spot))
    }

    pub(super) fn post_click(
        &self,
        window: &OnScreen,
        at: Pair,
        times: i64,
        right: bool,
    ) -> Result<()> {
        let set_window_location = set_window_location().context("the system lost a function")?;
        let (down, up) = if right {
            (RIGHT_DOWN, RIGHT_UP)
        } else {
            (LEFT_DOWN, LEFT_UP)
        };
        for (count, kind) in (1..=times).flat_map(|n| [(n, down), (n, up)]) {
            // SAFETY: the event is made here and live until the end of the turn; posting
            // copies it.
            unsafe {
                let button = u32::from(right);
                let event = Cf::new(CGEventCreateMouseEvent(std::ptr::null(), kind, at, button))
                    .context("a click could not be made")?;
                CGEventSetIntegerValueField(event.0, FIELD_CLICKS, count);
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
                        a: at.a - window.frame.x,
                        b: at.b - window.frame.y,
                    },
                );
                CGEventPostToPid(self.pid, event.0);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    }

    /// As [`MacLine::save_through_panel`], without the keyboard, which is the user's: LINE
    /// saves into the folder the panel stands in, under a name nothing else has, and the file
    /// is taken from there at once.
    pub(super) fn save_through_panel_behind(
        &self,
        folder: &Path,
        name: &str,
    ) -> Result<Vec<PathBuf>> {
        let panel = self
            .wait_for_sheet(None, None)
            .context("LINE did not ask where to save")?;
        if text_attribute(panel.0, "AXIdentifier") == "open-panel" {
            return self.save_several_behind(&panel, folder, name);
        }
        // Its parts come one after the other.
        let mut field = None;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            field = Self::first_field(&panel, true);
            if field.is_some() {
                break;
            }
        }
        let field = field.context("no field for the file name")?;
        let places = places_of_panel(&panel);
        let alone = alone(name);
        if !Self::put(&field, &alone) || text_attribute(field.0, "AXValue") != alone {
            bail!("the save panel did not take the file name");
        }
        std::thread::sleep(Duration::from_millis(200));
        // LINE tells that it is done in a small window, and comes to the front with it.
        let _front = self.others_stay_in_front()?;
        for _ in 0..6 {
            let Some(panel) = self.sheet() else { break };
            // (The panel belongs to the system: clicks for LINE do not get into it.)
            if Self::confirm_button(&panel).is_some_and(|save| Self::do_press(&save)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let size = |path: &Path| std::fs::metadata(path).map_or(0, |file| file.len());
        for look in 0..120 {
            std::thread::sleep(Duration::from_millis(250));
            let saved = places.iter().find_map(|place| named_in(place, &alone));
            let saved = saved.or_else(|| (look > 8 && look % 8 == 0).then(|| found(&alone))?);
            let Some(saved) = saved else { continue };
            let before = size(&saved);
            std::thread::sleep(Duration::from_millis(400));
            if before == 0 || size(&saved) != before || self.sheet().is_some() {
                continue;
            }
            let mut target = folder.join(name);
            if let Some(ending) = saved.extension() {
                target.set_extension(ending);
            }
            take_over(&saved, &target)?;
            *self.last_place.borrow_mut() = saved.parent().map(Path::to_path_buf);
            std::thread::sleep(AFTER_SAVING);
            return Ok(vec![target]);
        }
        bail!("LINE saved no file, or into a folder that is not open to this program")
    }

    /// Answer the panel that asks for a folder, as it comes up for several photos sent at once:
    /// a folder of its own is made for them, so that what is in it is what LINE saved. The
    /// newest photo comes first.
    fn save_several_behind(&self, panel: &Cf, folder: &Path, name: &str) -> Result<Vec<PathBuf>> {
        let places = places_of_panel(panel);
        let alone = alone(name);
        let new = Self::button_named(panel, "NewFolderButton").context("no new folder offered")?;
        // (It answers only once the small panel is gone again: that is no failure.)
        Self::do_press(&new);
        let mut asked = false;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            let Some(small) = self.sheet().filter(|sheet| !is_file_panel(sheet)) else {
                continue;
            };
            let Some(field) = Self::first_field(&small, false) else {
                continue;
            };
            if !Self::put(&field, &alone) || text_attribute(field.0, "AXValue") != alone {
                bail!("the panel did not take the name of the folder");
            }
            std::thread::sleep(Duration::from_millis(200));
            asked = attribute(small.0, "AXDefaultButton").is_some_and(|make| Self::do_press(&make));
            break;
        }
        if !asked {
            bail!("no folder could be made in the panel");
        }
        let mut own = None;
        for look in 0..20 {
            std::thread::sleep(Duration::from_millis(200));
            let chosen = self.sheet().and_then(|panel| chosen_in_list(&panel));
            let chosen = chosen.filter(|path| path.file_name().is_some_and(|n| *n == *alone));
            let here = (self.last_place.borrow().iter().chain(&places))
                .map(|place| place.join(&alone))
                .find(|path| path.is_dir());
            own = chosen.or(here);
            if own.is_none() && look > 8 {
                own = known(&alone).into_iter().find(|path| path.is_dir());
            }
            if own.is_some() {
                break;
            }
        }
        let own = own.context("the folder made for the photos was not found")?;
        *self.last_place.borrow_mut() = own.parent().map(Path::to_path_buf);
        let front = self.others_stay_in_front()?;
        for _ in 0..6 {
            let Some(panel) = self.sheet() else { break };
            if Self::confirm_button(&panel).is_some_and(|open| Self::do_press(&open)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // How many there will be is not known: until nothing is added for a while.
        let (mut before, mut still) = (Vec::new(), 0);
        for _ in 0..240 {
            std::thread::sleep(Duration::from_millis(250));
            let now = files_in(&own);
            still = if now == before && !now.is_empty() && now.iter().all(|file| file.2 > 0) {
                still + 1
            } else {
                0
            };
            before = now;
            if still >= 6 && self.sheet().is_none() {
                break;
            }
        }
        std::thread::sleep(AFTER_SAVING);
        drop(front);
        let saved = taken_over(&before, folder, name)?;
        // (Only an empty folder goes.)
        let _ = std::fs::remove_dir(&own);
        if saved.is_empty() {
            bail!("LINE saved none of the photos");
        }
        Ok(saved)
    }

    /// Have LINE save what a row stands for by "save", which asks for no place: no panel comes up,
    /// and LINE mostly stays where it is. It puts the file among the downloads, and from there it
    /// is taken over. macOS notes with a file which app has saved it: only what came after the
    /// click and is LINE's is touched. `None` where the downloads are not open to this program:
    /// nothing was clicked then.
    pub(super) fn save_straight(
        &mut self,
        save: Pair,
        folder: &Path,
        name: &str,
    ) -> Result<Option<Option<PathBuf>>> {
        /// So long LINE may take until the file is begun, and until nothing more comes.
        const TO_BEGIN: Duration = Duration::from_secs(40);
        const TO_END: Duration = Duration::from_secs(180);
        let Some(mut place) = downloads() else {
            return Ok(None);
        };
        let Ok(before) = names_in(&place) else {
            return Ok(None);
        };
        let _front = self.others_stay_in_front()?;
        let clicked = std::time::SystemTime::now();
        self.click(save.a, save.b, false, false)?;
        let begun = Instant::now();
        let (mut last, mut still, mut looked) = (Vec::new(), 0, false);
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let now: Vec<(Vec<u64>, PathBuf, u64)> = (files_in(&place).into_iter())
                .filter(|(_, path, _)| {
                    path.file_name().is_some_and(|name| !before.contains(name))
                        && is_since(path, clicked)
                        && is_of_line(path)
                })
                .collect();
            let past = begun.elapsed();
            if now.is_empty() {
                if self.close_notice() {
                    // LINE has it no more.
                    return Ok(Some(None));
                }
                if past > Duration::from_secs(8) && !looked {
                    // LINE may be set to another folder.
                    looked = true;
                    if let Some(other) = saved_elsewhere(clicked) {
                        place = other;
                    }
                }
                if past > TO_BEGIN {
                    bail!("LINE saved nothing among the downloads");
                }
                continue;
            }
            still = if now == last && now.iter().all(|file| file.2 > 0) {
                still + 1
            } else {
                0
            };
            last = now;
            // (Of several photos one comes after the other.)
            if still >= 5 {
                break;
            }
            if past > TO_END {
                bail!("LINE did not get done with saving");
            }
        }
        let mut saved = taken_over(&last, folder, name)?.into_iter();
        let first = saved.next();
        self.further = saved.collect();
        Ok(Some(first))
    }

    /// Until the answer is dropped, the app in front gets the front back at once where LINE takes
    /// it, and the windows LINE opens lie where its own is put. Nothing where LINE is read in
    /// front.
    pub(super) fn others_stay_in_front(&self) -> Result<Option<KeptFront>> {
        let Some(behind) = self.behind.as_ref() else {
            return Ok(None);
        };
        if flag(self.app.0, "AXFrontmost") {
            return Ok(None);
        }
        until_nobody_types()?;
        let aside = (behind.aside.as_ref())
            .filter(|_| behind.is_aside)
            .map(|aside| aside.place());
        Ok(Some(KeptFront::of_others(self.pid, aside)))
    }

    /// Where windows LINE opens go while its own lies on a display nobody sees.
    pub(super) fn place_aside(&self) -> Option<Pair> {
        let behind = self.behind.as_ref().filter(|behind| behind.is_aside)?;
        let place = behind.aside.as_ref()?.place();
        Some(Pair {
            a: place.x + MARGIN,
            b: place.y + MARGIN,
        })
    }

    /// Press a key in LINE, or in the panel it has up, and nowhere else.
    pub(super) fn key_behind(&self, code: u16, flags: u64) -> Result<()> {
        let mut to = self.pid;
        if let Some(sheet) = self.sheet() {
            // SAFETY: the sheet is live, and the number is written here.
            unsafe { AXUIElementGetPid(sheet.0, &mut to) };
        }
        for down in [true, false] {
            // SAFETY: creates an owned event, or null; posting copies it.
            unsafe {
                let event = Cf::new(CGEventCreateKeyboardEvent(std::ptr::null(), code, down))
                    .context("could not create a key event")?;
                CGEventSetFlags(event.0, flags);
                CGEventPostToPid(to, event.0);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(())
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
                turned_to: behind.turned_to,
                guard: behind.guard.take(),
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
        let middle = Pair {
            a: list.x + list.width / 2.0,
            b: list.y + list.height / 2.0,
        };
        self.turn_in(&window, middle, pixels)?;
        Ok(true)
    }

    /// The same over a place of one of LINE's windows.
    pub(super) fn turn_in(&self, window: &OnScreen, middle: Pair, pixels: i32) -> Result<()> {
        let set_window_location = set_window_location().context("the system lost a function")?;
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
        Ok(())
    }
}

/// Wait until the user makes a pause in typing: while LINE is in front it gets the keys.
fn until_nobody_types() -> Result<()> {
    /// The keyboard itself, not what programs make up; a key that goes down.
    const HARDWARE: i32 = 1;
    const KEY_DOWN: u32 = 10;
    let began = Instant::now();
    // SAFETY: takes two numbers and gives one.
    while unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, KEY_DOWN) } < HANDS_OFF {
        if began.elapsed() > WAITS_FOR_HANDS {
            bail!("somebody was typing all the time, so nothing was saved by LINE");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Whether the user has clicked, or pressed a key as Command, in the last moments: that is how
/// one goes to another app. Typing is not.
fn just_chose() -> bool {
    const HARDWARE: i32 = 1;
    const CLICK: u32 = 1;
    const CLICK_ENDED: u32 = 2;
    const KEY_HELD: u32 = 12;
    [CLICK, CLICK_ENDED, KEY_HELD].into_iter().any(|kind| {
        // SAFETY: takes two numbers and gives one.
        (unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, kind) }) < 1.5
    })
}

/// When LINE was last made to save something.
static SAVED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

fn last_saved() -> Option<Instant> {
    SAVED.lock().ok().and_then(|at| *at)
}

/// The times LINE was sent back to behind the other windows.
#[derive(Default)]
struct SentBack {
    times: Vec<Instant>,
    /// Whether it is still the same time it came.
    is_here: bool,
}

impl SentBack {
    /// So long after it saved something LINE may come by itself.
    const BY_ITSELF: Duration = Duration::from_secs(10);
    /// It does so twice in a row. Whoever brings it a third time wants it.
    const MOST: usize = 2;
    const IN_A_ROW: Duration = Duration::from_secs(5);

    /// Whether LINE, which is in front `now`, is to be sent back once more.
    fn once_more(&mut self, now: Instant, saved: Option<Instant>) -> bool {
        if self.is_here {
            return true;
        }
        if saved.is_none_or(|at| now.duration_since(at) > Self::BY_ITSELF) {
            return false;
        }
        self.times
            .retain(|at| now.duration_since(*at) < Self::IN_A_ROW);
        if self.times.len() >= Self::MOST {
            return false;
        }
        self.times.push(now);
        self.is_here = true;
        true
    }

    fn is_away(&mut self) {
        self.is_here = false;
    }
}

/// As long as this is there, the app that was in front gets the front back whenever LINE takes
/// it.
pub(super) struct KeptFront {
    over: Arc<AtomicBool>,
    watch: Option<std::thread::JoinHandle<()>>,
    /// Whether it is there while LINE saves something.
    saves: bool,
}

impl KeptFront {
    /// As long as LINE is read behind other windows: LINE comes to the front by itself some time
    /// after it has saved something, and is sent back then. At every other time, and where the
    /// user has just clicked or does not give up, it is the user who wants LINE, and has it.
    fn of_user(line: i32) -> Option<Self> {
        let server = Server::of_system()?;
        let own = server.serial(line)?;
        let over = Arc::new(AtomicBool::new(false));
        let ends = Arc::clone(&over);
        let watch = std::thread::spawn(move || {
            let mut last = None;
            let mut chosen = server.in_front() == Some(own);
            let mut sent_back = SentBack::default();
            while !ends.load(Ordering::SeqCst) {
                match server.in_front() {
                    Some(now) if now == own => {
                        chosen = chosen
                            || just_chose()
                            || !sent_back.once_more(Instant::now(), last_saved());
                        if let Some((other, window)) = last.filter(|_| !chosen) {
                            server.put_in_front(other, window);
                        }
                    }
                    Some(now) => {
                        chosen = false;
                        sent_back.is_away();
                        if last.is_none_or(|(other, _)| other != now) {
                            last = Some((now, front_window(line)));
                        }
                    }
                    None => {}
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Some(Self {
            over,
            watch: Some(watch),
            saves: false,
        })
    }

    /// Windows LINE opens meanwhile are moved to the display `aside`.
    fn of_others(line: i32, aside: Option<Frame>) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let front = front_process().filter(|front| *front != line);
        let watch = front.map(|front| {
            let over = Arc::clone(&over);
            let pids = (line, front);
            std::thread::spawn(move || {
                // SAFETY: each makes a reference of its own, for this thread.
                let apps = unsafe {
                    (
                        Cf::new(AXUIElementCreateApplication(line)),
                        Cf::new(AXUIElementCreateApplication(front)),
                    )
                };
                let (Some(line), Some(front)) = apps else {
                    return;
                };
                // The window server tells at once who is in front, and changes it in hundredths
                // of a second; asking the apps takes some tenths.
                if let Some(server) = Server::of_system()
                    && let (Some(a), Some(b)) = (server.serial(pids.0), server.serial(pids.1))
                {
                    // Who was in front last beside LINE: the user may go on to another app
                    // meanwhile, and is not taken back from it.
                    let mut last = (b, front_window(pids.0));
                    while !over.load(Ordering::SeqCst) {
                        let now = server.in_front();
                        if let Some(other) = now.filter(|now| *now != a && *now != last.0) {
                            last = (other, front_window(pids.0));
                        }
                        if now == Some(a) {
                            server.put_in_front(last.0, last.1);
                            if let Some(aside) = aside {
                                put_windows(&line, aside);
                            }
                        }
                        std::thread::sleep(Duration::from_millis(4));
                    }
                    return;
                }
                while !over.load(Ordering::SeqCst) {
                    if flag(line.0, "AXFrontmost") {
                        set_flag(front.0, "AXFrontmost", true);
                        if let Some(aside) = aside {
                            put_windows(&line, aside);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            })
        });
        Self {
            over,
            watch,
            saves: true,
        }
    }
}

/// Move to a display whatever windows of LINE's are not on it. (Those of a few points, unseen,
/// stay.)
fn put_windows(line: &Cf, display: Frame) {
    let windows = attribute(line.0, "AXWindows").map(|all| elements(&all));
    for window in windows.unwrap_or_default() {
        let place = frame_of(window.0);
        let on_it = place.x >= display.x
            && place.x < display.x + display.width
            && place.y >= display.y
            && place.y < display.bottom();
        if place.width > 50.0 && !on_it {
            let to = Pair {
                a: display.x + MARGIN,
                b: display.y + MARGIN,
            };
            put_at(window.0, to);
        }
    }
}

/// The number of the foremost ordinary window that is not LINE's; 0 where there is none.
fn front_window(line: i32) -> u32 {
    windows_on_screen()
        .into_iter()
        .find(|window| window.layer == 0 && window.process != line && window.frame.width > 50.0)
        .and_then(|window| u32::try_from(window.number).ok())
        .unwrap_or(0)
}

/// The process whose ordinary window is the front one.
fn front_process() -> Option<i32> {
    windows_on_screen()
        .into_iter()
        .find(|window| window.layer == 0)
        .map(|window| window.process)
}

impl Drop for KeptFront {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        if let Some(watch) = self.watch.take() {
            let _ = watch.join();
        }
        if self.saves
            && let Ok(mut at) = SAVED.lock()
        {
            *at = Some(Instant::now());
        }
    }
}

/// The folders a panel for saving may save into: the one its columns show open, else those the
/// system offers by itself.
fn places_of_panel(panel: &Cf) -> Vec<PathBuf> {
    let mut all = Vec::new();
    below(panel, 0, &mut all);
    // The columns lie in frames within frames; what they list is not asked for, it may be much.
    let mut lists = Vec::new();
    let mut frames: Vec<Cf> = (all.into_iter())
        .filter(|part| text_attribute(part.0, "AXRole") == "AXBrowser")
        .collect();
    while let Some(frame) = frames.pop() {
        let children = attribute(frame.0, "AXChildren").map(|all| elements(&all));
        // (The last is taken out first.)
        for child in children.unwrap_or_default().into_iter().rev() {
            match text_attribute(child.0, "AXRole").as_str() {
                "AXScrollArea" => frames.push(child),
                "AXList" => lists.push(child),
                _ => {}
            }
        }
    }
    let open = (lists.iter().rev())
        .filter_map(|list| {
            let chosen = attribute(list.0, "AXSelectedChildren")?;
            elements(&chosen).into_iter().find_map(|one| {
                let parts = attribute(one.0, "AXChildren")?;
                (elements(&parts).iter()).find_map(|part| path_of(&attribute(part.0, "AXURL")?))
            })
        })
        .find(|path| path.is_dir());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let usual = home.into_iter().flat_map(|home| {
        ["Downloads", "Documents", "Desktop", "Pictures", "Movies"].map(|name| home.join(name))
    });
    open.into_iter().chain(usual).collect()
}

/// What is chosen in a panel that shows a folder as a list.
fn chosen_in_list(panel: &Cf) -> Option<PathBuf> {
    fn address(part: &Cf, depth: usize) -> Option<PathBuf> {
        if let Some(path) = attribute(part.0, "AXURL").and_then(|at| path_of(&at)) {
            return Some(path);
        }
        let parts = attribute(part.0, "AXChildren").filter(|_| depth < 3)?;
        (elements(&parts).iter()).find_map(|part| address(part, depth + 1))
    }
    let mut all = Vec::new();
    below(panel, 0, &mut all);
    let areas = (all.iter()).filter(|part| text_attribute(part.0, "AXRole") == "AXScrollArea");
    areas
        .filter_map(|area| attribute(area.0, "AXChildren"))
        .flat_map(|parts| elements(&parts))
        .filter(|part| text_attribute(part.0, "AXIdentifier") == "ListView")
        .find_map(|list| {
            let rows = attribute(list.0, "AXSelectedRows")?;
            (elements(&rows).iter()).find_map(|row| address(row, 0))
        })
}

/// Where a file lies, by the address the system has for it.
fn path_of(address: &Cf) -> Option<PathBuf> {
    // (It may be an address by number.)
    // SAFETY: the address is a live object, checked to be one of a file.
    let address = unsafe {
        if CFGetTypeID(address.0) != CFURLGetTypeID() {
            return None;
        }
        Cf::new(CFURLCreateFilePathURL(
            std::ptr::null(),
            address.0,
            std::ptr::null_mut(),
        ))?
    };
    let mut path = [0u8; 4096];
    // SAFETY: the address is live; the system writes at most as much as there is room for, and
    // ends it with a zero.
    let told = unsafe { CFURLGetFileSystemRepresentation(address.0, 1, path.as_mut_ptr(), 4096) };
    if told == 0 {
        return None;
    }
    let end = path.iter().position(|byte| *byte == 0)?;
    Some(PathBuf::from(OsStr::from_bytes(&path[..end])))
}

/// The file of this name, whatever its ending.
fn named_in(folder: &Path, name: &str) -> Option<PathBuf> {
    (std::fs::read_dir(folder).ok()?.flatten())
        .map(|entry| entry.path())
        .find(|path| path.is_file() && path.file_stem().is_some_and(|stem| stem == name))
}

/// The file of this name as the system's own search knows it.
fn found(name: &str) -> Option<PathBuf> {
    known(name).into_iter().find(|path| path.is_file())
}

/// What is called this, whatever its ending, as the system's own search knows it.
fn known(name: &str) -> Vec<PathBuf> {
    let told = std::process::Command::new("/usr/bin/mdfind")
        .args(["-name", name])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    told.map_or(Vec::new(), |told| {
        (String::from_utf8_lossy(&told.stdout).lines())
            .map(PathBuf::from)
            .filter(|path| path.file_stem().is_some_and(|stem| stem == name))
            .collect()
    })
}

/// A name nothing else has.
fn alone(name: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{name}-{}-{now}", std::process::id())
}

/// Move a file LINE saved to where it is wanted.
fn take_over(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_err() {
        // Another disk.
        std::fs::copy(from, to).context("the file LINE saved could not be taken over")?;
        std::fs::remove_file(from)?;
    }
    Ok(())
}

/// Move the files LINE saved of one row to where they are wanted, the newest first.
fn taken_over(
    files: &[(Vec<u64>, PathBuf, u64)],
    folder: &Path,
    name: &str,
) -> Result<Vec<PathBuf>> {
    let mut saved = Vec::new();
    for (at, (_, from, _)) in files.iter().rev().enumerate() {
        let mut target = folder.join(if at == 0 {
            name.to_string()
        } else {
            format!("{name}-{at}")
        });
        if let Some(ending) = from.extension() {
            target.set_extension(ending);
        }
        take_over(from, &target)?;
        saved.push(target);
    }
    Ok(saved)
}

/// The folder of the downloads, where LINE saves what it asks no place for.
fn downloads() -> Option<PathBuf> {
    let place = PathBuf::from(std::env::var_os("HOME")?).join("Downloads");
    place.is_dir().then_some(place)
}

fn names_in(folder: &Path) -> std::io::Result<std::collections::HashSet<std::ffi::OsString>> {
    std::fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

fn is_since(path: &Path, then: std::time::SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|about| about.created())
        .is_ok_and(|born| born >= then)
}

/// Whether macOS has noted that LINE saved this file.
fn is_of_line(path: &Path) -> bool {
    let told = std::process::Command::new("/usr/bin/xattr")
        .args(["-p", "com.apple.quarantine"])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    told.is_ok_and(|told| told.stdout.split(|byte| *byte == b';').nth(2) == Some(b"LINE"))
}

/// The folder a file of LINE's came into since `then`, as the search of macOS knows it.
fn saved_elsewhere(then: std::time::SystemTime) -> Option<PathBuf> {
    let past = then.elapsed().ok()?.as_secs() + 1;
    let told = std::process::Command::new("/usr/bin/mdfind")
        .arg(format!("kMDItemFSCreationDate >= $time.now(-{past})"))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    (String::from_utf8_lossy(&told.stdout).lines())
        .map(PathBuf::from)
        .find(|path| path.is_file() && is_since(path, then) && is_of_line(path))?
        .parent()
        .map(Path::to_path_buf)
}

/// The files of a folder in the order of the numbers LINE gives them ("892220_0.jpg"), each
/// with its size. What is hidden is left out.
fn files_in(folder: &Path) -> Vec<(Vec<u64>, PathBuf, u64)> {
    let mut files: Vec<(Vec<u64>, PathBuf, u64)> = (std::fs::read_dir(folder).into_iter())
        .flatten()
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|entry| {
            let size = entry.metadata().ok().filter(|about| about.is_file())?.len();
            let path = entry.path();
            let numbers = (path.file_stem()?.to_string_lossy())
                .split(|letter: char| !letter.is_ascii_digit())
                .filter_map(|number| number.parse().ok())
                .collect();
            Some((numbers, path, size))
        })
        .collect();
    files.sort();
    files
}

/// Move a window.
pub(super) fn put_at(window: CfRef, to: Pair) -> bool {
    let name = Cf::string("AXPosition");
    // SAFETY: the point is read while the value is made; all objects are live.
    unsafe {
        Cf::new(AXValueCreate(AX_VALUE_POINT, (&raw const to).cast()))
            .is_some_and(|at| AXUIElementSetAttributeValue(window, name.0, at.0) == 0)
    }
}

/// Where an element is now.
pub(super) fn frame_of(element: CfRef) -> Frame {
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
    fn a_user_who_wants_line_has_it() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // Nothing was saved, or long ago: it is not LINE itself.
        assert!(!SentBack::default().once_more(at(0), None));
        assert!(!SentBack::default().once_more(at(11_000), Some(start)));
        // It comes twice after it has saved something, and is sent back each time.
        let mut sent = SentBack::default();
        assert!(sent.once_more(at(100), Some(start)));
        assert!(sent.once_more(at(110), Some(start)));
        sent.is_away();
        assert!(sent.once_more(at(400), Some(start)));
        sent.is_away();
        assert!(!sent.once_more(at(900), Some(start)));
    }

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
