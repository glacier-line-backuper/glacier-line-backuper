//! The cover over LINE's window while a chat is read (Mac).
//!
//! What is on it is said in `helper.rs`, the same as on Windows. It lies right above LINE's
//! window and nowhere else, follows it, and is never the window the keys go to. It is a window
//! of this program, so it goes away with it whatever happens. AppKit is spoken to through the
//! Objective-C runtime directly, as Vision is in `macocr.rs`.
//!
//! The wheel is turned for LINE by events that go to whatever lies at a place of the screen,
//! and that would be the cover. So it lets the mouse through for the moment such an event is
//! under way: see [`past_the_cover`].

use crate::control::Control;
use crate::helper::{self, Area, Part, Picture, Shown, Words};
use crate::macos::{OnScreen, windows_on_screen};
use anyhow::{Result, anyhow};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};
use std::time::{Duration, Instant};

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) struct Rect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// A point or a size: two lengths.
#[repr(C)]
#[derive(Clone, Copy)]
struct Pair {
    a: f64,
    b: f64,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    fn objc_allocateClassPair(parent: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(
        class: Id,
        name: Sel,
        does: unsafe extern "C" fn(),
        types: *const c_char,
    ) -> i8;
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSDefaultRunLoopMode: Id;
    static NSFontAttributeName: Id;
    static NSForegroundColorAttributeName: Id;
    static NSParagraphStyleAttributeName: Id;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRun();
}

type Tapped = unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> Rect;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        of_interest: u64,
        callback: Tapped,
        info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: u8);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
}

// Grand Central Dispatch, part of every program on a Mac.
unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
}

/// A message with these arguments and this answer.
macro_rules! send {
    ($answer:ty; $to:expr, $name:expr $(, $argument:expr => $kind:ty)*) => {{
        let message: unsafe extern "C" fn(Id, Sel $(, $kind)*) -> $answer =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        message($to, sel_registerName($name.as_ptr()) $(, $argument)*)
    }};
}

/// # Safety
/// Called where an autorelease pool is open.
unsafe fn string(text: &str) -> Id {
    let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
    // SAFETY: the bytes are a C string that outlives the call, which copies them.
    unsafe {
        send!(Id; objc_getClass(c"NSString".as_ptr()), c"stringWithUTF8String:",
            text.as_ptr() => *const c_char)
    }
}

/// The language the user reads first, by what the system is set to: `zh-Hant-TW`.
fn language() -> String {
    // SAFETY: plain questions to Foundation inside a pool of their own.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let languages = send!(Id; objc_getClass(c"NSLocale".as_ptr()), c"preferredLanguages");
        let first = send!(Id; languages, c"firstObject");
        let mut found = String::new();
        if !first.is_null() {
            let bytes = send!(*const c_char; first, c"UTF8String");
            if !bytes.is_null() {
                found = CStr::from_ptr(bytes).to_string_lossy().into_owned();
            }
        }
        objc_autoreleasePoolPop(pool);
        found
    }
}

/// Whether the user reads Chinese first.
pub fn reads_chinese() -> bool {
    language().starts_with("zh")
}

/// What the cover shows and acts on, for what AppKit calls by itself.
struct Face {
    control: Arc<Control>,
    picture: Picture,
    size: (f64, f64),
    bar: bool,
}

static FACE: Mutex<Option<Face>> = Mutex::new(None);
/// The cover's window, and the number the window server knows it by; none: null and 0.
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static NUMBER: AtomicI64 = AtomicI64::new(0);

/// The number the window server knows the cover by, while there is one.
pub(crate) fn number() -> Option<i64> {
    Some(NUMBER.load(Ordering::SeqCst)).filter(|number| *number > 0)
}

/// # Safety
/// Called where an autorelease pool is open.
unsafe fn colour(rgb: u32) -> Id {
    let part = |shift: u32| f64::from(rgb >> shift & 0xff) / 255.0;
    // SAFETY: a plain call.
    unsafe {
        send!(Id; objc_getClass(c"NSColor".as_ptr()),
            c"colorWithSRGBRed:green:blue:alpha:",
            part(16) => f64, part(8) => f64, part(0) => f64, 1.0 => f64)
    }
}

/// # Safety
/// Called while a view is drawn.
unsafe fn field(area: &Area, radius: f64, filled: u32, edge: Option<u32>) {
    // The edge is drawn on the line: half of it would be outside.
    let inset = if edge.is_some() { 0.5 } else { 0.0 };
    let rect = Rect {
        x: area.x + inset,
        y: area.y + inset,
        width: (area.width - 2.0 * inset).max(0.0),
        height: (area.height - 2.0 * inset).max(0.0),
    };
    // SAFETY: AppKit's own drawing, in the view it asked to be drawn.
    unsafe {
        let path = send!(Id; objc_getClass(c"NSBezierPath".as_ptr()),
            c"bezierPathWithRoundedRect:xRadius:yRadius:",
            rect => Rect, radius => f64, radius => f64);
        send!((); colour(filled), c"setFill");
        send!((); path, c"fill");
        if let Some(edge) = edge {
            send!((); colour(edge), c"setStroke");
            send!((); path, c"stroke");
        }
    }
}

/// # Safety
/// Called while a view is drawn.
unsafe fn letters(area: &Area, text: &str, size: f64, bold: bool, ink: u32, middle: bool) {
    /// `NSTextAlignmentCenter`
    const CENTRE: isize = if cfg!(target_arch = "x86_64") { 2 } else { 1 };
    /// `NSLineBreakByTruncatingTail`
    const CUT_THE_END: usize = 4;
    // SAFETY: as in `field`; the dictionary keeps what is put into it.
    unsafe {
        let font = objc_getClass(c"NSFont".as_ptr());
        let font = if bold {
            send!(Id; font, c"boldSystemFontOfSize:", size => f64)
        } else {
            send!(Id; font, c"systemFontOfSize:", size => f64)
        };
        let style = send!(Id; objc_getClass(c"NSMutableParagraphStyle".as_ptr()), c"new");
        let style = send!(Id; style, c"autorelease");
        send!((); style, c"setAlignment:", if middle { CENTRE } else { 0 } => isize);
        let one_line = !text.contains('\n');
        if one_line {
            send!((); style, c"setLineBreakMode:", CUT_THE_END => usize);
        }
        let looks = send!(Id; objc_getClass(c"NSMutableDictionary".as_ptr()), c"dictionary");
        for (value, name) in [
            (font, NSFontAttributeName),
            (colour(ink), NSForegroundColorAttributeName),
            (style, NSParagraphStyleAttributeName),
        ] {
            send!((); looks, c"setObject:forKey:", value => Id, name => Id);
        }
        let text = string(text);
        let high = send!(Pair; text, c"sizeWithAttributes:", looks => Id).b;
        let down = if one_line {
            (area.height - high) / 2.0
        } else {
            0.0
        };
        let rect = Rect {
            x: area.x,
            y: area.y + down,
            width: area.width,
            height: high.max(area.height - down),
        };
        send!((); text, c"drawInRect:withAttributes:", rect => Rect, looks => Id);
    }
}

unsafe extern "C" fn draw(_: Id, _: Sel, _: Rect) {
    let guard = FACE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(face) = guard.as_ref() else { return };
    // SAFETY: AppKit calls this to have the view drawn, on the first thread.
    unsafe {
        if !face.bar {
            // LINE's window has round corners at its foot; at the top, under the strip that
            // is left free, the cover has none.
            let (width, height) = face.size;
            let whole = Area {
                x: 0.0,
                y: 0.0,
                width,
                height,
            };
            field(&whole, 10.0, helper::CREAM, None);
            let top = Area {
                height: (height / 2.0).min(20.0),
                ..whole
            };
            field(&top, 0.0, helper::CREAM, None);
        }
        for part in &face.picture.parts {
            match part {
                Part::Field {
                    area,
                    radius,
                    colour,
                    edge,
                } => field(area, *radius, *colour, *edge),
                Part::Text {
                    area,
                    text,
                    size,
                    bold,
                    colour,
                    middle,
                } => letters(area, text, *size, *bold, *colour, *middle),
            }
        }
    }
}

unsafe extern "C" fn yes(_: Id, _: Sel, _: Id) -> i8 {
    1
}

unsafe extern "C" fn from_the_top(_: Id, _: Sel) -> i8 {
    1
}

/// A click or a turn of the wheel ends here and does nothing.
unsafe extern "C" fn nothing(_: Id, _: Sel, _: Id) {}

unsafe extern "C" fn released(_: Id, _: Sel, event: Id) {
    if OPEN.load(Ordering::SeqCst) {
        return;
    }
    let guard = FACE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(face) = guard.as_ref() else { return };
    // SAFETY: AppKit hands in the event; the view is its own.
    unsafe {
        let at = send!(Pair; event, c"locationInWindow");
        // The window counts from its lower left corner.
        if let Some(button) = face.picture.at(at.a, face.size.1 - at.b) {
            helper::press(button, &face.control);
        }
    }
}

/// The class of the view the cover is drawn in, made once.
fn view_class() -> Id {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let class = CLASS.get_or_init(|| {
        // SAFETY: a new class with methods of the shapes that are written beside them.
        unsafe {
            let parent = objc_getClass(c"NSView".as_ptr());
            let class = objc_allocateClassPair(parent, c"GlbReaderCoverView".as_ptr(), 0);
            if class.is_null() {
                return 0;
            }
            let add = |name: &CStr, does: unsafe extern "C" fn(), types: &CStr| {
                class_addMethod(class, sel_registerName(name.as_ptr()), does, types.as_ptr());
            };
            type Drawn = unsafe extern "C" fn(Id, Sel, Rect);
            type Told = unsafe extern "C" fn(Id, Sel, Id);
            type Asked = unsafe extern "C" fn(Id, Sel, Id) -> i8;
            type Plain = unsafe extern "C" fn(Id, Sel) -> i8;
            type Any = unsafe extern "C" fn();
            add(
                c"drawRect:",
                std::mem::transmute::<Drawn, Any>(draw),
                c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}",
            );
            add(
                c"mouseUp:",
                std::mem::transmute::<Told, Any>(released),
                c"v@:@",
            );
            for name in [
                c"mouseDown:",
                c"rightMouseDown:",
                c"rightMouseUp:",
                c"otherMouseDown:",
                c"otherMouseUp:",
                c"scrollWheel:",
            ] {
                add(name, std::mem::transmute::<Told, Any>(nothing), c"v@:@");
            }
            add(
                c"acceptsFirstMouse:",
                std::mem::transmute::<Asked, Any>(yes),
                c"c@:@",
            );
            add(
                c"isFlipped",
                std::mem::transmute::<Plain, Any>(from_the_top),
                c"c@:",
            );
            objc_registerClassPair(class);
            class as usize
        }
    });
    *class as Id
}

/// How much of the top of LINE's window is left free: the strip it is moved by.
const TOP: f64 = 28.0;

/// The cover. Made, moved and drawn on the first thread of the program only.
pub struct Panel {
    app: Id,
    window: Id,
    view: Id,
    control: Arc<Control>,
    words: &'static Words,
    /// LINE's process, once it was looked for.
    line: Option<i32>,
    shown: Option<Shown>,
    rect: Rect,
    up: bool,
    alone: bool,
}

impl Panel {
    /// For a program of the terminal: it becomes a helper without an icon in the Dock, and
    /// has to call [`Panel::turn`] for the cover to be drawn. `None` where there is no screen.
    pub fn new(control: Arc<Control>) -> Option<Self> {
        Self::make(control, true)
    }

    /// For a program that has windows of its own and answers the system itself.
    pub fn within_app(control: Arc<Control>) -> Option<Self> {
        Self::make(control, false)
    }

    /// Lie over the windows of this process, not of the one named LINE.
    pub fn over(mut self, process: i32) -> Self {
        self.line = Some(process);
        self
    }

    fn make(control: Arc<Control>, alone: bool) -> Option<Self> {
        // SAFETY: AppKit is used on the thread that calls this, which is to be the first one;
        // every object is kept by the window or by AppKit itself.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let made = Self::window(alone);
            objc_autoreleasePoolPop(pool);
            let (app, window, view) = made?;
            *FACE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Face {
                control: Arc::clone(&control),
                picture: Picture::default(),
                size: (0.0, 0.0),
                bar: false,
            });
            WINDOW.store(window, Ordering::SeqCst);
            Some(Self {
                app,
                window,
                view,
                control,
                words: helper::words(&language()),
                line: None,
                shown: None,
                rect: Rect::default(),
                up: false,
                alone,
            })
        }
    }

    /// # Safety
    /// On the first thread, where an autorelease pool is open.
    unsafe fn window(alone: bool) -> Option<(Id, Id, Id)> {
        /// `NSWindowStyleMaskNonactivatingPanel`: a click on it brings no app in front.
        const LEAVES_THE_FRONT: usize = 128;
        // SAFETY: as in `make`.
        unsafe {
            let app = send!(Id; objc_getClass(c"NSApplication".as_ptr()), c"sharedApplication");
            if app.is_null() {
                return None;
            }
            // No icon in the Dock and no menu bar: a helper of the program in the terminal.
            if alone {
                send!(i8; app, c"setActivationPolicy:", 1 => isize);
                send!((); app, c"finishLaunching");
            }
            let rect = Rect {
                width: 100.0,
                height: 100.0,
                ..Rect::default()
            };
            let window = send!(Id; objc_getClass(c"NSPanel".as_ptr()), c"alloc");
            let window = send!(Id; window, c"initWithContentRect:styleMask:backing:defer:",
                rect => Rect, LEAVES_THE_FRONT => usize, 2 => usize, 0 => i8);
            let view = send!(Id; view_class(), c"alloc");
            let view = send!(Id; view, c"initWithFrame:", rect => Rect);
            if window.is_null() || view.is_null() {
                return None;
            }
            send!((); window, c"setReleasedWhenClosed:", 0 => i8);
            // An ordinary window, not one over everything: it is put right above LINE's.
            send!((); window, c"setFloatingPanel:", 0 => i8);
            send!((); window, c"setLevel:", 0 => isize);
            // Not opaque: macOS stops the drawing of a window that is covered completely by
            // an opaque one, and LINE fills in its lists only while it is drawn.
            send!((); window, c"setOpaque:", 0 => i8);
            send!((); window, c"setHasShadow:", 0 => i8);
            send!((); window, c"setIgnoresMouseEvents:", 0 => i8);
            send!((); window, c"setHidesOnDeactivate:", 0 => i8);
            // On every desktop (it is up only while LINE is in view) and beside a window that
            // fills the screen; left out of pictures of the screen where the system still
            // honours that.
            send!((); window, c"setCollectionBehavior:", 1 | 16 | 256 => usize);
            if std::env::var_os("GLB_READER_PANEL_IN_PICTURES").is_none() {
                send!((); window, c"setSharingType:", 0 => usize);
            }
            let clear = send!(Id; objc_getClass(c"NSColor".as_ptr()), c"clearColor");
            send!((); window, c"setBackgroundColor:", clear => Id);
            send!((); window, c"setContentView:", view => Id);
            send!((); view, c"release");
            Some((app, window, view))
        }
    }

    /// Put the cover where LINE's window is now, and draw what changed. To be called some
    /// times a second while a chat is read.
    pub fn look(&mut self) {
        if self.line.is_none() {
            self.line = crate::macos::line_pid();
        }
        let Some(line) = self.line else { return };
        let windows = windows_on_screen();
        let largest = windows
            .iter()
            .enumerate()
            .filter(|(_, window)| window.process == line && window.layer == 0)
            .max_by(|(_, a), (_, b)| a.size().total_cmp(&b.size()));
        // SAFETY: the window is live, and this is the first thread.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            match largest {
                Some((at, window)) => self.follow(&windows, at, window),
                None => self.go(),
            }
            objc_autoreleasePoolPop(pool);
        }
    }

    unsafe fn go(&mut self) {
        // SAFETY: as in `look`.
        unsafe {
            if self.up {
                send!((); self.window, c"orderOut:", std::ptr::null_mut::<c_void>() => Id);
                self.up = false;
            }
        }
    }

    unsafe fn follow(&mut self, windows: &[OnScreen], at: usize, line: &OnScreen) {
        /// `NSWindowAbove`
        const ABOVE: isize = 1;
        let shown = Shown::of(&self.control);
        let area = helper::area(&shown, line.frame.width, line.frame.height, TOP);
        // SAFETY: as in `look`.
        unsafe {
            // AppKit counts from the lower left corner of the main display.
            let screen = CGDisplayBounds(CGMainDisplayID());
            let rect = Rect {
                x: line.frame.x + area.x,
                y: screen.height - (line.frame.y + area.y) - area.height,
                width: area.width,
                height: area.height,
            };
            let moved = rect != self.rect;
            if moved || self.shown.as_ref() != Some(&shown) {
                if let Some(face) = FACE.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                    face.picture = Picture::of(&shown, self.words, area.width, area.height);
                    face.size = (area.width, area.height);
                    face.bar = shown.is_bar();
                }
                if moved {
                    send!((); self.window, c"setFrame:display:", rect => Rect, 0 => i8);
                }
                send!((); self.view, c"setNeedsDisplay:", 1 => i8);
                self.rect = rect;
                self.shown = Some(shown);
            }
            // Right above LINE's window: of what lies between, only LINE's own small windows
            // may stay there.
            let mine = number().and_then(|n| windows.iter().position(|w| w.number == n));
            let in_place = self.up
                && mine.is_some_and(|mine| {
                    mine < at
                        && windows[mine + 1..at]
                            .iter()
                            .all(|between| between.process == line.process)
                });
            if !in_place {
                send!((); self.window, c"orderWindow:relativeTo:",
                    ABOVE => isize, line.number as isize => isize);
                self.up = true;
                let number = send!(isize; self.window, c"windowNumber");
                NUMBER.store(number as i64, Ordering::SeqCst);
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!(
                        "cover {number} put over window {} at {:.0},{:.0} {:.0}x{:.0}",
                        line.number, rect.x, rect.y, rect.width, rect.height
                    );
                }
            }
        }
    }

    /// Let the cover be drawn and the system be answered, for this long.
    pub fn turn(&self, seconds: f64) {
        // SAFETY: AppKit's own loop, on the thread the panel was made on.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let until = send!(Id; objc_getClass(c"NSDate".as_ptr()),
                c"dateWithTimeIntervalSinceNow:", seconds => f64);
            loop {
                let event = send!(Id; self.app,
                    c"nextEventMatchingMask:untilDate:inMode:dequeue:",
                    u64::MAX => u64, until => Id, NSDefaultRunLoopMode => Id, 1 => i8);
                if event.is_null() {
                    break;
                }
                send!((); self.app, c"sendEvent:", event => Id);
            }
            objc_autoreleasePoolPop(pool);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        WINDOW.store(std::ptr::null_mut(), Ordering::SeqCst);
        OPEN.store(false, Ordering::SeqCst);
        NUMBER.store(0, Ordering::SeqCst);
        *FACE.lock().unwrap_or_else(PoisonError::into_inner) = None;
        // SAFETY: the window is live until here.
        unsafe {
            send!((); self.window, c"orderOut:", std::ptr::null_mut::<c_void>() => Id);
            send!((); self.window, c"close");
            send!((); self.window, c"release");
        }
        if self.alone {
            self.turn(0.05);
        }
    }
}

/// Whether the cover lets the mouse through right now, for an event of this program. A click
/// that reaches the cover all the same is not the user's then.
static OPEN: AtomicBool = AtomicBool::new(false);

/// What the first thread is asked about the cover.
enum Ask {
    /// To let the mouse through, or to take it again.
    Open(bool),
    /// Whether the mouse goes past the cover at this place of the screen.
    Free(f64, f64),
}

unsafe extern "C" fn answer(asked: *mut c_void) {
    // SAFETY: `ask` hands a box over, once; this runs on the first thread, where the window
    // is made and let go, so it is live if it is there.
    unsafe {
        let asked = Box::from_raw(asked.cast::<(Ask, mpsc::Sender<bool>)>());
        let (what, tell) = *asked;
        let window = WINDOW.load(Ordering::SeqCst);
        let yes = match what {
            _ if window.is_null() => true,
            Ask::Open(open) => {
                OPEN.store(open, Ordering::SeqCst);
                send!((); window, c"setIgnoresMouseEvents:", i8::from(open) => i8);
                true
            }
            Ask::Free(x, y) => {
                // The window server is asked what a click there would hit.
                let place = Pair {
                    a: x,
                    b: CGDisplayBounds(CGMainDisplayID()).height - y,
                };
                let hit = send!(isize; objc_getClass(c"NSWindow".as_ptr()),
                    c"windowNumberAtPoint:belowWindowWithWindowNumber:",
                    place => Pair, 0 => isize);
                hit != send!(isize; window, c"windowNumber")
            }
        };
        let _ = tell.send(yes);
    }
}

/// Ask the first thread, and wait for its answer.
fn ask(what: Ask) -> bool {
    let (tell, told) = mpsc::channel();
    let asked = Box::into_raw(Box::new((what, tell)));
    // SAFETY: the box is taken back by `answer`, which is called once.
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, asked.cast(), answer) };
    told.recv_timeout(Duration::from_secs(3)).unwrap_or(false)
}

/// Let the mouse through the cover, and wait until the window server knows. It is told only
/// once the first thread goes on with its loop, so the asking is done a little at a time.
fn open_at((x, y): (f64, f64)) -> bool {
    if !ask(Ask::Open(true)) {
        return false;
    }
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(2) {
        if ask(Ask::Free(x, y)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    false
}

/// The mark of the last event of this program that was seen on its way to an app, and the
/// process it went to.
static SEEN: (Mutex<(i64, i64)>, Condvar) = (Mutex::new((0, 0)), Condvar::new());
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// The field of an event that is its maker's to fill: here a mark that tells it from others.
pub const FIELD_MARK: u32 = 42;
const FIELD_GOES_TO: u32 = 40;

unsafe extern "C" fn passed(
    _: *mut c_void,
    kind: u32,
    event: *mut c_void,
    _: *mut c_void,
) -> *mut c_void {
    /// The system stopped the watching, because an answer took too long or a user asked.
    const STOPPED: u32 = 0xffff_fffe;
    // SAFETY: the system hands in a live event, except where it tells that it stopped.
    unsafe {
        if kind >= STOPPED {
            let tap = TAP.load(Ordering::SeqCst);
            if !tap.is_null() {
                CGEventTapEnable(tap, 1);
            }
        } else if !event.is_null() {
            let mark = CGEventGetIntegerValueField(event, FIELD_MARK);
            if mark > MARKS {
                let to = CGEventGetIntegerValueField(event, FIELD_GOES_TO);
                *SEEN.0.lock().unwrap_or_else(PoisonError::into_inner) = (mark, to);
                SEEN.1.notify_all();
            }
        }
    }
    event
}

/// The marks of this program's events are above this number, which no other would use.
const MARKS: i64 = 0x616c_6574_0000_0000;

/// Watch for the program's own events where the system has settled which app gets them: the
/// clicks and turns of the wheel are looked at for the mark and for nothing else. Whether
/// that could be done.
fn watching() -> bool {
    static WATCHING: OnceLock<bool> = OnceLock::new();
    *WATCHING.get_or_init(|| {
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            /// `kCGAnnotatedSessionEventTap`, `kCGTailAppendEventTap`,
            /// `kCGEventTapOptionListenOnly`
            const PLACE: (u32, u32, u32) = (2, 1, 1);
            /// The left button going up, and the wheel.
            const KINDS: u64 = 1 << 2 | 1 << 22;
            // SAFETY: the watching lives as long as the program, on a thread of its own.
            unsafe {
                let none = std::ptr::null_mut();
                let (tap, last, listen) = PLACE;
                let tap = CGEventTapCreate(tap, last, listen, KINDS, passed, none);
                if tap.is_null() {
                    let _ = tell.send(false);
                    return;
                }
                TAP.store(tap, Ordering::SeqCst);
                let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, 1);
                let _ = tell.send(true);
                CFRunLoopRun();
            }
        });
        told.recv().unwrap_or(false)
    })
}

/// Send mouse events to what lies under the cover at a place of the screen: `post` sends them,
/// the last of them with the mark it is given in [`FIELD_MARK`]. The cover lets the mouse
/// through only until that one is seen on its way to an app; if that was this program, the
/// cover took it, and it is sent again. (Or another window of this program lies there: the
/// reading finds out by itself that the list did not move, and brings LINE back in front.)
pub fn past_the_cover(at: (f64, f64), post: impl Fn(i64) -> Result<()>) -> Result<()> {
    static LAST: AtomicI64 = AtomicI64::new(MARKS);
    if WINDOW.load(Ordering::SeqCst).is_null() {
        return post(0);
    }
    let watched = watching();
    let own = i64::from(std::process::id());
    let began = Instant::now();
    let mut outcome = Err(anyhow!(
        "the cover over LINE's window did not let a turn of the wheel or a click through"
    ));
    for _ in 0..3 {
        if !open_at(at) {
            break;
        }
        let opened = began.elapsed();
        let mark = LAST.fetch_add(1, Ordering::SeqCst) + 1;
        if let Err(error) = post(mark) {
            outcome = Err(error);
            break;
        }
        let to = if watched {
            seen(mark)
        } else {
            // Nothing tells when it arrived: long enough for it.
            std::thread::sleep(Duration::from_millis(100));
            None
        };
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "past the cover: open after {} ms, on its way to {to:?} after {} ms",
                opened.as_millis(),
                began.elapsed().as_millis()
            );
        }
        outcome = Ok(());
        if to != Some(own) {
            break;
        }
    }
    ask(Ask::Open(false));
    outcome
}

/// The process the event with this mark went to, once it is seen; none if it is not seen.
fn seen(mark: i64) -> Option<i64> {
    let guard = SEEN.0.lock().unwrap_or_else(PoisonError::into_inner);
    let (guard, _) = SEEN
        .1
        .wait_timeout_while(guard, Duration::from_millis(600), |seen| seen.0 != mark)
        .unwrap_or_else(PoisonError::into_inner);
    (guard.0 == mark).then_some(guard.1)
}
