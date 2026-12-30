//! LINE for Mac, read through the accessibility interface of macOS.
//!
//! The program that runs this needs the user's permission under System Settings → Privacy &
//! Security → Accessibility. LINE's window may be covered by other windows, but it has to be
//! open: a closed window has nothing to read.

use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

type CfRef = *const c_void;
const UTF8: u32 = 0x0800_0100;
const AX_VALUE_POINT: u32 = 1;
const AX_VALUE_SIZE: u32 = 2;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Pair {
    a: f64,
    b: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CfRef;
    static kCFBooleanFalse: CfRef;
    fn CFRelease(cf: CfRef);
    fn CFRetain(cf: CfRef) -> CfRef;
    fn CFGetTypeID(cf: CfRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFStringCreateWithCString(alloc: CfRef, text: *const c_char, encoding: u32) -> CfRef;
    fn CFStringGetLength(text: CfRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(text: CfRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetValue(number: CfRef, kind: isize, out: *mut c_void) -> u8;
    fn CFBooleanGetValue(boolean: CfRef) -> u8;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> CfRef;
    fn AXUIElementCreateSystemWide() -> CfRef;
    fn AXUIElementGetPid(element: CfRef, pid: *mut i32) -> i32;
    fn AXUIElementCopyElementAtPosition(app: CfRef, x: f32, y: f32, element: *mut CfRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CfRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: CfRef, attribute: CfRef, value: *mut CfRef) -> i32;
    fn AXUIElementCopyActionNames(element: CfRef, names: *mut CfRef) -> i32;
    fn AXUIElementCopyAttributeNames(element: CfRef, names: *mut CfRef) -> i32;
    fn AXUIElementPerformAction(element: CfRef, action: CfRef) -> i32;
    fn AXUIElementSetAttributeValue(element: CfRef, attribute: CfRef, value: CfRef) -> i32;
    fn AXValueGetValue(value: CfRef, kind: u32, out: *mut c_void) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGWindowOwnerPID: CfRef;
    static kCGWindowNumber: CfRef;
    static kCGWindowLayer: CfRef;
    static kCGWindowBounds: CfRef;
    fn CGRectMakeWithDictionaryRepresentation(dictionary: CfRef, rect: *mut [Pair; 2]) -> u8;
    fn CGEventCreateMouseEvent(source: CfRef, kind: u32, at: Pair, button: u32) -> CfRef;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CfRef;
    fn CGSessionCopyCurrentDictionary() -> CfRef;
    fn CGEventCreateScrollWheelEvent2(
        source: CfRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> CfRef;
    fn CGEventSetLocation(event: CfRef, location: Pair);
    fn CGEventSetIntegerValueField(event: CfRef, field: u32, value: i64);
    fn CGEventCreateKeyboardEvent(source: CfRef, key: u16, down: bool) -> CfRef;
    fn CGEventSetFlags(event: CfRef, flags: u64);
    fn CGEventPostToPid(pid: i32, event: CfRef);
    fn CGEventPost(tap: u32, event: CfRef);
    fn CGWarpMouseCursorPosition(position: Pair) -> i32;
}

/// Where an event enters so that it reaches whatever has the keyboard.
const SESSION_TAP: u32 = 1;
/// Scroll by pixels.
const SCROLL_UNIT_PIXEL: u32 = 0;
/// The fields of a mouse event that name the window it is meant for.
/// The field of a mouse event that says which click of several in a row it is.
const FIELD_CLICK_COUNT: u32 = 1;
const MOUSE_LEFT_DOWN: u32 = 1;
const MOUSE_LEFT_UP: u32 = 2;
const MOUSE_RIGHT_DOWN: u32 = 3;
const MOUSE_RIGHT_UP: u32 = 4;
const FIELD_WINDOW_UNDER_POINTER: u32 = 91;
const FIELD_WINDOW_THAT_CAN_HANDLE: u32 = 92;
/// `kCFNumberSInt64Type`
const NUMBER_I64: isize = 4;

/// An owned Core Foundation object.
struct Cf(CfRef);

impl Cf {
    fn new(raw: CfRef) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw))
    }

    fn string(text: &str) -> Self {
        let c = CString::new(text).expect("attribute names hold no NUL");
        // SAFETY: `c` is a valid C string for the duration of the call; the result is owned.
        Self(unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an object this value owns one reference of.
        unsafe { CFRelease(self.0) }
    }
}

fn to_string(raw: CfRef) -> Option<String> {
    // SAFETY: `raw` is a live Core Foundation object; the buffer is as large as CF asks for.
    unsafe {
        if raw.is_null() || CFGetTypeID(raw) != CFStringGetTypeID() {
            return None;
        }
        let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(raw), UTF8) + 1;
        let mut buffer = vec![0u8; size as usize];
        if CFStringGetCString(raw, buffer.as_mut_ptr().cast(), size, UTF8) == 0 {
            return None;
        }
        let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
        buffer.truncate(end);
        String::from_utf8(buffer).ok()
    }
}

fn attribute(element: CfRef, name: &str) -> Option<Cf> {
    let name = Cf::string(name);
    let mut value: CfRef = std::ptr::null();
    // SAFETY: both are live objects; on success `value` is an object the caller owns.
    let err = unsafe { AXUIElementCopyAttributeValue(element, name.0, &mut value) };
    if err == 0 { Cf::new(value) } else { None }
}

fn text_attribute(element: CfRef, name: &str) -> String {
    attribute(element, name)
        .and_then(|value| to_string(value.0))
        .unwrap_or_default()
}

fn pair_attribute(element: CfRef, name: &str, kind: u32) -> Pair {
    let mut pair = Pair::default();
    if let Some(value) = attribute(element, name) {
        // SAFETY: `pair` has the layout of both CGPoint and CGSize; a value of another kind
        // leaves it untouched and returns false.
        unsafe { AXValueGetValue(value.0, kind, (&raw mut pair).cast()) };
    }
    pair
}

/// The elements of an array attribute, each retained.
fn elements(array: &Cf) -> Vec<Cf> {
    // SAFETY: the array is live; every item is retained before the array can go away.
    unsafe {
        if CFGetTypeID(array.0) != CFArrayGetTypeID() {
            return Vec::new();
        }
        (0..CFArrayGetCount(array.0))
            .filter_map(|i| Cf::new(CFRetain(CFArrayGetValueAtIndex(array.0, i))))
            .collect()
    }
}

fn names(array: Option<Cf>) -> Vec<String> {
    let Some(array) = array else {
        return Vec::new();
    };
    // SAFETY: as in `elements`; the strings are only read while the array lives.
    unsafe {
        if CFGetTypeID(array.0) != CFArrayGetTypeID() {
            return Vec::new();
        }
        (0..CFArrayGetCount(array.0))
            .filter_map(|i| to_string(CFArrayGetValueAtIndex(array.0, i)))
            .collect()
    }
}

fn role_of(native: &str) -> Role {
    match native {
        "AXWindow" => Role::Window,
        "AXList" | "AXTable" | "AXOutline" => Role::List,
        "AXRow" | "AXCell" => Role::Row,
        "AXStaticText" => Role::Text,
        "AXButton" | "AXRadioButton" | "AXCheckBox" | "AXMenuButton" | "AXPopUpButton" => {
            Role::Button
        }
        "AXTextField" | "AXTextArea" | "AXSearchField" => Role::Edit,
        _ => Role::Other,
    }
}

/// How far apart the points are at which a list is asked for its rows; less than a row is high.
const ROW_PROBE_STEP: f64 = 12.0;
/// How far across the list a row is asked for, as parts of its width.
const PROBE_ACROSS: [f64; 3] = [0.4, 0.85, 0.12];

/// Deeper than LINE's screens go; a guard against a tree that points back into itself.
const MAX_DEPTH: usize = 40;

/// LINE for Mac.
pub struct MacLine {
    app: Cf,
    pid: i32,
    /// The elements of the latest reading, by handle.
    handles: Vec<Cf>,
    /// The lists of the latest reading of the window.
    lists: Vec<(Frame, Cf)>,
    /// The app that was in front before LINE was brought forward, to put it back.
    was_in_front: Option<Cf>,
    /// Where pictures of the rows are kept with what LINE tells of them, if asked for.
    pieces: Option<crate::pieces::Pieces>,
    /// For each list, by where its left edge is: whether its rows are found by asking the
    /// list itself at points (else by asking the app).
    ways: Vec<(f64, bool)>,
}

fn set_flag(element: CfRef, name: &str, on: bool) -> bool {
    let name = Cf::string(name);
    // SAFETY: all are live objects; the booleans are constants of the system.
    let value = unsafe { if on { kCFBooleanTrue } else { kCFBooleanFalse } };
    unsafe { AXUIElementSetAttributeValue(element, name.0, value) == 0 }
}

/// The number the window server knows the process's largest ordinary window by.
fn window_number(pid: i32) -> Option<i64> {
    // SAFETY: the list is an owned array of dictionaries that live as long as it does; the keys
    // are constants of the system and the values are read as numbers only if present.
    unsafe {
        let list = Cf::new(CGWindowListCopyWindowInfo(0, 0))?;
        let number = |dictionary: CfRef, key: CfRef| {
            let value = CFDictionaryGetValue(dictionary, key);
            let mut out: i64 = 0;
            (!value.is_null() && CFNumberGetValue(value, NUMBER_I64, (&raw mut out).cast()) != 0)
                .then_some(out)
        };
        (0..CFArrayGetCount(list.0))
            .map(|i| CFArrayGetValueAtIndex(list.0, i))
            .filter(|w| {
                number(*w, kCGWindowOwnerPID) == Some(i64::from(pid))
                    && number(*w, kCGWindowLayer) == Some(0)
            })
            .filter_map(|w| number(w, kCGWindowNumber))
            .next()
    }
}

/// The app that has the keyboard, unless it is the given process.
fn app_in_front(except: i32) -> Option<Cf> {
    // SAFETY: creates an owned reference to the system-wide accessibility object.
    let system = Cf::new(unsafe { AXUIElementCreateSystemWide() })?;
    let app = attribute(system.0, "AXFocusedApplication")?;
    let mut pid = 0;
    // SAFETY: `app` is a live accessibility element and `pid` a valid place to write to.
    unsafe { AXUIElementGetPid(app.0, &mut pid) };
    (pid != except).then_some(app)
}

/// A file LINE has fetched already, copied into `folder` under `name` with its own ending.
/// For such a file LINE offers no "save as", only to show the folder it put it in: the
/// downloads folder of the user, under the name it was sent as. A file of that name there is
/// taken for it only if it was written on the day the message was sent or later; a file put
/// there before cannot be the one LINE fetched.
fn fetched_file(
    sent_as: &str,
    not_before: chrono::NaiveDate,
    folder: &Path,
    name: &str,
) -> Option<PathBuf> {
    // A name and nothing else: what a message says must not point anywhere.
    let plain = Path::new(sent_as).file_name()?.to_str()?;
    if plain != sent_as || sent_as.starts_with('.') {
        return None;
    }
    let found = PathBuf::from(std::env::var_os("HOME")?)
        .join("Downloads")
        .join(plain);
    let about = std::fs::metadata(&found).ok()?;
    let written: chrono::DateTime<chrono::Local> = about.modified().ok()?.into();
    if !about.is_file() || written.date_naive() < not_before {
        return None;
    }
    let kept = match found.extension() {
        Some(ending) => folder.join(name).with_extension(ending),
        None => folder.join(name),
    };
    std::fs::copy(&found, &kept).ok()?;
    Some(kept)
}

/// Whether the screen of this Mac is locked. Behind a locked screen no app tells what its
/// windows show and none takes a click or a key: every question waits until it times out.
fn screen_is_locked() -> bool {
    // SAFETY: returns an owned dictionary about this login session, or null where there is
    // none (a program started over the network).
    let Some(session) = Cf::new(unsafe { CGSessionCopyCurrentDictionary() }) else {
        return false;
    };
    let key = Cf::string("CGSSessionScreenIsLocked");
    // SAFETY: both are live; the value is borrowed from the dictionary, which outlives its
    // use here, and where the key is there it is a boolean.
    unsafe {
        let locked = CFDictionaryGetValue(session.0, key.0);
        !locked.is_null() && CFBooleanGetValue(locked) != 0
    }
}

impl MacLine {
    /// Find the running LINE app.
    pub fn connect() -> Result<Self> {
        if screen_is_locked() {
            bail!(
                "The screen of this Mac is locked, and behind a locked screen LINE cannot be \
                 read. Unlock it, and keep it from locking while backups run"
            );
        }
        // SAFETY: takes no arguments and only reads the permission state.
        if unsafe { AXIsProcessTrusted() } == 0 {
            bail!(
                "macOS has not allowed this program to read other apps' windows. Allow it under \
                 System Settings → Privacy & Security → Accessibility, then try again"
            );
        }
        let pid = line_pid().context("LINE for Mac is not running")?;
        // SAFETY: creates an owned reference to the app's accessibility object; a wrong pid only
        // makes later calls fail.
        let app = Cf::new(unsafe { AXUIElementCreateApplication(pid) })
            .context("could not open LINE's accessibility object")?;
        // SAFETY: `app` is live. A busy LINE must not hang the reader for good.
        unsafe { AXUIElementSetMessagingTimeout(app.0, 10.0) };
        Ok(Self {
            app,
            pid,
            handles: Vec::new(),
            lists: Vec::new(),
            was_in_front: None,
            pieces: crate::pieces::Pieces::from_env(),
            ways: Vec::new(),
        })
    }

    fn main_window(&self) -> Result<Cf> {
        if let Some(window) = attribute(self.app.0, "AXMainWindow") {
            return Ok(window);
        }
        // Without a main window, the largest one: LINE also has small helper windows.
        let windows = attribute(self.app.0, "AXWindows")
            .map(|array| elements(&array))
            .unwrap_or_default();
        windows
            .into_iter()
            .max_by(|a, b| {
                let area = |w: &Cf| {
                    let size = pair_attribute(w.0, "AXSize", AX_VALUE_SIZE);
                    size.a * size.b
                };
                area(a).total_cmp(&area(b))
            })
            .context("LINE has no open window. Open LINE's main window and leave it open")
    }

    fn node(&mut self, element: Cf, depth: usize) -> Node {
        let raw = element.0;
        let mut native_role = text_attribute(raw, "AXRole");
        if native_role.is_empty() && std::env::var_os("GLB_READER_TRACE").is_some() {
            let name = Cf::string("AXRole");
            let mut value: CfRef = std::ptr::null();
            // SAFETY: as in `attribute`; a value that does come back is released.
            let err = unsafe { AXUIElementCopyAttributeValue(raw, name.0, &mut value) };
            drop(Cf::new(value));
            let mut names: CfRef = std::ptr::null();
            // SAFETY: as in `attributes`.
            let err2 = unsafe { AXUIElementCopyAttributeNames(raw, &mut names) };
            native_role = format!("!{err}/{err2}:{:?}", crate::macos::names(Cf::new(names)));
        }
        let mut label = text_attribute(raw, "AXTitle");
        if label.is_empty() {
            label = text_attribute(raw, "AXDescription");
        }
        let position = pair_attribute(raw, "AXPosition", AX_VALUE_POINT);
        let size = pair_attribute(raw, "AXSize", AX_VALUE_SIZE);
        // A list's rows are not read here: see `rows_in_view`.
        let children = if depth < MAX_DEPTH && role_of(&native_role) != Role::List {
            attribute(raw, "AXChildren")
                .map(|array| elements(&array))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let value = text_attribute(raw, "AXValue");
        if role_of(&native_role) == Role::List {
            // SAFETY: `raw` is live; the list is kept under a reference of its own.
            if let Some(list) = Cf::new(unsafe { CFRetain(raw) }) {
                let frame = Frame {
                    x: position.a,
                    y: position.b,
                    width: size.a,
                    height: size.b,
                };
                self.lists.push((frame, list));
            }
        }
        let handle = self.handles.len();
        self.handles.push(element);
        Node {
            role: role_of(&native_role),
            native_role,
            label,
            value,
            frame: Frame {
                x: position.a,
                y: position.b,
                width: size.a,
                height: size.b,
            },
            handle,
            children: children
                .into_iter()
                .map(|child| self.node(child, depth + 1))
                .collect(),
        }
    }

    /// The rows in view, found by asking what is at a point, down the list.
    fn rows_by_probing(&mut self, list: Frame) -> Vec<Node> {
        let at = std::env::var("GLB_READER_PROBE_X")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.4);
        let x = (list.x + list.width * at) as f32;
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let mut rows: Vec<Node> = Vec::new();
        let mut y = list.y + 3.0;
        while y < list.bottom() - 1.0 {
            let mut raw: CfRef = std::ptr::null();
            // SAFETY: `app` is live; on success `raw` is an element the caller owns.
            let err =
                unsafe { AXUIElementCopyElementAtPosition(self.app.0, x, y as f32, &mut raw) };
            let found = if err == 0 { Cf::new(raw) } else { None };
            let Some(element) = found else {
                y += ROW_PROBE_STEP;
                continue;
            };
            let node = self.node(element, MAX_DEPTH - 2);
            let below = node.frame.bottom();
            if trace {
                eprintln!("  at {y:.0}: {} {:?}", node.native_role, node.frame);
            }
            let is_new = rows
                .last()
                .is_none_or(|last| (last.frame.y - node.frame.y).abs() > 0.5);
            // A point between rows answers with the pane around them.
            let is_row = matches!(node.role, Role::Row | Role::Button | Role::Text);
            let is_row = is_row && node.frame.height > 1.0;
            if is_new && is_row {
                rows.push(node);
            }
            y = if is_row && below > y {
                below + 2.0
            } else {
                y + ROW_PROBE_STEP
            };
        }
        rows
    }

    /// The rows in view, found by asking the list itself what is at a point, down the list.
    ///
    /// Newer versions of LINE answer a point over a message with the pane around the list
    /// when the app is asked; the list still answers with what the row holds. The list is
    /// never asked for its rows, nor a row for what is around it: LINE keeps what it told of
    /// a row, and once the list has moved, a row that was asked that way answers nothing any
    /// more, at a point or otherwise, until LINE is started again.
    fn rows_at_points(&mut self, list: Frame) -> Vec<Node> {
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        let Some(from) = self
            .lists
            .iter()
            .min_by(|a, b| near(&a.0).total_cmp(&near(&b.0)))
            // SAFETY: the element is live; retaining gives a reference this function owns.
            .and_then(|(_, element)| Cf::new(unsafe { CFRetain(element.0) }))
        else {
            return Vec::new();
        };
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let mut rows: Vec<Node> = Vec::new();
        let mut silent = 0;
        let mut y = list.y + 3.0;
        while y < list.bottom() - 1.0 {
            let mut next = y + ROW_PROBE_STEP;
            for across in PROBE_ACROSS {
                let x = (list.x + list.width * across) as f32;
                let mut raw: CfRef = std::ptr::null();
                // SAFETY: `from` is live; on success `raw` is an element the caller owns.
                let err =
                    unsafe { AXUIElementCopyElementAtPosition(from.0, x, y as f32, &mut raw) };
                let Some(element) = (err == 0).then(|| Cf::new(raw)).flatten() else {
                    continue;
                };
                let top = pair_attribute(element.0, "AXPosition", AX_VALUE_POINT).b;
                let high = pair_attribute(element.0, "AXSize", AX_VALUE_SIZE).b;
                let native = text_attribute(element.0, "AXRole");
                if native.is_empty() {
                    silent += 1;
                }
                let is_row = matches!(role_of(&native), Role::Row | Role::Button | Role::Text)
                    && high > 1.0
                    && top <= y
                    && y < top + high;
                if is_row {
                    let is_new = rows
                        .last()
                        .is_none_or(|last| (last.frame.y - top).abs() > 0.5);
                    if is_new {
                        rows.push(self.node(element, MAX_DEPTH - 2));
                    }
                    next = top + high + 2.0;
                    break;
                }
            }
            y = next;
        }
        if trace {
            eprintln!(
                "  points told {} rows; {silent} answers were of rows gone",
                rows.len()
            );
        }
        rows
    }

    fn element(&self, handle: usize) -> Result<CfRef> {
        self.handles
            .get(handle)
            .map(|cf| cf.0)
            .context("that element is from an older reading of the screen")
    }

    /// What the system says can be done with an element, for diagnosis.
    pub fn actions(&self, handle: usize) -> Result<Vec<String>> {
        let element = self.element(handle)?;
        let mut raw: CfRef = std::ptr::null();
        // SAFETY: `element` is live; on success `raw` is an array the caller owns.
        unsafe { AXUIElementCopyActionNames(element, &mut raw) };
        Ok(names(Cf::new(raw)))
    }

    /// Which attributes an element has, for diagnosis.
    pub fn attributes(&self, handle: usize) -> Result<Vec<String>> {
        let element = self.element(handle)?;
        let mut raw: CfRef = std::ptr::null();
        // SAFETY: as in `actions`.
        unsafe { AXUIElementCopyAttributeNames(element, &mut raw) };
        Ok(names(Cf::new(raw)))
    }

    /// Press a mouse button at a place on the screen, once or twice, and let it go: for what
    /// LINE only does when it is clicked (showing a photo, the menu of a message).
    pub fn click(&self, x: f64, y: f64, twice: bool, right: bool) -> Result<()> {
        let (down, up, button) = if right {
            (MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP, 1)
        } else {
            (MOUSE_LEFT_DOWN, MOUSE_LEFT_UP, 0)
        };
        let at = Pair { a: x, b: y };
        for count in 1..=if twice { 2 } else { 1 } {
            for kind in [down, up] {
                // SAFETY: creates an owned event, or null.
                let event =
                    Cf::new(unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, at, button) })
                        .context("could not create a mouse event")?;
                // SAFETY: `event` is live; posting copies it.
                unsafe {
                    CGEventSetIntegerValueField(event.0, FIELD_CLICK_COUNT, count);
                    CGEventPost(SESSION_TAP, event.0);
                }
                pause(40);
            }
        }
        Ok(())
    }

    /// Every window of the app other than the main one: menus, dialogs.
    pub fn read_other_windows(&mut self) -> Vec<Node> {
        let main = self.main_window().ok();
        let main_frame = main.as_ref().map(|w| {
            (
                pair_attribute(w.0, "AXPosition", AX_VALUE_POINT).a,
                pair_attribute(w.0, "AXSize", AX_VALUE_SIZE).a,
            )
        });
        let mut found = Vec::new();
        // The panel that asks where to save a file belongs to a helper process of the system.
        for pid in save_panel_pids() {
            // SAFETY: as in `connect`.
            let Some(helper) = Cf::new(unsafe { AXUIElementCreateApplication(pid) }) else {
                continue;
            };
            let windows = attribute(helper.0, "AXWindows")
                .map(|array| elements(&array))
                .unwrap_or_default();
            for window in windows {
                found.push(self.node(window, 0));
            }
        }
        // SAFETY: creates an owned reference to the system-wide accessibility object.
        let system = Cf::new(unsafe { AXUIElementCreateSystemWide() });
        let focused = [
            attribute(self.app.0, "AXFocusedWindow"),
            system
                .as_ref()
                .and_then(|system| attribute(system.0, "AXFocusedUIElement"))
                .and_then(|element| attribute(element.0, "AXWindow")),
        ];
        for window in focused.into_iter().flatten() {
            let frame = (
                pair_attribute(window.0, "AXPosition", AX_VALUE_POINT).a,
                pair_attribute(window.0, "AXSize", AX_VALUE_SIZE).a,
            );
            if Some(frame) != main_frame {
                found.push(self.node(window, 0));
            }
        }
        for name in ["AXWindows", "AXChildren"] {
            let windows = attribute(self.app.0, name)
                .map(|array| elements(&array))
                .unwrap_or_default();
            for window in windows {
                let frame = (
                    pair_attribute(window.0, "AXPosition", AX_VALUE_POINT).a,
                    pair_attribute(window.0, "AXSize", AX_VALUE_SIZE).a,
                );
                let role = text_attribute(window.0, "AXRole");
                if Some(frame) == main_frame || role == "AXMenuBar" {
                    continue;
                }
                found.push(self.node(window, 0));
            }
        }
        found
    }

    /// Press a key in LINE, with the Command (`0x10_0000`) or Shift (`0x2_0000`) key held if
    /// `flags` says so. The key goes straight to LINE, whichever app is in front.
    pub fn key(&self, code: u16, flags: u64, to_front: bool) -> Result<()> {
        for down in [true, false] {
            // SAFETY: creates an owned event, or null; posting copies it.
            let event =
                Cf::new(unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), code, down) })
                    .context("could not create a key event")?;
            unsafe {
                CGEventSetFlags(event.0, flags);
                if to_front {
                    CGEventPost(SESSION_TAP, event.0);
                } else {
                    CGEventPostToPid(self.pid, event.0);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        Ok(())
    }

    /// A text attribute of an element, empty if it has none. For diagnosis.
    pub fn text_of(&self, handle: usize, name: &str) -> String {
        self.element(handle)
            .map(|element| text_attribute(element, name))
            .unwrap_or_default()
    }

    /// Put text into a field.
    pub fn set_value(&self, handle: usize, text: &str) -> Result<()> {
        let element = self.element(handle)?;
        let name = Cf::string("AXValue");
        let value = Cf::string(text);
        // SAFETY: all three are live objects.
        let err = unsafe { AXUIElementSetAttributeValue(element, name.0, value.0) };
        if err != 0 {
            bail!("the field did not take the text (accessibility error {err})");
        }
        Ok(())
    }

    /// The state of the app and its window, for diagnosis.
    pub fn window_state(&self) -> String {
        let flag = |element: CfRef, name: &str| match attribute(element, name) {
            // SAFETY: only compares the pointer with the system's constant.
            Some(value) => (value.0 == unsafe { kCFBooleanTrue }).to_string(),
            None => "?".to_string(),
        };
        let window = self.main_window().ok();
        let of_window = |name: &str| window.as_ref().map_or("?".to_string(), |w| flag(w.0, name));
        format!(
            "app hidden={} frontmost={}; window minimized={} main={}",
            flag(self.app.0, "AXHidden"),
            flag(self.app.0, "AXFrontmost"),
            of_window("AXMinimized"),
            of_window("AXMain"),
        )
    }

    /// Perform one of the system's actions on an element.
    pub fn perform(&self, handle: usize, action: &str) -> Result<()> {
        let element = self.element(handle)?;
        let name = Cf::string(action);
        // SAFETY: both objects are live.
        let err = unsafe { AXUIElementPerformAction(element, name.0) };
        if err != 0 {
            bail!("LINE did not accept {action} (accessibility error {err})");
        }
        Ok(())
    }
}

use crate::line::SAVE_CHAT_LABELS;

/// "Save as" in the menu of a message, in the languages LINE for Mac is shown in.
const SAVE_AS_LABELS: [&str; 6] = [
    "另存新檔",
    "另存为",
    "名前を付けて保存",
    "Save as",
    "Save As",
    "Save as...",
];
const KEY_S: u16 = 1;
const KEY_W: u16 = 13;
const KEY_G: u16 = 5;
const KEY_RETURN: u16 = 36;
const KEY_ESCAPE: u16 = 53;
const COMMAND: u64 = 0x10_0000;
const SHIFT: u64 = 0x2_0000;

fn pause(milliseconds: u64) {
    std::thread::sleep(std::time::Duration::from_millis(milliseconds));
}

/// The elements below one, parents before children. What a file browser lists is left out.
fn below(element: &Cf, depth: usize, found: &mut Vec<Cf>) {
    if depth > 12 {
        return;
    }
    let children = attribute(element.0, "AXChildren")
        .map(|array| elements(&array))
        .unwrap_or_default();
    for child in children {
        let role = text_attribute(child.0, "AXRole");
        let listing = matches!(
            role.as_str(),
            "AXBrowser" | "AXOutline" | "AXTable" | "AXList" | "AXScrollArea"
        );
        // SAFETY: `child` is live; the copy pushed is a reference of its own.
        if let Some(copy) = Cf::new(unsafe { CFRetain(child.0) }) {
            found.push(copy);
        }
        if !listing {
            below(&child, depth + 1, found);
        }
    }
}

impl MacLine {
    /// The sheet that has the keyboard, if any: the panel that asks where to save, or the small
    /// one on it that asks for a folder.
    fn sheet(&self) -> Option<Cf> {
        // The panel belongs to a helper of the system, so LINE itself may not know of it: what
        // has the keyboard on the whole screen is asked too.
        // SAFETY: creates an owned reference to the system-wide accessibility object.
        let system = Cf::new(unsafe { AXUIElementCreateSystemWide() });
        let candidates = [
            attribute(self.app.0, "AXFocusedWindow"),
            system
                .as_ref()
                .and_then(|system| attribute(system.0, "AXFocusedUIElement"))
                .and_then(|element| attribute(element.0, "AXWindow")),
        ];
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            let roles: Vec<String> = candidates
                .iter()
                .map(|c| {
                    c.as_ref()
                        .map_or("-".to_string(), |w| text_attribute(w.0, "AXRole"))
                })
                .collect();
            eprintln!("focused: {roles:?}");
        }
        candidates
            .into_iter()
            .flatten()
            .find(|window| text_attribute(window.0, "AXRole") == "AXSheet")
    }

    fn width(sheet: &Cf) -> f64 {
        pair_attribute(sheet.0, "AXSize", AX_VALUE_SIZE).a
    }

    /// Wait for a sheet; with `other_than`, for one of another width than that. The panel that
    /// asks where to save and the small one that asks for a folder are told apart that way.
    fn wait_for_sheet(&self, other_than: Option<f64>, same_as: Option<f64>) -> Option<Cf> {
        for _ in 0..30 {
            if let Some(sheet) = self.sheet() {
                let width = Self::width(&sheet);
                let fits = other_than.is_none_or(|w| (w - width).abs() > 1.0)
                    && same_as.is_none_or(|w| (w - width).abs() <= 1.0);
                if fits {
                    return Some(sheet);
                }
            }
            pause(200);
        }
        None
    }

    /// The button a sheet is confirmed with.
    fn confirm_button(sheet: &Cf) -> Option<Cf> {
        attribute(sheet.0, "AXDefaultButton").or_else(|| {
            let mut all = Vec::new();
            below(sheet, 0, &mut all);
            all.into_iter()
                .rfind(|element| text_attribute(element.0, "AXRole") == "AXButton")
        })
    }

    fn first_field(sheet: &Cf, filled: bool) -> Option<Cf> {
        let mut all = Vec::new();
        below(sheet, 0, &mut all);
        all.into_iter().find(|element| {
            text_attribute(element.0, "AXRole") == "AXTextField"
                && (!filled || !text_attribute(element.0, "AXValue").is_empty())
        })
    }

    fn put(element: &Cf, text: &str) -> bool {
        let name = Cf::string("AXValue");
        let value = Cf::string(text);
        // SAFETY: all three are live objects.
        unsafe { AXUIElementSetAttributeValue(element.0, name.0, value.0) == 0 }
    }

    fn do_press(element: &Cf) -> bool {
        let action = Cf::string("AXPress");
        // SAFETY: both objects are live.
        unsafe { AXUIElementPerformAction(element.0, action.0) == 0 }
    }

    /// Close whatever sheet is open, so that LINE is left as it was found.
    fn dismiss_sheets(&self) {
        for _ in 0..3 {
            let Some(sheet) = self.sheet() else { return };
            match attribute(sheet.0, "AXCancelButton") {
                Some(cancel) => {
                    Self::do_press(&cancel);
                }
                None => {
                    let _ = self.key(KEY_ESCAPE, 0, true);
                }
            }
            pause(500);
        }
    }

    /// Open the menu of the chat on screen and choose "save chat" in it.
    fn choose_save_chat(&mut self) -> Result<()> {
        for _ in 0..8 {
            let root = self.read()?;
            let window = crate::line::Window::of(&root);
            let more = window
                .menu_button(&root)
                .context("could not find the menu button of the chat")?;
            self.press(more)?;
            // The items of the menu take a moment to get their names, and sometimes never do
            // until the menu is opened again.
            for _ in 0..5 {
                pause(300);
                let menus = self.read_other_windows();
                let item = menus
                    .iter()
                    .flat_map(|menu| menu.walk())
                    .find(|n| SAVE_CHAT_LABELS.contains(&n.text()))
                    .map(|n| n.handle);
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    let names: Vec<String> = menus
                        .iter()
                        .flat_map(|menu| menu.walk())
                        .map(|n| format!("{}:{}", n.native_role, n.text().chars().count()))
                        .collect();
                    eprintln!("menu: found={item:?} {names:?}");
                }
                if let Some(item) = item {
                    pause(200);
                    return self.press(item);
                }
            }
            self.key(KEY_ESCAPE, 0, true)?;
            pause(400);
        }
        bail!("could not find \"Save chat\" in the menu of the chat")
    }

    fn save_open_chat(&mut self, folder: &Path, name: &str) -> Result<PathBuf> {
        self.dismiss_sheets();
        self.choose_save_chat()?;
        self.save_through_panel(folder, name)
    }

    /// Answer the panel that asks where to save, which LINE has just been asked to bring up:
    /// into `folder`, under `name`. LINE adds the ending itself; the file written is returned.
    fn save_through_panel(&mut self, folder: &Path, name: &str) -> Result<PathBuf> {
        let panel = self
            .wait_for_sheet(None, None)
            .context("LINE did not ask where to save")?;
        let panel_width = Self::width(&panel);
        // The panel opens in the folder used last. The folder is set through the panel's own
        // "go to folder", which takes a path.
        pause(500);
        self.key(KEY_G, COMMAND | SHIFT, true)?;
        let go_to = self
            .wait_for_sheet(Some(panel_width), None)
            .context("the save panel did not ask for a folder")?;
        let field = Self::first_field(&go_to, false).context("no field to put the folder into")?;
        if !Self::put(&field, &folder.to_string_lossy()) {
            bail!("the save panel did not take the folder");
        }
        pause(500);
        self.key(KEY_RETURN, 0, true)?;
        let panel = self
            .wait_for_sheet(None, Some(panel_width))
            .context("the save panel did not go to the folder")?;
        pause(500);
        let field = Self::first_field(&panel, true).context("no field for the file name")?;
        if !Self::put(&field, name) {
            bail!("the save panel did not take the file name");
        }
        pause(300);
        // The panel is confirmed with its button; if the button does not answer, with Return.
        let mut confirmed = false;
        for _ in 0..4 {
            let Some(panel) = self.sheet() else { break };
            if Self::confirm_button(&panel).is_some_and(|save| Self::do_press(&save)) {
                confirmed = true;
                break;
            }
            pause(400);
        }
        if !confirmed {
            self.key(KEY_RETURN, 0, true)?;
        }
        // The file has the name asked for and the ending LINE gave it.
        let written = || {
            std::fs::read_dir(folder)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|path| path.is_file() && path.file_stem().is_some_and(|stem| stem == name))
        };
        for _ in 0..100 {
            if let (Some(target), None) = (written(), self.sheet()) {
                // LINE may still be writing: wait until the size holds.
                let size = |path: &Path| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let mut before = size(&target);
                loop {
                    pause(300);
                    let now = size(&target);
                    if now == before {
                        return Ok(target);
                    }
                    before = now;
                }
            }
            pause(200);
        }
        bail!("LINE did not write the file")
    }

    /// The window LINE shows a photo or a video in, if one is up: the window of LINE's that
    /// has the keyboard, when that is another one than the window with the chats.
    fn viewer(&self, chats: (Pair, Pair)) -> Option<Cf> {
        let window = attribute(self.app.0, "AXFocusedWindow")?;
        let place = pair_attribute(window.0, "AXPosition", AX_VALUE_POINT);
        let size = pair_attribute(window.0, "AXSize", AX_VALUE_SIZE);
        let same = (place.a - chats.0.a).abs() < 1.0
            && (place.b - chats.0.b).abs() < 1.0
            && (size.a - chats.1.a).abs() < 1.0
            && (size.b - chats.1.b).abs() < 1.0;
        let is_window = text_attribute(window.0, "AXRole") == "AXWindow";
        (is_window && !same && size.a > 200.0 && size.b > 200.0).then_some(window)
    }

    /// Have LINE save the photo of a row as the file it is: the photo is clicked, LINE shows
    /// it in a window of its own, and that window is asked to save it.
    fn save_photo(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let chats = self.main_window()?;
        let home = (
            pair_attribute(chats.0, "AXPosition", AX_VALUE_POINT),
            pair_attribute(chats.0, "AXSize", AX_VALUE_SIZE),
        );
        // A photo the user has open is theirs: nothing is done then.
        if self.viewer(home).is_some() {
            return Ok(None);
        }
        let Some((y, places)) = self.place_in_row(handle, own)? else {
            return Ok(None);
        };
        let mut viewer = None;
        'places: for x in places {
            for twice in [false, true] {
                self.click(x, y, twice, false)?;
                for _ in 0..12 {
                    pause(150);
                    if let Some(found) = self.viewer(home) {
                        viewer = Some(found);
                        break 'places;
                    }
                }
            }
        }
        let Some(viewer) = viewer else {
            if trace {
                eprintln!("photo: no window came up for the row");
            }
            return Ok(None);
        };
        // The photo is fetched while the window is up.
        pause(1500);
        self.key(KEY_S, COMMAND, true)?;
        let mut saved = self.save_through_panel(folder, name).map(Some);
        if saved.is_err() {
            self.dismiss_sheets();
            // LINE keeps a photo or a video for a time only; past it, it says so in a small
            // window with one button where it would have asked for a place to save to.
            if self.close_notice() {
                if trace {
                    eprintln!("photo: LINE said it has it no more");
                }
                saved = Ok(None);
            }
        }
        match attribute(viewer.0, "AXCloseButton") {
            Some(close) if Self::do_press(&close) => {}
            _ => self.key(KEY_W, COMMAND, true)?,
        }
        for _ in 0..20 {
            if self.viewer(home).is_none() {
                break;
            }
            pause(150);
        }
        saved
    }

    /// Where in a row what it shows can be clicked: how far down the screen, and two places
    /// across to try. `None` where too little of the row is inside its list.
    fn place_in_row(&mut self, handle: usize, own: bool) -> Result<Option<(f64, [f64; 2])>> {
        let row = self.element(handle)?;
        let place = pair_attribute(row, "AXPosition", AX_VALUE_POINT);
        let size = pair_attribute(row, "AXSize", AX_VALUE_SIZE);
        let (left, right) = (place.a, place.a + size.a);
        // Only what of the row is inside its list can be clicked.
        let list = self
            .lists
            .iter()
            .map(|(frame, _)| *frame)
            .find(|list| list.x <= left + 1.0 && left < list.x + list.width);
        let (top, bottom) = match list {
            Some(list) => (place.b.max(list.y), (place.b + size.b).min(list.bottom())),
            None => (place.b, place.b + size.b),
        };
        if bottom - top < 40.0 {
            return Ok(None);
        }
        let y = top + (bottom - top) * 0.55;
        // What a message shows is at the side of who sent it.
        Ok(Some((
            y,
            if own {
                [right - 110.0, right - 220.0]
            } else {
                [left + 120.0, left + 230.0]
            },
        )))
    }

    /// Have LINE save the file a row of the open chat stands for, into `folder` under `name`:
    /// through "save as" of the menu the row opens. `Ok(None)` where the menu has no such
    /// item (LINE has fetched the file already and offers its folder only) or LINE has the
    /// file no more.
    fn save_file(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let Some((y, places)) = self.place_in_row(handle, own)? else {
            return Ok(None);
        };
        self.click(places[0], y, false, true)?;
        // The items of a menu take a moment to get their names.
        let mut menu_is_up = false;
        let mut item = None;
        for _ in 0..6 {
            pause(300);
            let menus = self.read_other_windows();
            let items: Vec<&Node> = menus
                .iter()
                .flat_map(|menu| menu.walk())
                .filter(|node| node.role == Role::Button && !node.text().is_empty())
                .collect();
            menu_is_up = items.len() > 1;
            item = items
                .iter()
                .find(|node| SAVE_AS_LABELS.contains(&node.text()))
                .map(|node| (node.handle, node.frame));
            if item.is_some() {
                break;
            }
        }
        let Some(item) = item else {
            if trace {
                eprintln!("file: the menu of the row (up: {menu_is_up}) has no \"save as\"");
            }
            // Only a menu takes the key: without one it would close the chat.
            if menu_is_up {
                self.key(KEY_ESCAPE, 0, true)?;
                pause(300);
            }
            return Ok(None);
        };
        // The item of this menu does not always take being pressed by name: if the menu is
        // still up after it, the item is clicked where it is.
        let (item, at) = item;
        pause(200);
        let _ = self.press(item);
        pause(500);
        let still_up = self
            .read_other_windows()
            .iter()
            .flat_map(|menu| menu.walk())
            .any(|node| SAVE_AS_LABELS.contains(&node.text()));
        if still_up {
            self.click(at.x + at.width / 2.0, at.y + at.height / 2.0, false, false)?;
        }
        let mut saved = self.save_through_panel(folder, name).map(Some);
        if trace && saved.is_err() {
            let windows: Vec<String> = self
                .read_other_windows()
                .iter()
                .map(|window| {
                    format!(
                        "{:.0}x{:.0} with {} parts",
                        window.frame.width,
                        window.frame.height,
                        window.walk().len()
                    )
                })
                .collect();
            eprintln!("file: no panel (menu still up: {still_up}); windows now: {windows:?}");
        }
        if saved.is_err() {
            self.dismiss_sheets();
            if self.close_notice() {
                if trace {
                    eprintln!("file: LINE said it has it no more");
                }
                saved = Ok(None);
            }
        }
        saved
    }

    /// Close a notice of LINE's: a small window that holds one button and nothing else to
    /// press. `false` where there is none.
    fn close_notice(&mut self) -> bool {
        let windows = self.read_other_windows();
        let button = windows
            .iter()
            .filter(|window| window.frame.width < 480.0 && window.frame.height < 280.0)
            .find_map(|window| {
                let buttons: Vec<&Node> = window
                    .walk()
                    .into_iter()
                    .filter(|node| node.role == Role::Button && !node.text().is_empty())
                    .collect();
                match buttons[..] {
                    [only] => Some(only.handle),
                    _ => None,
                }
            });
        match button {
            Some(button) => {
                let pressed = self.perform(button, "AXPress").is_ok();
                pause(400);
                pressed
            }
            None => false,
        }
    }
}

impl Screen for MacLine {
    fn read(&mut self) -> Result<Node> {
        self.handles.clear();
        self.lists.clear();
        let window = self.main_window()?;
        Ok(self.node(window, 0))
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        self.perform(handle, "AXPress")
    }

    fn set_text(&mut self, handle: usize, text: &str) -> Result<()> {
        self.set_value(handle, text)
    }

    fn scroll(&mut self, list: Frame, pixels: f64) -> Result<bool> {
        // LINE's lists offer no scrolling of their own to the accessibility interface, and keys
        // would move the selection. So the wheel is turned for them, in an event that tells
        // where the middle of the list is: the pointer stays where it is. An event sent
        // straight to LINE's process moves nothing.
        let Some(window) = window_number(self.pid) else {
            return Ok(false);
        };
        let middle = Pair {
            a: list.x + list.width / 2.0,
            b: list.y + list.height / 2.0,
        };
        let mode = std::env::var("GLB_READER_SCROLL").unwrap_or_default();
        let lines = mode.contains("lines");
        let amount = if lines {
            (pixels / 40.0).round() as i32
        } else {
            pixels.round() as i32
        };
        // SAFETY: creates an owned event, or null; the calls below get a live event.
        let event = Cf::new(unsafe {
            CGEventCreateScrollWheelEvent2(
                std::ptr::null(),
                if lines { 1 } else { SCROLL_UNIT_PIXEL },
                1,
                amount,
                0,
                0,
            )
        })
        .context("could not create a scroll event")?;
        // SAFETY: `event` is live; posting copies it.
        unsafe {
            if mode.contains("pid") {
                CGEventSetLocation(event.0, middle);
                CGEventSetIntegerValueField(event.0, FIELD_WINDOW_UNDER_POINTER, window);
                CGEventSetIntegerValueField(event.0, FIELD_WINDOW_THAT_CAN_HANDLE, window);
                CGEventPostToPid(self.pid, event.0);
            } else {
                if mode.contains("warp") {
                    CGWarpMouseCursorPosition(middle);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                } else if !mode.contains("pointer") {
                    CGEventSetLocation(event.0, middle);
                }
                CGEventPost(if mode.contains("hid") { 0 } else { SESSION_TAP }, event.0);
            }
        }
        Ok(true)
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        self.handles.clear();
        // Which of the two ways tells the rows of a list is the same for every look at it: the
        // first look that finds any row tries both, and the one that found more is kept. (The
        // app, asked at a point over the messages of a newer LINE, may still answer with a
        // label that floats over them, which is no row.)
        let known = self
            .ways
            .iter()
            .find(|(x, _)| (x - list.x).abs() < 1.0)
            .map(|way| way.1);
        let rows = match known {
            Some(true) => self.rows_at_points(list),
            Some(false) => self.rows_by_probing(list),
            None => {
                let by_app = self.rows_by_probing(list);
                let by_list = self.rows_at_points(list);
                if !by_app.is_empty() || !by_list.is_empty() {
                    self.ways.push((list.x, by_list.len() > by_app.len()));
                }
                if by_list.len() > by_app.len() {
                    by_list
                } else {
                    by_app
                }
            }
        };
        if let Some(pieces) = &mut self.pieces
            && let Err(error) = pieces.keep(&rows, list, || shot_of(list))
        {
            eprintln!("pieces: {error:#}");
        }
        Ok(rows)
    }

    fn reading_chat(&mut self, title: &str) {
        if let Some(pieces) = &mut self.pieces {
            pieces.reading(title);
        }
    }

    fn begin(&mut self) -> Result<()> {
        // The screen may have locked since the reader found LINE.
        if screen_is_locked() {
            bail!("The screen of this Mac is locked; LINE cannot be read until it is unlocked");
        }
        // LINE only fills in its lists while its window is being drawn, and macOS stops the
        // drawing of a window that is covered completely. So LINE comes to the front for the
        // time of the reading.
        if self.was_in_front.is_none() {
            self.was_in_front = app_in_front(self.pid);
        }
        let window = self.main_window()?;
        set_flag(window.0, "AXMinimized", false);
        set_flag(self.app.0, "AXHidden", false);
        set_flag(self.app.0, "AXFrontmost", true);
        let raise = Cf::string("AXRaise");
        // SAFETY: both objects are live.
        unsafe { AXUIElementPerformAction(window.0, raise.0) };
        std::thread::sleep(std::time::Duration::from_millis(700));
        // A panel left open by an earlier run would cover the lists.
        self.dismiss_sheets();
        Ok(())
    }

    fn end(&mut self) {
        if let Some(app) = self.was_in_front.take() {
            set_flag(app.0, "AXFrontmost", true);
        }
    }

    fn shows_photos(&self) -> bool {
        true
    }

    fn keeps_photos_whole(&self) -> bool {
        true
    }

    fn photo_of_row(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        self.save_photo(handle, own, folder, name)
    }

    fn file_of_row(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
        sent_as: &str,
        not_before: chrono::NaiveDate,
    ) -> Result<Option<PathBuf>> {
        if let Some(saved) = self.save_file(handle, own, folder, name)? {
            return Ok(Some(saved));
        }
        Ok(fetched_file(sent_as, not_before, folder, name))
    }

    fn save_chat(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        let saved = self.save_open_chat(folder, name);
        if saved.is_err() {
            self.dismiss_sheets();
        }
        saved.map(Some)
    }

    fn in_place(&mut self) -> bool {
        let in_front = attribute(self.app.0, "AXFrontmost")
            // SAFETY: the value is a boolean of the system, alive as long as `value`.
            .is_some_and(|value| unsafe { CFBooleanGetValue(value.0) } != 0);
        if in_front {
            return true;
        }
        // Something else came in front (the user turned to it): LINE comes back.
        if let Ok(window) = self.main_window() {
            set_flag(window.0, "AXMinimized", false);
            set_flag(self.app.0, "AXHidden", false);
            set_flag(self.app.0, "AXFrontmost", true);
            let raise = Cf::string("AXRaise");
            // SAFETY: both objects are live.
            unsafe { AXUIElementPerformAction(window.0, raise.0) };
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        false
    }

    fn picture(&mut self, part: Frame) -> Result<Option<crate::ui::Picture>> {
        picture_of(part).map(Some)
    }

    /// A picture of LINE's window alone, not of that part of the screen: a notification or
    /// another window over it is not in it.
    fn shown(&mut self, list: Frame) -> Result<Option<crate::keep::Shown>> {
        let Some((window, place)) = window_on_screen(self.pid) else {
            return Ok(None);
        };
        // The largest window of LINE may be another one (a photo that is open).
        if list.x < place.x - 1.0
            || list.y < place.y - 1.0
            || list.x + list.width > place.x + place.width + 1.0
            || list.bottom() > place.bottom() + 1.0
        {
            return Ok(None);
        }
        let picture = crate::vlm::Picture::decode(&window_png(window)?)?;
        let scale = f64::from(picture.width) / place.width.max(1.0);
        Ok(Some(crate::keep::Shown::of(
            crate::keep::Dots::Plain(picture),
            list,
            place.x,
            place.y,
            scale,
        )))
    }

    fn line_version(&self) -> Option<String> {
        let told = |program: &str, arguments: &[&str]| {
            let out = Command::new(program).args(arguments).output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        };
        // …/LINE.app/Contents/MacOS/LINE
        let program = told("/bin/ps", &["-o", "comm=", "-p", &self.pid.to_string()])?;
        let contents = std::path::Path::new(&program).parent()?.parent()?;
        let plist = contents.join("Info.plist");
        crate::version_in(&told(
            "/usr/bin/plutil",
            &[
                "-extract",
                "CFBundleShortVersionString",
                "raw",
                plist.to_str()?,
            ],
        )?)
    }

    fn describe(&self) -> String {
        format!("LINE for Mac (process {})", self.pid)
    }
}

/// The process of LINE's main program.
fn line_pid() -> Option<i32> {
    let out = Command::new("/usr/bin/pgrep")
        .args(["-x", "LINE"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.trim().parse().ok())
}

/// A picture of a part of the screen. On a screen that draws two points for one, the
/// picture has twice as many points as the part has units.
fn picture_of(part: Frame) -> Result<crate::ui::Picture> {
    let file = std::env::temp_dir().join(format!("glb-line-{}.png", std::process::id()));
    let done = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "png", "-R"])
        .arg(format!(
            "{},{},{},{}",
            part.x.round(),
            part.y.round(),
            part.width.round(),
            part.height.round()
        ))
        .arg(&file)
        .status()
        .context("the system's tool for pictures of the screen did not start")?;
    let png = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    if !done.success() {
        bail!(
            "no picture of the screen could be taken. Allow this program to record the screen \
             under System Settings → Privacy & Security → Screen & System Audio Recording"
        );
    }
    let png = png?;
    let width = png::Decoder::new(std::io::Cursor::new(&png))
        .read_info()?
        .info()
        .width;
    Ok(crate::ui::Picture {
        scale: f64::from(width) / part.width.round().max(1.0),
        left: part.x.round(),
        top: part.y.round(),
        png,
    })
}

impl Drop for MacLine {
    fn drop(&mut self) {
        Screen::end(self);
    }
}

/// The processes that show the system's panel for choosing where to save a file.
fn save_panel_pids() -> Vec<i32> {
    let Ok(out) = Command::new("/usr/bin/pgrep")
        .args(["-f", "openAndSavePanelService"])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// A picture of this part of the screen, taken by the system's own tool. LINE is in front
/// while it is read, so the part shows LINE.
fn shot_of(part: Frame) -> Result<crate::pieces::Shot> {
    let file = std::env::temp_dir().join(format!("glb-rows-{}.png", std::process::id()));
    let done = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "png", "-R"])
        .arg(format!(
            "{},{},{},{}",
            part.x.round(),
            part.y.round(),
            part.width.round(),
            part.height.round()
        ))
        .arg(&file)
        .status()
        .context("the system's tool for pictures of the screen did not start")?;
    let bytes = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    if !done.success() {
        bail!("no picture of the screen could be taken (is recording the screen allowed?)");
    }
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes?)).read_info()?;
    let size = reader
        .output_buffer_size()
        .context("a picture of the screen too large to hold")?;
    let mut points = vec![0; size];
    let info = reader.next_frame(&mut points)?;
    let (width, height) = (info.width as usize, info.height as usize);
    let each = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        other => bail!("a picture of the screen in colours not known here: {other:?}"),
    };
    if info.bit_depth != png::BitDepth::Eight {
        bail!("a picture of the screen with a depth not known here");
    }
    let rgb = points[..width * height * each]
        .chunks_exact(each)
        .flat_map(|point| [point[0], point[1], point[2]])
        .collect();
    Ok(crate::pieces::Shot {
        rgb,
        width,
        height,
        left: part.x.round(),
        top: part.y.round(),
        scale: width as f64 / part.width.round().max(1.0),
    })
}

/// The largest ordinary window of a process that is on the screen: the number the window
/// server knows it by, and where it is, in the units of the screen.
fn window_on_screen(pid: i32) -> Option<(i64, Frame)> {
    /// `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`
    const ON_SCREEN: u32 = 1 | 16;
    // SAFETY: as in `window_number`; the bounds are a dictionary the system made for a
    // rectangle, read into a rectangle of four numbers.
    unsafe {
        let list = Cf::new(CGWindowListCopyWindowInfo(ON_SCREEN, 0))?;
        let number = |dictionary: CfRef, key: CfRef| {
            let value = CFDictionaryGetValue(dictionary, key);
            let mut out: i64 = 0;
            (!value.is_null() && CFNumberGetValue(value, NUMBER_I64, (&raw mut out).cast()) != 0)
                .then_some(out)
        };
        (0..CFArrayGetCount(list.0))
            .map(|i| CFArrayGetValueAtIndex(list.0, i))
            .filter(|w| {
                number(*w, kCGWindowOwnerPID) == Some(i64::from(pid))
                    && number(*w, kCGWindowLayer) == Some(0)
            })
            .filter_map(|w| {
                let bounds = CFDictionaryGetValue(w, kCGWindowBounds);
                let mut rect = [Pair::default(); 2];
                (!bounds.is_null()
                    && CGRectMakeWithDictionaryRepresentation(bounds, &raw mut rect) != 0)
                    .then_some(())?;
                Some((
                    number(w, kCGWindowNumber)?,
                    Frame {
                        x: rect[0].a,
                        y: rect[0].b,
                        width: rect[1].a,
                        height: rect[1].b,
                    },
                ))
            })
            .max_by(|a, b| (a.1.width * a.1.height).total_cmp(&(b.1.width * b.1.height)))
    }
}

/// A picture of one window alone, as the window server holds it: the same whether other
/// windows cover it or not, and without its shadow.
fn window_png(window: i64) -> Result<Vec<u8>> {
    let file = std::env::temp_dir().join(format!("glb-line-w{}.png", std::process::id()));
    let done = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-o", "-t", "png", "-l"])
        .arg(window.to_string())
        .arg(&file)
        .status()
        .context("the system's tool for pictures of the screen did not start")?;
    let png = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    match png {
        Ok(png) if done.success() && !png.is_empty() => Ok(png),
        _ => bail!(
            "no picture of LINE's window could be taken. Allow this program to record the \
             screen under System Settings → Privacy & Security → Screen & System Audio \
             Recording, then try again"
        ),
    }
}

/// A place of a picture of a window as a place of the screen: the picture has `scale`
/// points for each unit of the screen, and `left` of its columns were cut away.
fn place_on_screen(window: Frame, scale: f64, left: usize, x: f64, y: f64) -> (f64, f64) {
    let scale = scale.max(0.1);
    (window.x + (left as f64 + x) / scale, window.y + y / scale)
}

/// LINE's window as what shows a chat to [`crate::sight::Sight`]: pictures of the window,
/// and the wheel turned over its list. Nothing the window tells of itself is asked for, so
/// the permission to read other apps' windows is not needed to read; the one to record the
/// screen is, and the one to control the computer for turning the wheel.
pub struct MacGlass {
    pid: i32,
    window: i64,
    /// Where the window was on the screen when its picture was last taken, how many points
    /// its picture has for a unit of the screen, and where the chat is in the picture.
    place: Frame,
    scale: f64,
    desk: Option<crate::sight::Desk>,
    /// The turn of the wheel, in 120ths of [`MacGlass::NOTCH`], after which two looks still
    /// share rows.
    turn: i32,
    /// The app that was in front before LINE was brought forward, to put it back.
    was_in_front: Option<String>,
}

impl MacGlass {
    /// How far the list is asked to go by a whole turn, in units of the screen.
    const NOTCH: f64 = 60.0;

    /// Find the running LINE app and its window.
    pub fn connect() -> Result<Self> {
        if screen_is_locked() {
            bail!(
                "The screen of this Mac is locked, and behind a locked screen LINE cannot be \
                 read. Unlock it, and keep it from locking while backups run"
            );
        }
        let pid = line_pid().context("LINE for Mac is not running")?;
        let (window, place) = window_on_screen(pid).context(
            "LINE has no window on the screen. Open LINE's main window and leave it open \
             (not in the Dock, not on another desktop)",
        )?;
        Ok(Self {
            pid,
            window,
            place,
            scale: 1.0,
            desk: None,
            turn: 360,
            was_in_front: None,
        })
    }

    /// What each row of the list shows, once the list stands still.
    fn marks(&mut self) -> Result<Vec<u64>> {
        use crate::sight::{Glass, Layout};
        let mut before: Option<Vec<u64>> = None;
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(90));
            let picture = self.picture()?;
            let measures = self.measures(&picture);
            let layout = Layout::by(&picture, &measures, None);
            let now = crate::sight::marks(&picture, &layout, false);
            if before.as_ref() == Some(&now) {
                return Ok(now);
            }
            before = Some(now);
        }
        Ok(before.unwrap_or_default())
    }

    fn on_screen(&self, x: f64, y: f64) -> Pair {
        let left = self.desk.map_or(0, |desk| desk.left);
        let (a, b) = place_on_screen(self.place, self.scale, left, x, y);
        Pair { a, b }
    }

    /// Turn the wheel over a place of the screen by so many 120ths of a notch (towards older
    /// messages if positive): an event that tells where it happens, so the pointer stays
    /// where it is.
    fn wheel(&self, at: Pair, turn: i32) -> Result<()> {
        let amount = (f64::from(turn) / 120.0 * Self::NOTCH).round() as i32;
        // SAFETY: creates an owned event, or null; the calls below get a live event.
        let event = Cf::new(unsafe {
            CGEventCreateScrollWheelEvent2(std::ptr::null(), SCROLL_UNIT_PIXEL, 1, amount, 0, 0)
        })
        .context("could not create a scroll event")?;
        // SAFETY: `event` is live; posting copies it.
        unsafe {
            CGEventSetLocation(event.0, at);
            CGEventSetIntegerValueField(event.0, FIELD_WINDOW_UNDER_POINTER, self.window);
            CGEventSetIntegerValueField(event.0, FIELD_WINDOW_THAT_CAN_HANDLE, self.window);
            CGEventPost(SESSION_TAP, event.0);
        }
        Ok(())
    }
}

/// The app in front, by the name macOS starts it by.
fn bundle_in_front() -> Option<String> {
    let front = Command::new("/usr/bin/lsappinfo")
        .arg("front")
        .output()
        .ok()?;
    let front = String::from_utf8_lossy(&front.stdout).trim().to_string();
    let told = Command::new("/usr/bin/lsappinfo")
        .args(["info", "-only", "bundleid", &front])
        .output()
        .ok()?;
    let told = String::from_utf8_lossy(&told.stdout);
    let id = told.split('"').rev().nth(1)?.to_string();
    (!id.is_empty()).then_some(id)
}

impl crate::sight::Glass for MacGlass {
    fn begin(&mut self) -> Result<()> {
        if screen_is_locked() {
            bail!("The screen of this Mac is locked; LINE cannot be read until it is unlocked");
        }
        // The wheel turns what is under the place it is told: LINE comes to the front for
        // the time of the reading.
        if self.was_in_front.is_none() {
            self.was_in_front = bundle_in_front().filter(|id| !id.contains("naver.line"));
        }
        let _ = Command::new("/usr/bin/open").args(["-a", "LINE"]).status();
        std::thread::sleep(std::time::Duration::from_millis(700));
        let (window, place) = window_on_screen(self.pid)
            .context("LINE has no window on the screen. Open LINE's main window")?;
        self.window = window;
        self.place = place;
        Ok(())
    }

    fn end(&mut self) {
        if let Some(app) = self.was_in_front.take() {
            let _ = Command::new("/usr/bin/open").args(["-b", &app]).status();
        }
    }

    fn today(&self) -> chrono::NaiveDate {
        chrono::Local::now().date_naive()
    }

    fn picture(&mut self) -> Result<crate::vlm::Picture> {
        if let Some((window, place)) = window_on_screen(self.pid) {
            self.window = window;
            self.place = place;
        }
        let whole = crate::vlm::Picture::decode(&window_png(self.window)?)?;
        self.scale = (f64::from(whole.width) / self.place.width.max(1.0)).max(0.1);
        self.desk = crate::sight::Desk::of(&whole);
        Ok(match &self.desk {
            Some(desk) => desk.cut(&whole),
            None => whole,
        })
    }

    fn shows_chat(&mut self) -> bool {
        self.desk.is_some()
    }

    fn measures(&mut self, picture: &crate::vlm::Picture) -> crate::sight::Measures {
        let desk = self.desk.unwrap_or(crate::sight::Desk {
            left: 0,
            line: 0,
            bottom: picture.height as usize,
        });
        crate::sight::Measures::desk(&desk, self.scale)
    }

    fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        /// `kCGEventLeftMouseDown`, `kCGEventLeftMouseUp`
        const DOWN_UP: [u32; 2] = [1, 2];
        let at = self.on_screen(x, y);
        for kind in DOWN_UP {
            // SAFETY: creates an owned event, or null; posting copies a live event.
            let event = Cf::new(unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, at, 0) })
                .context("could not create a click")?;
            unsafe { CGEventPost(SESSION_TAP, event.0) };
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        Ok(())
    }

    /// How far LINE's list goes for a turn of the wheel is LINE's matter: the wheel is
    /// turned a little at a time and each turn measured on pictures, so that the list goes
    /// about as far as asked and two looks always share rows.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        let at = self.on_screen(list.x + list.width / 2.0, list.y + list.height / 2.0);
        let turn = self.turn;
        let glass = std::cell::RefCell::new(&mut *self);
        let (gone, turn) = crate::sight::turn_wheel(
            distance,
            turn,
            |turn| glass.borrow().wheel(at, turn),
            || glass.borrow_mut().marks(),
        )?;
        self.turn = turn;
        Ok(gone != 0.0)
    }

    fn describe(&self) -> String {
        format!("LINE for Mac (process {})", self.pid)
    }
}

impl Drop for MacGlass {
    fn drop(&mut self) {
        crate::sight::Glass::end(self);
    }
}

#[cfg(test)]
mod glass_tests {
    use super::*;

    #[test]
    fn a_place_of_the_picture_is_found_on_the_screen() {
        let window = Frame {
            x: 100.0,
            y: 50.0,
            width: 1000.0,
            height: 700.0,
        };
        // Two points of the picture for a unit of the screen, 600 columns cut away.
        assert_eq!(
            place_on_screen(window, 2.0, 600, 200.0, 300.0),
            (500.0, 200.0)
        );
        assert_eq!(place_on_screen(window, 1.0, 0, 0.0, 0.0), (100.0, 50.0));
    }

    /// With `GLB_READER_TEST_PID` set to a process that has a window on the screen: its window
    /// is found and a picture of it taken (needs the permission to record the screen).
    #[test]
    #[ignore = "needs a window on the screen and the permission to record it"]
    fn a_window_of_this_mac_is_pictured() {
        let pid: i32 = std::env::var("GLB_READER_TEST_PID")
            .unwrap()
            .parse()
            .unwrap();
        let (window, place) = window_on_screen(pid).unwrap();
        let picture = crate::vlm::Picture::decode(&window_png(window).unwrap()).unwrap();
        let scale = f64::from(picture.width) / place.width;
        eprintln!(
            "window {window} at {place:?}, picture {}x{}, scale {scale}",
            picture.width, picture.height
        );
        assert!(scale >= 1.0 && (f64::from(picture.height) / place.height - scale).abs() < 0.05);
    }
}
