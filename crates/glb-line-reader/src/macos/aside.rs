//! A display that is not there, for LINE's window to lie on while it is read: nothing covers it,
//! so LINE goes on drawing it, and nobody has it in the way. macOS makes one for programs that
//! share a screen; the classes are in no header, so they are looked for, and a system without
//! them only cannot read this way.

use super::{Frame, Pair};
use crate::macpanel::Rect;
use std::ffi::{c_char, c_void};

type Id = *mut c_void;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> Rect;
    fn CGGetActiveDisplayList(most: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
    fn CGConfigureDisplayOrigin(config: *mut c_void, display: u32, x: i32, y: i32) -> i32;
    fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
}

unsafe extern "C" {
    fn dispatch_get_global_queue(kind: isize, flags: usize) -> Id;
}

macro_rules! send {
    ($answer:ty; $to:expr, $name:expr $(, $argument:expr => $kind:ty)*) => {{
        let message: unsafe extern "C" fn(Id, *const c_void $(, $kind)*) -> $answer =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        message($to, sel_registerName($name.as_ptr()) $(, $argument)*)
    }};
}

/// The display is there as long as this is; then macOS brings what lies on it back.
pub(super) struct Aside {
    display: Id,
    number: u32,
}

// SAFETY: the object is only held, and given back once; it may be by another thread.
unsafe impl Send for Aside {}

impl Aside {
    /// A display at least this large, in the units of the screen. `None` where macOS makes none.
    pub(super) fn new(width: f64, height: f64) -> Option<Self> {
        let (width, height) = (width.ceil() as u32, height.ceil() as u32);
        // SAFETY: each class is looked for before it is used, and the messages are those the
        // system's own programs send; what is made here is released or kept.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let display = Self::make(width, height);
            objc_autoreleasePoolPop(pool);
            let display = display?;
            let number = send!(u32; display, c"displayID");
            let made = Self { display, number };
            // It takes a moment until the other programs know of it.
            for _ in 0..40 {
                if made.is_there() {
                    made.out_of_the_way();
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    return Some(made);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            None
        }
    }

    /// # Safety
    /// Called where an autorelease pool is open.
    unsafe fn make(width: u32, height: u32) -> Option<Id> {
        // SAFETY: as in `new`.
        unsafe {
            let class = |name: &std::ffi::CStr| {
                let class = objc_getClass(name.as_ptr());
                (!class.is_null()).then_some(class)
            };
            let descriptor = send!(Id; class(c"CGVirtualDisplayDescriptor")?, c"new");
            let settings = send!(Id; class(c"CGVirtualDisplaySettings")?, c"new");
            let mode = send!(Id; class(c"CGVirtualDisplayMode")?, c"alloc");
            let display = send!(Id; class(c"CGVirtualDisplay")?, c"alloc");
            let name = send!(Id; class(c"NSString")?, c"stringWithUTF8String:",
                c"Backup".as_ptr() => *const c_char);
            send!((); descriptor, c"setQueue:", dispatch_get_global_queue(0, 0) => Id);
            send!((); descriptor, c"setName:", name => Id);
            send!((); descriptor, c"setMaxPixelsWide:", width * 2 => u32);
            send!((); descriptor, c"setMaxPixelsHigh:", height * 2 => u32);
            let size = Pair {
                a: f64::from(width) / 4.0,
                b: f64::from(height) / 4.0,
            };
            send!((); descriptor, c"setSizeInMillimeters:", size => Pair);
            send!((); descriptor, c"setProductID:", 1 => u32);
            send!((); descriptor, c"setVendorID:", 0x1eaf => u32);
            send!((); descriptor, c"setSerialNum:", 1 => u32);
            let display = send!(Id; display, c"initWithDescriptor:", descriptor => Id);
            let mode = send!(Id; mode, c"initWithWidth:height:refreshRate:",
                width => u32, height => u32, 60.0 => f64);
            let modes = send!(Id; class(c"NSArray")?, c"arrayWithObject:", mode => Id);
            send!((); settings, c"setHiDPI:", 1 => u32);
            send!((); settings, c"setModes:", modes => Id);
            let taken =
                !display.is_null() && send!(i8; display, c"applySettings:", settings => Id) != 0;
            for done in [mode, settings, descriptor] {
                send!((); done, c"release");
            }
            if !taken && !display.is_null() {
                send!((); display, c"release");
            }
            taken.then_some(display)
        }
    }

    fn is_there(&self) -> bool {
        displays().contains(&self.number)
    }

    /// Put it where only a corner of it touches the others: the pointer does not get lost on it.
    fn out_of_the_way(&self) {
        let others = displays().into_iter().filter(|id| *id != self.number);
        let (right, bottom) = others.map(bounds).fold((0.0f64, 0.0f64), |(x, y), other| {
            if other.x + other.width > x {
                (other.x + other.width, other.bottom())
            } else {
                (x, y)
            }
        });
        // SAFETY: the configuration is begun and ended here. (0: until this program ends)
        unsafe {
            let mut config = std::ptr::null_mut();
            if CGBeginDisplayConfiguration(&mut config) == 0 {
                CGConfigureDisplayOrigin(config, self.number, right as i32, bottom as i32);
                CGCompleteDisplayConfiguration(config, 0);
            }
        }
    }

    /// Where it lies among the displays.
    pub(super) fn place(&self) -> Frame {
        bounds(self.number)
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        // SAFETY: it was made by `new` and is given back once.
        unsafe { send!((); self.display, c"release") };
    }
}

fn displays() -> Vec<u32> {
    let mut found = [0u32; 16];
    let mut count = 0;
    // SAFETY: the system fills in at most as many as there is room for.
    let told =
        unsafe { CGGetActiveDisplayList(found.len() as u32, found.as_mut_ptr(), &mut count) };
    if told != 0 {
        // SAFETY: a plain question.
        return vec![unsafe { CGMainDisplayID() }];
    }
    found[..(count as usize).min(found.len())].to_vec()
}

fn bounds(display: u32) -> Frame {
    // SAFETY: a plain question; a display that is not there has no size.
    let place = unsafe { CGDisplayBounds(display) };
    Frame {
        x: place.x,
        y: place.y,
        width: place.width,
        height: place.height,
    }
}
