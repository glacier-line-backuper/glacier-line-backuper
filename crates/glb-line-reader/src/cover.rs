//! The cover over LINE's window while its chats are read (Windows).
//!
//! While the reader goes through a chat, LINE's window changes by itself, and a click of the
//! user's in it would send the reading astray. So a cover lies over the window that takes the
//! clicks. The user can shrink it to a small bar and watch: see `helper.rs`, which says what
//! is on it. Where a program that uses this library lets a run pause, the bar is there too, and
//! LINE is the user's again until they press continue.
//!
//! The panel is a window of this program that LINE's window owns: Windows keeps it right above
//! LINE's window and nowhere else, so other programs are not covered, and it goes away with
//! this program whatever happens.

use crate::control::Control;
use crate::helper::{self, Area, Part, Picture, Shown};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreatePen, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EndPaint, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FillRect, HDC, InvalidateRect, PAINTSTRUCT,
    PS_SOLID, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowExW, GetClientRect, GetMessageW, GetWindowRect, GetWindowThreadProcessId, IDC_ARROW,
    IsIconic, IsWindow, IsWindowVisible, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// The words on the cover, in the language of this Windows, and the font they are in.
fn words() -> (&'static helper::Words, PCWSTR) {
    // SAFETY: a plain call without arguments.
    match (unsafe { GetUserDefaultUILanguage() }) & 0x3ff {
        0x04 => (helper::words("zh"), w!("Microsoft JhengHei UI")),
        0x11 => (helper::words("ja"), w!("Yu Gothic UI")),
        0x1e => (helper::words("th"), w!("Leelawadee UI")),
        _ => (helper::words("en"), w!("Segoe UI")),
    }
}

struct State {
    /// LINE's window, as a number: a handle may not cross threads as such.
    line: isize,
    process: u32,
    control: Arc<Control>,
    shown: Shown,
    /// What was drawn last, and so where the buttons are.
    picture: Picture,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Set when the panel is to go; a close asked for by anyone else is not followed.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// How much of the top of LINE's window the panel leaves free; less than nothing: not told yet.
static TOP: AtomicI32 = AtomicI32::new(-1);
/// What is left free until it is told, in units of a screen at 100 %.
const USUAL_TOP: f64 = 34.0;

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
            picture: Picture::default(),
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
            // All of it is drawn again when LINE's window gets another size.
            style: CS_HREDRAW | CS_VREDRAW,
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
    let shown = Shown::of(&state.control);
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
        // The strip with the window's own buttons stays free: the user can still move the
        // window and put it away.
        let scale = scale_of(window);
        let top = match TOP.load(Ordering::SeqCst) {
            told @ 0.. => told.min(80),
            _ => (USUAL_TOP * scale).round() as i32,
        };
        let units = |length: i32| f64::from(length) / scale;
        let area = helper::area(
            &shown,
            units(frame.right - frame.left),
            units(frame.bottom - frame.top),
            units(top),
        );
        let dots = |length: f64| (length * scale).round() as i32;
        let (x, y) = (frame.left + dots(area.x), frame.top + dots(area.y));
        let (width, height) = (dots(area.width), dots(area.height));
        let _ = SetWindowPos(
            window,
            None,
            x,
            y,
            width,
            height,
            SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOZORDER,
        );
        if !shown.is_bar() {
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
            let _ = InvalidateRect(Some(window), None, false);
        }
    }
}

/// How much larger than at 100 % things are drawn where the window is.
fn scale_of(window: HWND) -> f64 {
    // SAFETY: a plain call with a window of this program.
    match unsafe { GetDpiForWindow(window) } {
        0 => 1.0,
        dots => f64::from(dots) / 96.0,
    }
}

/// A colour as Windows wants it: the red last.
fn colour(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16 & 0xff)
}

fn dots(area: &Area, scale: f64) -> RECT {
    let at = |length: f64| (length * scale).round() as i32;
    RECT {
        left: at(area.x),
        top: at(area.y),
        right: at(area.x + area.width),
        bottom: at(area.y + area.height),
    }
}

/// Draw one part of the cover.
unsafe fn draw(canvas: HDC, part: &Part, scale: f64, font: PCWSTR) {
    // SAFETY: the canvas is the one `paint` made; what is made here lives until deleted here.
    unsafe {
        match part {
            Part::Field {
                area,
                radius,
                colour: filled,
                edge,
            } => {
                let place = dots(area, scale);
                let round = (radius * 2.0 * scale).round() as i32;
                let brush = CreateSolidBrush(colour(*filled));
                let pen = CreatePen(PS_SOLID, 1, colour(edge.unwrap_or(*filled)));
                let brush_before = SelectObject(canvas, brush.into());
                let pen_before = SelectObject(canvas, pen.into());
                let _ = RoundRect(
                    canvas,
                    place.left,
                    place.top,
                    place.right,
                    place.bottom,
                    round,
                    round,
                );
                SelectObject(canvas, brush_before);
                SelectObject(canvas, pen_before);
                let _ = DeleteObject(brush.into());
                let _ = DeleteObject(pen.into());
            }
            Part::Text {
                area,
                text,
                size,
                bold,
                colour: ink,
                middle,
            } => {
                let font = CreateFontW(
                    -(size * scale).round() as i32,
                    0,
                    0,
                    0,
                    if *bold { 600 } else { 400 },
                    0,
                    0,
                    0,
                    FONT_CHARSET(1),
                    FONT_OUTPUT_PRECISION(0),
                    FONT_CLIP_PRECISION(0),
                    CLEARTYPE_QUALITY,
                    0,
                    font,
                );
                let before = SelectObject(canvas, font.into());
                SetTextColor(canvas, colour(*ink));
                let mut place = dots(area, scale);
                let mut letters: Vec<u16> = text.encode_utf16().collect();
                let across = if *middle { DT_CENTER } else { DT_LEFT };
                let down = if text.contains('\n') {
                    DT_WORDBREAK
                } else {
                    DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
                };
                DrawTextW(
                    canvas,
                    &mut letters,
                    &mut place,
                    across | down | DT_NOPREFIX,
                );
                SelectObject(canvas, before);
                let _ = DeleteObject(font.into());
            }
        }
    }
}

fn paint(window: HWND) {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_mut() else { return };
    let (words, font) = words();
    let scale = scale_of(window);
    // SAFETY: plain drawing calls between BeginPaint and EndPaint; what is made here is
    // deleted here.
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let screen = BeginPaint(window, &mut paint);
        let mut all = RECT::default();
        let _ = GetClientRect(window, &mut all);
        state.picture = Picture::of(
            &state.shown,
            words,
            f64::from(all.right) / scale,
            f64::from(all.bottom) / scale,
        );
        // Drawn out of sight and shown at once: the time changes every second, and the cover
        // is not to flicker.
        let canvas = CreateCompatibleDC(Some(screen));
        let sheet = CreateCompatibleBitmap(screen, all.right.max(1), all.bottom.max(1));
        let before = SelectObject(canvas, sheet.into());
        let ground = CreateSolidBrush(colour(helper::CREAM));
        FillRect(canvas, &all, ground);
        let _ = DeleteObject(ground.into());
        SetBkMode(canvas, TRANSPARENT);
        for part in &state.picture.parts {
            draw(canvas, part, scale, font);
        }
        let _ = BitBlt(
            screen,
            0,
            0,
            all.right,
            all.bottom,
            Some(canvas),
            0,
            0,
            SRCCOPY,
        );
        SelectObject(canvas, before);
        let _ = DeleteObject(sheet.into());
        let _ = DeleteDC(canvas);
        let _ = EndPaint(window, &paint);
    }
}

fn clicked(window: HWND, at: POINT) {
    let guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = guard.as_ref() else { return };
    let scale = scale_of(window);
    let pressed = state
        .picture
        .at(f64::from(at.x) / scale, f64::from(at.y) / scale);
    if let Some(button) = pressed {
        helper::press(button, &state.control);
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
