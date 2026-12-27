//! The cover over LINE's window while its chats are read (Windows).
//!
//! While the reader goes through the chats, LINE's window changes by itself, and a click of the
//! user's in it would send the reading astray. So a plain panel lies over the window that says a
//! backup is going on and has one button: pause. Paused, the panel shrinks to a small bar and
//! LINE is the user's again, until they press continue.
//!
//! The panel is a window of this program that LINE's window owns: Windows keeps it right above
//! LINE's window and nowhere else, so other programs are not covered, and it goes away with
//! this program whatever happens.

use crate::control::Control;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FillRect, HDC, InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, GetClientRect,
    GetMessageW, GetWindowRect, GetWindowThreadProcessId, IDC_ARROW, IsIconic, IsWindow,
    IsWindowVisible, LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetTimer,
    SetWindowPos, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// The words on the cover, in the language of this Windows.
struct Words {
    running: &'static str,
    hint: &'static str,
    pause: &'static str,
    pausing: &'static str,
    paused: &'static str,
    resume: &'static str,
    /// "{done} / {total}" is put after it.
    chats: &'static str,
}

const ZH: Words = Words {
    running: "備份進行中",
    hint: "Glacier Line Backuper 正在備份聊天記錄，這段時間請不要操作 LINE。\n按「暫停」後就可以照常使用。",
    pause: "暫停",
    pausing: "正在暫停，等這個聊天備份完…",
    paused: "備份已暫停",
    resume: "繼續",
    chats: "已完成的聊天",
};
const EN: Words = Words {
    running: "Backup in progress",
    hint: "Glacier Line Backuper is backing up your chats. Please leave LINE alone meanwhile.\nPress Pause to use LINE as usual.",
    pause: "Pause",
    pausing: "Pausing after this chat…",
    paused: "Backup paused",
    resume: "Continue",
    chats: "Chats done",
};
const JA: Words = Words {
    running: "バックアップ中",
    hint: "Glacier Line Backuper がトーク履歴をバックアップしています。その間 LINE を操作しないでください。\n「一時停止」を押すと通常どおり使えます。",
    pause: "一時停止",
    pausing: "このトークの後で一時停止します…",
    paused: "バックアップを一時停止中",
    resume: "再開",
    chats: "完了したトーク",
};
const TH: Words = Words {
    running: "กำลังสำรองข้อมูล",
    hint: "Glacier Line Backuper กำลังสำรองแชท โปรดอย่าใช้งาน LINE ในระหว่างนี้\nกด “หยุดชั่วคราว” เพื่อใช้งานได้ตามปกติ",
    pause: "หยุดชั่วคราว",
    pausing: "จะหยุดหลังแชทนี้…",
    paused: "หยุดสำรองข้อมูลชั่วคราว",
    resume: "ทำต่อ",
    chats: "แชทที่เสร็จแล้ว",
};

fn words() -> &'static Words {
    // SAFETY: a plain call without arguments.
    match unsafe { GetUserDefaultUILanguage() } & 0x3ff {
        0x04 => &ZH,
        0x11 => &JA,
        0x1e => &TH,
        _ => &EN,
    }
}

/// What the panel shows; drawn again when it changes.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Shown {
    parked: bool,
    pause_wanted: bool,
    done: usize,
    total: usize,
}

struct State {
    /// LINE's window, as a number: a handle may not cross threads as such.
    line: isize,
    process: u32,
    control: Arc<Control>,
    shown: Shown,
    /// Where the button is inside the panel.
    button: RECT,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Set when the panel is to go; a close asked for by anyone else is not followed.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// How much of the top of LINE's window the panel leaves free.
static TOP: AtomicI32 = AtomicI32::new(0);

const BAR_WIDTH: i32 = 340;
const BAR_HEIGHT: i32 = 40;
const TICK: u32 = 100;

/// The cover while it is up. Dropping it takes it down.
pub struct Cover {
    window: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Cover {
    /// Put the cover over LINE's window. `None` if Windows would not make the panel.
    pub fn over(line: HWND, control: Arc<Control>) -> Option<Self> {
        let mut process = 0u32;
        // SAFETY: the handle comes from Windows and is only passed back to it.
        unsafe { GetWindowThreadProcessId(line, Some(&mut process)) };
        LEAVING.store(false, Ordering::SeqCst);
        *STATE.lock().unwrap_or_else(PoisonError::into_inner) = Some(State {
            line: line.0 as isize,
            process,
            control,
            shown: Shown::default(),
            button: RECT::default(),
        });
        let (tell, told) = mpsc::channel();
        let line = line.0 as isize;
        let thread = std::thread::spawn(move || run(line, &tell));
        match told.recv().ok().flatten() {
            Some(window) => Some(Self {
                window,
                thread: Some(thread),
            }),
            None => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Cover {
    /// Leave so much of the top of LINE's window free.
    pub fn leave_top(&self, height: i32) {
        TOP.store(height, Ordering::SeqCst);
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        LEAVING.store(true, Ordering::SeqCst);
        // SAFETY: as in `over`.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        *STATE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// The panel's own thread: it makes the window and serves it until it is closed.
fn run(line: isize, tell: &mpsc::Sender<Option<isize>>) {
    // SAFETY: plain calls into Windows; the window belongs to this thread from start to end.
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
            let _ = tell.send(None);
            return;
        };
        let class = w!("GlbLineReaderCover");
        let description = WNDCLASSW {
            lpfnWndProc: Some(serve),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        // Registered already by an earlier cover of this run: that is fine.
        RegisterClassW(&description);
        let window = CreateWindowExW(
            // Never the active window: showing it must not bring LINE in front of what the
            // user works in.
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Glacier Line Backuper"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            // The owner: Windows keeps the panel right above it.
            Some(HWND(line as *mut _)),
            None,
            Some(module.into()),
            None,
        );
        let Ok(window) = window else {
            let _ = tell.send(None);
            return;
        };
        SetTimer(Some(window), 1, TICK, None);
        place(window);
        let _ = tell.send(Some(window.0 as isize));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// LINE's file dialogs, which would come up above the panel.
fn dialogs_of(process: u32) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut after = None;
    // SAFETY: as in `Cover::over`.
    unsafe {
        while let Ok(window) = FindWindowExW(None, after, w!("#32770"), PCWSTR::null()) {
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == process && IsWindowVisible(window).as_bool() {
                found.push(window);
            }
            after = Some(window);
        }
    }
    found
}

/// Put the panel where LINE's window is, as large as it or as a bar at its top, and draw it
/// again if it has something new to show.
fn place(window: HWND) {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_mut() else { return };
    let line = HWND(state.line as *mut _);
    let (done, total) = state.control.progress();
    let shown = Shown {
        parked: state.control.parked(),
        pause_wanted: state.control.pause_wanted(),
        done,
        total,
    };
    // SAFETY: as in `Cover::over`.
    unsafe {
        let mut frame = RECT::default();
        let there = IsWindow(Some(line)).as_bool()
            && IsWindowVisible(line).as_bool()
            && !IsIconic(line).as_bool()
            && GetWindowRect(line, &mut frame).is_ok();
        if !there {
            let _ = SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
            return;
        }
        let (x, y, width, height) = if shown.parked {
            let width = BAR_WIDTH.min(frame.right - frame.left);
            (
                frame.left + (frame.right - frame.left - width) / 2,
                frame.top + TOP.load(Ordering::SeqCst).clamp(0, 80) + 4,
                width,
                BAR_HEIGHT,
            )
        } else {
            // The strip with the window's own buttons stays free: the user can still move the
            // window and put it away.
            let top = TOP.load(Ordering::SeqCst).clamp(0, 80);
            (
                frame.left,
                frame.top + top,
                frame.right - frame.left,
                frame.bottom - frame.top - top,
            )
        };
        let _ = SetWindowPos(
            window,
            None,
            x,
            y,
            width,
            height,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOZORDER,
        );
        if !shown.parked {
            // A dialog of LINE's goes behind the panel, not in front of it.
            for dialog in dialogs_of(state.process) {
                let _ = SetWindowPos(
                    dialog,
                    Some(window),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
        if shown != state.shown {
            state.shown = shown;
            let _ = InvalidateRect(Some(window), None, true);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Draw `text` into `area`.
unsafe fn write(
    canvas: HDC,
    text: &str,
    area: &mut RECT,
    size: i32,
    bold: bool,
    colour: u32,
    wrap: bool,
) {
    // Windows does not take a text without letters.
    if text.is_empty() {
        return;
    }
    // SAFETY: the canvas is the one Windows handed to `paint`; the font lives until deleted.
    unsafe {
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { 600 } else { 400 },
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let before = SelectObject(canvas, font.into());
        SetTextColor(canvas, COLORREF(colour));
        let mut text = wide(text);
        let format = if wrap {
            DT_CENTER | DT_WORDBREAK
        } else {
            DT_CENTER | DT_VCENTER | DT_SINGLELINE
        };
        DrawTextW(canvas, &mut text, area, format);
        SelectObject(canvas, before);
        let _ = DeleteObject(font.into());
    }
}

unsafe fn fill(canvas: HDC, area: &RECT, colour: u32) {
    // SAFETY: as in `write`.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(colour));
        FillRect(canvas, area, brush);
        let _ = DeleteObject(brush.into());
    }
}

// Colours as Windows wants them: 0x00BBGGRR.
const BACK: u32 = 0x0027_1b11;
const BUTTON: u32 = 0x0055_c706;
const BRIGHT: u32 = 0x00ff_ffff;
const DIM: u32 = 0x00b8_a394;

fn paint(window: HWND) {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_mut() else { return };
    let words = words();
    let shown = state.shown;
    // SAFETY: plain drawing calls between BeginPaint and EndPaint.
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let canvas = BeginPaint(window, &mut paint);
        let mut all = RECT::default();
        let _ = GetClientRect(window, &mut all);
        fill(canvas, &all, BACK);
        SetBkMode(canvas, TRANSPARENT);
        if shown.parked {
            // A bar: what it is on the left, the button on the right.
            let mut button = RECT {
                left: all.right - 104,
                top: 6,
                right: all.right - 8,
                bottom: all.bottom - 6,
            };
            let mut label = RECT {
                left: 8,
                top: 0,
                right: button.left - 8,
                bottom: all.bottom,
            };
            write(canvas, words.paused, &mut label, 16, false, BRIGHT, false);
            fill(canvas, &button, BUTTON);
            state.button = button;
            write(canvas, words.resume, &mut button, 16, true, BRIGHT, false);
        } else {
            let middle = (all.bottom - all.top) / 2;
            let mut title = RECT {
                left: 0,
                top: middle - 120,
                right: all.right,
                bottom: middle - 76,
            };
            write(canvas, words.running, &mut title, 30, true, BRIGHT, false);
            let mut count = RECT {
                left: 0,
                top: middle - 70,
                right: all.right,
                bottom: middle - 40,
            };
            let counted = match (shown.done, shown.total) {
                (0, 0) => String::new(),
                (done, 0) => format!("{} {done}", words.chats),
                (done, total) => format!("{} {done} / {total}", words.chats),
            };
            write(canvas, &counted, &mut count, 18, false, BRIGHT, false);
            let mut hint = RECT {
                left: 32,
                top: middle - 24,
                right: all.right - 32,
                bottom: middle + 44,
            };
            write(canvas, words.hint, &mut hint, 15, false, DIM, true);
            if shown.pause_wanted {
                let mut pausing = RECT {
                    left: 0,
                    top: middle + 60,
                    right: all.right,
                    bottom: middle + 100,
                };
                state.button = RECT::default();
                write(
                    canvas,
                    words.pausing,
                    &mut pausing,
                    16,
                    false,
                    BRIGHT,
                    false,
                );
            } else {
                let centre = all.right / 2;
                let mut button = RECT {
                    left: centre - 80,
                    top: middle + 60,
                    right: centre + 80,
                    bottom: middle + 100,
                };
                fill(canvas, &button, BUTTON);
                state.button = button;
                write(canvas, words.pause, &mut button, 17, true, BRIGHT, false);
            }
        }
        let _ = EndPaint(window, &paint);
    }
}

fn clicked(window: HWND, at: POINT) {
    let guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_ref() else { return };
    let button = state.button;
    if at.x >= button.left && at.x < button.right && at.y >= button.top && at.y < button.bottom {
        state.control.want_pause(!state.control.pause_wanted());
        drop(guard);
        place(window);
    }
}

unsafe extern "system" fn serve(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => {
            place(window);
            LRESULT(0)
        }
        WM_PAINT => {
            paint(window);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONUP => {
            // The place of the click: two signed 16-bit numbers in one.
            let at = POINT {
                x: i32::from((second.0 & 0xffff) as u16 as i16),
                y: i32::from(((second.0 >> 16) & 0xffff) as u16 as i16),
            };
            clicked(window, at);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Only this program takes the panel down, not Alt+F4.
            if LEAVING.load(Ordering::SeqCst) {
                // SAFETY: the window is this thread's own.
                let _ = unsafe { DestroyWindow(window) };
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: a plain call; it ends the loop in `run`.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: everything else is left to Windows, with what it handed in.
        _ => unsafe { DefWindowProcW(window, message, first, second) },
    }
}
