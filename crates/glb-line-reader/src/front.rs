//! Keeping LINE from coming in front of what the user works in (Windows).
//!
//! When LINE is told to open a chat, a menu or a dialog, it puts its window in front, and the
//! user, who was typing somewhere else, is typing into LINE all of a sudden. So while chats are
//! read, a watch looks at which window is in front many times a second. When that becomes one of
//! LINE's without the user having asked for it (a click on LINE or on the taskbar, or the keys
//! that switch windows), the window the user worked in is put back in front.

use crate::control::Control;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_MOUSE, SendInput, VK_LBUTTON, VK_LWIN, VK_MENU, VK_RBUTTON,
    VK_RWIN, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindowThreadProcessId, IsWindow, SetForegroundWindow, WindowFromPoint,
};

/// How long after a click or a key the user is taken to have asked for the window in front.
const ASKED: Duration = Duration::from_millis(700);

/// The watch while it runs. Dropping it ends it.
pub struct Watch {
    leaving: Arc<AtomicBool>,
    /// While set, a window of LINE's that came in front is left there: a menu closes when its
    /// program is not in front any more.
    hold: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    /// Watch for the windows of this process coming in front, and those of the processes
    /// `also` knows as LINE's (the one that shows photos). While the run is paused nothing is
    /// put back: LINE is the user's then.
    pub fn over(process: u32, also: fn(u32) -> bool, control: Option<Arc<Control>>) -> Self {
        let leaving = Arc::new(AtomicBool::new(false));
        let hold = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (leaving, hold) = (Arc::clone(&leaving), Arc::clone(&hold));
            move || watch(process, also, control.as_deref(), &leaving, &hold)
        });
        Self {
            leaving,
            hold,
            thread: Some(thread),
        }
    }

    pub fn hold(&self, hold: bool) {
        self.hold.store(hold, Ordering::SeqCst);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.leaving.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn process_of(window: HWND) -> (u32, u32) {
    let mut process = 0u32;
    // SAFETY: the handle comes from Windows and is only passed back to it.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (process, thread)
}

fn down(key: u16) -> bool {
    // SAFETY: a plain call. The highest bit says the key is down right now.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// Whether the pointer is over a window of that process or of this one (the cover), or over
/// the taskbar, where a program is brought in front by a click.
fn pointer_asks_for(process: u32) -> bool {
    // SAFETY: plain calls; `class` is as long as the call is told.
    unsafe {
        let mut at = POINT::default();
        if GetCursorPos(&mut at).is_err() {
            return false;
        }
        let under = GetAncestor(WindowFromPoint(at), GA_ROOT);
        let (owner, _) = process_of(under);
        if owner == process || owner == std::process::id() {
            return true;
        }
        let mut class = [0u16; 64];
        let length = usize::try_from(GetClassNameW(under, &mut class)).unwrap_or(0);
        let class = String::from_utf16_lossy(&class[..length]);
        matches!(
            class.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "TaskListThumbnailWnd"
                | "MultitaskingViewFrame"
                | "XamlExplorerHostIslandWindow"
                | "NotifyIconOverflowWindow"
        )
    }
}

/// Put a window in front, and tell whether Windows did it.
fn put_in_front(window: HWND, front_thread: u32) -> bool {
    // SAFETY: plain calls. Windows lets a program change the window in front only while it
    // shares the input of the one that is in front, or when the last input came from it.
    unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return false;
        }
        let own = GetCurrentThreadId();
        let _ = AttachThreadInput(own, front_thread, true);
        let mut put = SetForegroundWindow(window).as_bool();
        if !put {
            // An input that moves nothing and presses nothing makes this program the one
            // the last input came from.
            let nothing = INPUT {
                r#type: INPUT_MOUSE,
                ..Default::default()
            };
            SendInput(&[nothing], size_of::<INPUT>() as i32);
            put = SetForegroundWindow(window).as_bool();
        }
        let _ = AttachThreadInput(own, front_thread, false);
        put
    }
}

fn watch(
    process: u32,
    also: fn(u32) -> bool,
    control: Option<&Control>,
    leaving: &AtomicBool,
    hold: &AtomicBool,
) {
    // Which other processes were asked about already, and whether they are LINE's.
    let mut asked: Vec<(u32, bool)> = Vec::new();
    // The window the user worked in last, as a number: a handle may not cross threads.
    let mut users: Option<isize> = None;
    // Whether LINE is in front because the user wanted it there.
    let mut asked_for = true;
    let mut line_in_front = true;
    let mut last_click: Option<Instant> = None;
    let mut last_switch_key: Option<Instant> = None;
    // Whether Windows refused to put the user's window back since LINE came in front.
    let mut refused = false;
    let recent = |at: Option<Instant>| at.is_some_and(|at| at.elapsed() < ASKED);
    while !leaving.load(Ordering::SeqCst) {
        sleep(Duration::from_millis(10));
        if (down(VK_LBUTTON.0) || down(VK_RBUTTON.0)) && pointer_asks_for(process) {
            last_click = Some(Instant::now());
        }
        if down(VK_MENU.0) || down(VK_TAB.0) || down(VK_LWIN.0) || down(VK_RWIN.0) {
            last_switch_key = Some(Instant::now());
        }
        // SAFETY: a plain call.
        let front = unsafe { GetForegroundWindow() };
        if front.is_invalid() {
            continue;
        }
        let (owner, thread) = process_of(front);
        let lines = owner == process
            || owner == std::process::id()
            || match asked.iter().find(|(known, _)| *known == owner) {
                Some((_, lines)) => *lines,
                None => {
                    if asked.len() > 200 {
                        asked.clear();
                    }
                    asked.push((owner, also(owner)));
                    asked.last().is_some_and(|(_, lines)| *lines)
                }
            };
        if !lines {
            users = Some(front.0 as isize);
            line_in_front = false;
            refused = false;
            continue;
        }
        if !line_in_front {
            // LINE came in front just now: by the user's doing, or by its own.
            line_in_front = true;
            asked_for = recent(last_click) || recent(last_switch_key);
            if std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!(
                    "front: LINE came in front (asked for by a click: {}, by keys: {}, a window to go back to: {})",
                    recent(last_click),
                    recent(last_switch_key),
                    users.is_some()
                );
            }
        } else if recent(last_click) {
            // A click on LINE while it is in front: the user is there.
            asked_for = true;
        }
        let paused = control.is_some_and(Control::parked);
        if asked_for || paused || hold.load(Ordering::SeqCst) {
            continue;
        }
        if let Some(users) = users
            && !put_in_front(HWND(users as *mut _), thread)
        {
            if !refused && std::env::var_os("GLB_READER_TRACE").is_some() {
                eprintln!("front: Windows did not put the user's window back");
            }
            refused = true;
            // Not many times a second for nothing.
            sleep(Duration::from_millis(150));
        }
    }
}
