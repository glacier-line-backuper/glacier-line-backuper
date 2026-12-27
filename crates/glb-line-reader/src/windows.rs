//! LINE for Windows, read through UI Automation.
//!
//! LINE describes its window to UI Automation the way it does to a screen reader: the chat list
//! with one sentence per chat, the open chat with one sentence per message. Elements are
//! pressed by asking them to act (the Invoke pattern), not with the mouse, so the pointer and
//! the keyboard stay the user's, and the window need not be in front.
//!
//! "Save chat" in the menu of a chat has LINE write the whole chat into a text file. The file
//! dialog that follows is the standard one of Windows; its name field and its button are plain
//! controls that take a text and a click as messages.

use crate::line::{SAVE_CHAT_LABELS, Window};
use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationValuePattern, TreeScope_Children,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_EditControlTypeId, UIA_InvokePatternId,
    UIA_ListControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId, UIA_ValuePatternId,
    UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowExW, GetClassNameW, GetDlgCtrlID, GetForegroundWindow,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW,
    SetWindowPos, ShowWindow, WM_CLOSE, WM_COMMAND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETTEXT, WindowFromPoint,
};
use windows::core::{BOOL, BSTR, PCWSTR, w};

/// What LINE's main window is called by the program itself.
const MAIN_WINDOW: &str = "AllInOneWindow";
/// The menu that opens from the header of a chat.
const MENU: &str = "LcContextMenu";

/// The standard buttons of a dialog, by their numbers.
const DIALOG_SAVE: usize = 1;
const DIALOG_CANCEL: usize = 2;

/// With `GLB_READER_TRACE` set, the steps are told on the error output, for diagnosis.
fn trace(step: &str) {
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        eprintln!("windows: {step}");
    }
}

/// LINE for Windows on this computer.
pub struct WinLine {
    automation: IUIAutomation,
    all: IUIAutomationCondition,
    window: IUIAutomationElement,
    hwnd: HWND,
    process: u32,
    /// The elements of the latest reading, by handle.
    handles: Vec<IUIAutomationElement>,
    /// What lets the user pause the run, and the cover that shows it over LINE's window.
    control: Option<std::sync::Arc<crate::control::Control>>,
    cover: Option<crate::cover::Cover>,
    front: Option<crate::front::Watch>,
    /// Whether LINE's window was put away when the run found it.
    was_small: bool,
    /// Where the lists of the latest reading are.
    lists: Vec<Frame>,
    /// How high the strip at the top of the window is that holds its own buttons.
    title_bar: f64,
    /// How large the window LINE shows a photo in was when the run first saw it.
    viewer_home: Option<(i32, i32)>,
    /// Where pictures of rows are kept with what LINE tells of them, if asked for.
    pieces: Option<Pieces>,
}

fn text(value: windows::core::Result<BSTR>) -> String {
    value.map(|b| b.to_string()).unwrap_or_default()
}

impl WinLine {
    /// How far the text Windows recognizes in the picture of LINE's window agrees with what
    /// LINE tells of the rows in view, and the language it was recognized in. Nothing is
    /// pressed and no chat is opened.
    pub fn picture_against_window(&mut self) -> Result<(crate::ocr::Agreement, String)> {
        let root = self.read()?;
        // Out of view the window draws nothing; give it a moment after it was brought back.
        sleep(Duration::from_millis(400));
        let (words, language) = crate::winocr::words_in(self.hwnd)?;
        Ok((crate::ocr::rows_against(&root, &words), language))
    }

    pub fn connect() -> Result<Self> {
        // SAFETY: plain calls into COM; the interfaces are released when they are dropped.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                    .context("UI Automation is not available on this Windows")?;
            let all = automation.CreateTrueCondition()?;
            let desktop = automation.GetRootElement()?;
            let windows = desktop.FindAll(TreeScope_Children, &all)?;
            let mut found = None;
            for index in 0..windows.Length()? {
                let window = windows.GetElement(index)?;
                if text(window.CurrentClassName()) == MAIN_WINDOW {
                    found = Some(window);
                    break;
                }
            }
            let window = found.context(
                "LINE's window is not open. Start LINE, sign in, and leave its window open \
                 (it may be behind other windows, but not closed to the notification area)",
            )?;
            let hwnd = window.CurrentNativeWindowHandle()?;
            let process = u32::try_from(window.CurrentProcessId()?).unwrap_or(0);
            Ok(Self {
                automation,
                all,
                window,
                hwnd,
                process,
                handles: Vec::new(),
                control: None,
                cover: None,
                front: None,
                was_small: false,
                lists: Vec::new(),
                viewer_home: None,
                pieces: Pieces::from_env(),
                title_bar: 0.0,
            })
        }
    }

    fn children(&self, element: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
        // SAFETY: as in `connect`.
        unsafe {
            let Ok(found) = element.FindAll(TreeScope_Children, &self.all) else {
                return Vec::new();
            };
            (0..found.Length().unwrap_or(0))
                .filter_map(|i| found.GetElement(i).ok())
                .collect()
        }
    }

    fn node(&mut self, element: IUIAutomationElement, depth: usize) -> Node {
        // SAFETY: as in `connect`.
        let (kind, class, label, frame) = unsafe {
            let frame = element.CurrentBoundingRectangle().map_or_else(
                |_| Frame::default(),
                |r| Frame {
                    x: f64::from(r.left),
                    y: f64::from(r.top),
                    width: f64::from(r.right - r.left),
                    height: f64::from(r.bottom - r.top),
                },
            );
            (
                element.CurrentControlType().ok(),
                text(element.CurrentClassName()),
                text(element.CurrentName()),
                frame,
            )
        };
        let role = match kind {
            Some(k) if k == UIA_ListControlTypeId => Role::List,
            Some(k) if k == UIA_TextControlTypeId => Role::Text,
            Some(k) if k == UIA_EditControlTypeId => Role::Edit,
            Some(k) if k == UIA_WindowControlTypeId => Role::Window,
            Some(k)
                if k == UIA_ButtonControlTypeId
                    || k == UIA_TabItemControlTypeId
                    || k == UIA_CheckBoxControlTypeId =>
            {
                Role::Button
            }
            _ => Role::Other,
        };
        let handle = self.handles.len();
        let inner = if depth < 40 {
            self.children(&element)
        } else {
            Vec::new()
        };
        self.handles.push(element);
        let children = inner
            .into_iter()
            .map(|child| self.node(child, depth + 1))
            .collect();
        Node {
            role,
            native_role: if class.is_empty() {
                format!("{role:?}")
            } else {
                class
            },
            label,
            value: String::new(),
            frame,
            handle,
            children,
        }
    }

    fn element(&self, handle: usize) -> Result<&IUIAutomationElement> {
        self.handles
            .get(handle)
            .context("that element is from an older reading of the window")
    }

    /// LINE's windows of that kind (a menu that is open), other than the main one.
    fn windows_of(&self, class: &str) -> Vec<(HWND, IUIAutomationElement)> {
        self.tops()
            .into_iter()
            .filter(|(_, _, own)| own == class)
            .map(|(top, element, _)| (top, element))
            .collect()
    }

    /// LINE's other windows that are to be seen, each with the name of its kind.
    fn tops(&self) -> Vec<(HWND, IUIAutomationElement, String)> {
        let mut tops = Vec::new();
        let mut after = None;
        // SAFETY: as in `file_dialog`.
        unsafe {
            while let Ok(window) = FindWindowExW(None, after, PCWSTR::null(), PCWSTR::null()) {
                let mut process = 0u32;
                GetWindowThreadProcessId(window, Some(&mut process));
                if window != self.hwnd
                    && IsWindowVisible(window).as_bool()
                    && (process == self.process || is_viewer(process))
                {
                    tops.push(window);
                }
                after = Some(window);
            }
        }
        let mut found = Vec::new();
        for top in tops {
            // SAFETY: as in `connect`.
            let element = unsafe { self.automation.ElementFromHandle(top) };
            let Ok(element) = element else { continue };
            // SAFETY: as in `connect`.
            let own = text(unsafe { element.CurrentClassName() });
            found.push((top, element, own));
        }
        found
    }

    /// LINE's other windows (a menu that is open), read like the main one.
    fn other_windows(&mut self, class: &str) -> Vec<Node> {
        self.windows_of(class)
            .into_iter()
            .map(|(_, element)| self.node(element, 0))
            .collect()
    }

    /// Close the menus LINE has open. Told to the menus themselves: a click elsewhere would
    /// be taken by whatever lies there.
    fn close_menus(&self) {
        for _ in 0..3 {
            let menus = self.windows_of(MENU);
            if menus.is_empty() {
                return;
            }
            for (menu, _) in menus {
                // SAFETY: as in `file_dialog`.
                let _ = unsafe { PostMessageW(Some(menu), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            sleep(Duration::from_millis(250));
        }
    }

    /// Press an element as a click of the mouse would, but told to LINE's window as messages:
    /// the pointer stays where it is, and LINE is not let in front of what the user works in,
    /// as it is when it is asked to act through UI Automation.
    /// A click told to one of LINE's windows at a place on the screen, however that window is
    /// covered. `twice` makes it a double click.
    fn click_in(&self, window: HWND, frame: Frame, twice: bool) -> Result<()> {
        let mut at = POINT {
            x: (frame.x + frame.width / 2.0) as i32,
            y: (frame.y + frame.height / 2.0) as i32,
        };
        // SAFETY: as in `click`.
        unsafe {
            let _ = ScreenToClient(window, &mut at);
            let place = LPARAM(((at.y as isize) << 16) | (at.x as isize & 0xffff));
            PostMessageW(Some(window), WM_MOUSEMOVE, WPARAM(0), place)?;
            PostMessageW(Some(window), WM_LBUTTONDOWN, WPARAM(1), place)?;
            PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), place)?;
            if twice {
                PostMessageW(Some(window), WM_LBUTTONDBLCLK, WPARAM(1), place)?;
                PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), place)?;
            }
        }
        Ok(())
    }

    fn click(&self, handle: usize) -> Result<()> {
        let element = self.element(handle)?;
        // SAFETY: as in `connect`; the handles come from Windows and are only passed back.
        unsafe {
            let frame = element.CurrentBoundingRectangle()?;
            let mut at = POINT {
                x: (frame.left + frame.right) / 2,
                y: (frame.top + frame.bottom) / 2,
            };
            let mut window = WindowFromPoint(at);
            let mut process = 0u32;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != self.process {
                // Something else lies over that place: the main window takes the click.
                window = self.hwnd;
            }
            let _ = ScreenToClient(window, &mut at);
            let place = LPARAM(((at.y as isize) << 16) | (at.x as isize & 0xffff));
            PostMessageW(Some(window), WM_MOUSEMOVE, WPARAM(0), place)?;
            PostMessageW(Some(window), WM_LBUTTONDOWN, WPARAM(1), place)?;
            PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), place)?;
        }
        Ok(())
    }

    /// Bring an element of a list into view by turning the wheel over its list, told to LINE's
    /// window as messages. Whether it is in view then.
    fn bring_into_view(&self, handle: usize) -> Result<bool> {
        let element = self.element(handle)?;
        for _ in 0..80 {
            // SAFETY: as in `connect`.
            let frame = unsafe { element.CurrentBoundingRectangle()? };
            let (x, y) = (
                f64::from(frame.left + frame.right) / 2.0,
                f64::from(frame.top + frame.bottom) / 2.0,
            );
            // The list the element is in: the one it lies in from left to right.
            let Some(list) = self
                .lists
                .iter()
                .find(|list| x >= list.x && x < list.x + list.width)
            else {
                return Ok(true);
            };
            let margin = f64::from(frame.bottom - frame.top) / 2.0;
            let off = if y < list.y + margin {
                y - (list.y + margin)
            } else if y > list.bottom() - margin {
                y - (list.bottom() - margin)
            } else {
                return Ok(true);
            };
            // One notch of the wheel moves a list by a few rows; far away, several at once.
            let notches = (off.abs() / 150.0).ceil().clamp(1.0, 12.0) as isize;
            let turn = if off < 0.0 { 120 } else { -120 } * notches;
            let (cx, cy) = (
                (list.x + list.width / 2.0) as isize,
                (list.y + list.height / 2.0) as isize,
            );
            // SAFETY: as in `file_dialog`.
            unsafe {
                PostMessageW(
                    Some(self.hwnd),
                    WM_MOUSEWHEEL,
                    WPARAM(((turn & 0xffff) << 16) as usize),
                    LPARAM((cy << 16) | (cx & 0xffff)),
                )?;
            }
            sleep(Duration::from_millis(120));
        }
        Ok(false)
    }

    /// A window that is put away (minimized) cannot be worked with: LINE does not open its
    /// menus then. It is shown again, without taking the keyboard from what the user is doing,
    /// and put away again when the run is over.
    fn show_behind(&mut self) {
        // SAFETY: as in `file_dialog`.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                self.was_small = true;
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                sleep(Duration::from_millis(500));
            }
        }
    }

    fn hold_front(&self, hold: bool) {
        if let Some(front) = &self.front {
            front.hold(hold);
        }
    }

    /// Ask an element to act, through UI Automation. LINE may come in front by that.
    fn invoke(&self, handle: usize) -> Result<()> {
        trace("pressed through UI Automation");
        let element = self.element(handle)?;
        // SAFETY: as in `connect`.
        unsafe {
            let pattern: IUIAutomationInvokePattern = element
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .context("that element cannot be pressed")?;
            pattern.Invoke()?;
        }
        Ok(())
    }

    /// Whether LINE has a window of that kind open within a moment.
    fn opens(&self, class: &str) -> bool {
        for _ in 0..7 {
            sleep(Duration::from_millis(120));
            if !self.windows_of(class).is_empty() {
                return true;
            }
        }
        false
    }

    /// Press something that opens a window of LINE's (a menu, a dialog).
    fn open_with(&mut self, handle: usize) -> Result<()> {
        if std::env::var_os("GLB_READER_INVOKE").is_some() {
            self.press(handle)
        } else {
            self.click(handle)
        }
    }

    /// The file dialog LINE has open, if any.
    fn file_dialog(&self) -> Option<HWND> {
        let mut after = None;
        // SAFETY: the window handles come from Windows and are only passed back to it.
        unsafe {
            while let Ok(window) = FindWindowExW(None, after, w!("#32770"), PCWSTR::null()) {
                let mut process = 0u32;
                GetWindowThreadProcessId(window, Some(&mut process));
                if process == self.process && IsWindowVisible(window).as_bool() {
                    return Some(window);
                }
                after = Some(window);
            }
        }
        None
    }

    fn save_open_chat(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        let root = self.read()?;
        trace("window read");
        let Some(menu) = Window::of(&root).menu_button(&root) else {
            trace("no menu button");
            return Ok(None);
        };
        // A menu left open would be closed by the click that is to open one.
        self.close_menus();
        // The menu closes when LINE is not in front any more: until its item is pressed, LINE
        // may be in front.
        self.hold_front(true);
        if let Err(error) = self.open_with(menu) {
            self.hold_front(false);
            return Err(error);
        }
        trace("menu pressed");
        // LINE does not take the click everywhere (not in a window that is not maximized):
        // then it is asked to act instead.
        if !self.opens(MENU) && self.invoke(menu).is_err() {
            self.hold_front(false);
            return Ok(None);
        }
        let mut item = None;
        let deadline = Instant::now() + Duration::from_secs(4);
        // How often the menu was read without finding the item: a menu that is there says
        // all it has at once, so a second look is the last.
        let mut without = 0;
        while item.is_none() && without < 2 && Instant::now() < deadline {
            sleep(Duration::from_millis(120));
            let menus = self.other_windows(MENU);
            item = menus
                .iter()
                .flat_map(|menu| menu.walk())
                .find(|n| SAVE_CHAT_LABELS.contains(&n.text()))
                .map(|n| n.handle);
            if !menus.is_empty() {
                without += 1;
                if without == 1 && std::env::var_os("GLB_READER_TRACE").is_some() {
                    // The words of LINE's own menu, to find out what a new version calls
                    // its items.
                    for node in menus.iter().flat_map(|menu| menu.walk()) {
                        if !node.text().is_empty() {
                            eprintln!("menu item: {:?} {}", node.role, node.text());
                        }
                    }
                }
            }
        }
        let Some(item) = item else {
            // A chat without that item (an official account's, say), or a LINE in a language
            // not known here: close the menu again and say that it cannot be saved.
            self.close_menus();
            self.hold_front(false);
            return Ok(None);
        };
        let pressed = self.open_with(item);
        self.hold_front(false);
        pressed?;
        trace("save item pressed");

        let started = Instant::now();
        let deadline = started + Duration::from_secs(8);
        let mut asked = false;
        let dialog = loop {
            if let Some(dialog) = self.file_dialog() {
                break dialog;
            }
            if !asked && started.elapsed() > Duration::from_millis(1200) {
                // The click did not reach the item: ask it to act.
                asked = true;
                if !self.windows_of(MENU).is_empty() {
                    let _ = self.invoke(item);
                }
            }
            if Instant::now() > deadline {
                bail!("LINE did not ask where to save the chat");
            }
            sleep(Duration::from_millis(100));
        };
        trace("dialog found");
        let target = folder.join(format!("{name}.txt"));
        let _ = std::fs::remove_file(&target);
        let wide: Vec<u16> = plain_path(&target).encode_utf16().chain([0]).collect();
        let field = name_field(dialog)
            .context("the dialog for saving the chat has no field for the name")?;
        // SAFETY: `wide` ends with a zero and lives until the call has returned.
        unsafe {
            SendMessageW(
                field,
                WM_SETTEXT,
                Some(WPARAM(0)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
        }
        trace("name given to the dialog");
        self.answer(dialog, DIALOG_SAVE)?;

        // The file is there once it has stopped growing and the dialog is gone.
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut last = None;
        loop {
            sleep(Duration::from_millis(400));
            let size = std::fs::metadata(&target).map(|m| m.len()).ok();
            let dialog = self.file_dialog();
            if size.is_some() && size == last && dialog.is_none() {
                return Ok(Some(target));
            }
            if dialog.is_some_and(|open| name_field(open).is_none()) {
                // Not the file dialog any more, but a notice on top of it.
                bail!("Windows would not save the chat to {}", target.display());
            }
            last = size;
            if Instant::now() > deadline {
                bail!("LINE did not save the chat");
            }
        }
    }

    /// Answer a dialog as its Save or its Cancel button would. Told to the dialog itself and
    /// not as a click on the button: a click only counts while the dialog is in front.
    fn answer(&self, dialog: HWND, button: usize) -> Result<()> {
        // SAFETY: as in `file_dialog`.
        unsafe { PostMessageW(Some(dialog), WM_COMMAND, WPARAM(button), LPARAM(0)) }
            .map_err(|e| anyhow!("the dialog for saving the chat could not be answered: {e}"))
    }

    /// Close a file dialog that was left open, and a notice on top of it.
    fn tidy(&mut self) {
        for _ in 0..4 {
            let Some(dialog) = self.file_dialog() else {
                return;
            };
            if name_field(dialog).is_some() {
                let _ = self.answer(dialog, DIALOG_CANCEL);
            } else {
                // SAFETY: as in `file_dialog`.
                let _ = unsafe { PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                sleep(Duration::from_millis(400));
                if self.file_dialog() == Some(dialog) {
                    let _ = self.answer(dialog, DIALOG_SAVE);
                }
            }
            sleep(Duration::from_millis(500));
        }
    }
}

/// The kind of window LINE shows one photo or video in.
const VIEWER_WINDOW: &str = "MediaViewerWindow";

/// The program LINE shows photos and videos with: a process of its own.
const VIEWER: &str = "linemediaplayer.exe";

/// Whether a process is LINE's viewer of photos and videos.
fn is_viewer(process: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    // SAFETY: the handle is closed again; the buffer outlives the call that fills it.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let told = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        told.is_ok()
            && String::from_utf16_lossy(&path[..length as usize])
                .to_lowercase()
                .ends_with(VIEWER)
    }
}

fn name_field(dialog: HWND) -> Option<HWND> {
    unsafe extern "system" fn look(window: HWND, out: LPARAM) -> BOOL {
        let mut class = [0u16; 32];
        // SAFETY: `out` is the pointer `name_field` gave, to a handle that outlives the call.
        unsafe {
            let length = GetClassNameW(window, &mut class);
            let class = String::from_utf16_lossy(&class[..usize::try_from(length).unwrap_or(0)]);
            if class == "Edit" && GetDlgCtrlID(window) == 1001 {
                *(out.0 as *mut HWND) = window;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut field = HWND::default();
    // SAFETY: the callback writes only through the pointer to `field`, during the call.
    unsafe {
        let _ = EnumChildWindows(Some(dialog), Some(look), LPARAM(&raw mut field as isize));
    }
    (!field.is_invalid()).then_some(field)
}

/// A path as a file dialog takes it: without the prefix Windows puts before full paths.
fn plain_path(path: &Path) -> String {
    let text = path.as_os_str().to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.into_owned()
    }
}

impl Screen for WinLine {
    fn begin(&mut self) -> Result<()> {
        if self.front.is_none() {
            self.front = Some(crate::front::Watch::over(
                self.process,
                is_viewer,
                self.control.clone(),
            ));
        }
        self.show_behind();
        self.tidy();
        if self.cover.is_none()
            && std::env::var_os("GLB_READER_NO_COVER").is_none()
            && let Some(control) = &self.control
        {
            self.cover = crate::cover::Cover::over(self.hwnd, std::sync::Arc::clone(control));
        }
        Ok(())
    }

    fn end(&mut self) {
        self.tidy();
        self.cover = None;
        // A moment more, for what LINE does after the last chat.
        sleep(Duration::from_millis(1500));
        self.front = None;
        // SAFETY: as in `file_dialog`.
        unsafe {
            // Put away again, if it was put away and the user did not turn to it meanwhile.
            if self.was_small && GetForegroundWindow() != self.hwnd {
                let _ = ShowWindow(self.hwnd, SW_SHOWMINNOACTIVE);
            }
        }
        self.was_small = false;
    }

    fn attach(&mut self, control: std::sync::Arc<crate::control::Control>) {
        self.control = Some(control);
    }

    fn tells_all_rows(&self) -> bool {
        true
    }

    fn read(&mut self) -> Result<Node> {
        self.show_behind();
        self.handles.clear();
        let window = self.window.clone();
        let mut root = self.node(window, 0);
        root.role = Role::Window;
        self.lists = root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List && n.frame.width > 50.0 && n.frame.height > 50.0)
            .map(|n| n.frame)
            .collect();
        // The strip at the top with the buttons of the window itself stays the user's.
        let top = root.frame.y;
        self.title_bar = root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::Button && n.frame.y - top < 12.0 && n.frame.height < 60.0)
            .map(|n| n.frame.bottom() - top)
            .fold(0.0, f64::max);
        if let Some(cover) = &self.cover {
            cover.leave_top(self.title_bar as i32);
        }
        Ok(root)
    }

    /// LINE for Windows tells every row of a list, also those out of view.
    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        let root = self.read()?;
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        let rows = root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            .min_by(|a, b| near(&a.frame).total_cmp(&near(&b.frame)))
            .map(|n| n.children.clone())
            .unwrap_or_default();
        if let Some(pieces) = &mut self.pieces
            && let Err(error) = pieces.keep(self.hwnd, &rows, list)
        {
            eprintln!("pieces: {error:#}");
        }
        Ok(rows)
    }

    fn reading_chat(&mut self, title: &str) {
        if let Some(pieces) = &mut self.pieces {
            pieces.chat = (!title.is_empty()).then(|| mark_of(title));
        }
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        // As a click told to the window where that can be done: asked to act through UI
        // Automation, LINE comes in front of what the user works in.
        if std::env::var_os("GLB_READER_INVOKE").is_none()
            && self.bring_into_view(handle).unwrap_or(false)
            && self.click(handle).is_ok()
        {
            return Ok(());
        }
        self.invoke(handle)
    }

    fn set_text(&mut self, handle: usize, text: &str) -> Result<()> {
        let element = self.element(handle)?;
        // SAFETY: as in `connect`.
        unsafe {
            let pattern: IUIAutomationValuePattern = element
                .GetCurrentPatternAs(UIA_ValuePatternId)
                .context("that field takes no text")?;
            pattern.SetValue(&BSTR::from(text))?;
        }
        Ok(())
    }

    /// A list tells all the rows it holds, in view or not. But LINE puts older messages into
    /// a chat only as the list is moved to where they would be, so the wheel is turned over
    /// it: told to LINE's window as messages, which leaves the pointer and the keyboard to the
    /// user.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        let at = (
            (list.x + list.width / 2.0) as isize,
            (list.y + list.height / 2.0) as isize,
        );
        // One notch of the wheel moves a list by a few rows.
        let mut notches = (distance.abs() / 100.0).ceil().clamp(1.0, 60.0) as isize;
        let turn = if distance > 0.0 { 120 } else { -120 };
        // SAFETY: as in `file_dialog`.
        unsafe {
            // The wheel is told where it is in the places of the screen.
            let place = LPARAM((at.1 << 16) | (at.0 & 0xffff));
            while notches > 0 {
                let now = notches.min(6);
                notches -= now;
                PostMessageW(
                    Some(self.hwnd),
                    WM_MOUSEWHEEL,
                    WPARAM((((turn * now) & 0xffff) << 16) as usize),
                    place,
                )?;
                sleep(Duration::from_millis(40));
            }
        }
        Ok(true)
    }

    fn shows_photos(&self) -> bool {
        true
    }

    fn photo_of_row(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        let viewers = |line: &Self| -> Vec<(HWND, IUIAutomationElement)> {
            line.tops()
                .into_iter()
                .filter(|(_, _, class)| class == VIEWER_WINDOW)
                .map(|(top, element, _)| (top, element))
                .collect()
        };
        // A viewer the user has open is theirs: nothing is done then.
        if !viewers(self).is_empty() {
            return Ok(None);
        }
        self.bring_into_view(handle)?;
        sleep(Duration::from_millis(250));
        // SAFETY: as in `connect`.
        let row = unsafe { self.element(handle)?.CurrentBoundingRectangle()? };
        let (left, right) = (f64::from(row.left), f64::from(row.right));
        // The photo is at the side of who sent it, below the line with the name.
        let y = f64::from(row.top) + f64::from(row.bottom - row.top) * 0.55;
        let places = if own {
            [right - 110.0, right - 220.0]
        } else {
            [left + 120.0, left + 230.0]
        };
        let mut viewer = None;
        'places: for x in places {
            for twice in [false, true] {
                let at = Frame {
                    x,
                    y,
                    width: 0.0,
                    height: 0.0,
                };
                self.click_in(self.hwnd, at, twice)?;
                let deadline = Instant::now() + Duration::from_millis(1800);
                while Instant::now() < deadline {
                    sleep(Duration::from_millis(150));
                    if let Some(found) = viewers(self).into_iter().next() {
                        viewer = Some(found);
                        break 'places;
                    }
                }
            }
        }
        let Some((viewer, element)) = viewer else {
            trace("no viewer came up for the row");
            return Ok(None);
        };
        // LINE opens the window smaller than it was closed, by the same amount each time: it
        // is put back to what it was, so that neither the pictures nor the user's window
        // shrink over a run.
        let size_of = |window: HWND| {
            let mut place = RECT::default();
            // SAFETY: a plain call with a value that lives through it.
            let _ = unsafe { GetWindowRect(window, &mut place) };
            (place.right - place.left, place.bottom - place.top)
        };
        let resize = |window: HWND, (width, height): (i32, i32)| {
            // SAFETY: a plain call; the window stays where and behind what it is.
            let _ = unsafe {
                SetWindowPos(
                    window,
                    None,
                    0,
                    0,
                    width,
                    height,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        };
        // LINE opens the window a little smaller than it was closed, unless its size was set
        // while it was open: so it is set every time, to what it was when the run first saw
        // it, and neither the pictures nor the user's window shrink over a run.
        let came = size_of(viewer);
        let home = *self.viewer_home.get_or_insert(came);
        let settle = |window: HWND| {
            resize(window, (home.0 + 1, home.1));
            resize(window, home);
        };
        settle(viewer);
        sleep(Duration::from_millis(250));
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            let now = size_of(viewer);
            eprintln!(
                "viewer: came {}x{}, now {}x{}",
                came.0, came.1, now.0, now.1
            );
        }
        // The photo is fetched while the viewer is up: wait until its picture stands still.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut last = None;
        let mut picture = None;
        while Instant::now() < deadline {
            sleep(Duration::from_millis(700));
            // Just started, the viewer may take its old size again a moment later.
            if size_of(viewer) != home {
                settle(viewer);
                last = None;
                continue;
            }
            let Ok(now) = crate::winocr::picture_at(viewer, 1) else {
                continue;
            };
            let mark = now.mark();
            let still = last == Some(mark);
            last = Some(mark);
            picture = Some(now);
            if still {
                break;
            }
        }
        // Below the photo the viewer may show a strip of the other photos of the chat; above
        // it, its own title strip.
        let strip = self
            .children(&element)
            .into_iter()
            .filter_map(|child| {
                // SAFETY: as in `connect`.
                unsafe {
                    (child.CurrentControlType().ok()? == UIA_ListControlTypeId)
                        .then(|| child.CurrentBoundingRectangle().ok())
                        .flatten()
                }
            })
            .map(|list| list.top)
            .min();
        let mut saved = None;
        if let Some(picture) = picture {
            let below = strip.map_or(0, |top| (picture.place.bottom - top + 13).max(0) as usize);
            let path = folder.join(format!("{name}.png"));
            match picture.save_inside(26, below, &path) {
                Ok(Some((width, height))) => {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        eprintln!(
                            "photo pictured: {width}x{height} of a window {}x{}",
                            picture.width, picture.height
                        );
                    }
                    saved = Some(path);
                }
                Ok(None) => trace("the viewer showed nothing to keep"),
                Err(error) => {
                    let _ = std::fs::remove_file(&path);
                    trace(&format!("the picture could not be written: {error:#}"));
                }
            }
        }
        // SAFETY: as in `file_dialog`.
        let _ = unsafe { PostMessageW(Some(viewer), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !viewers(self).is_empty() {
            sleep(Duration::from_millis(150));
        }
        Ok(saved)
    }

    fn save_chat(&mut self, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        let outcome = self.save_open_chat(folder, name);
        if outcome.is_err() {
            self.tidy();
        }
        outcome
    }

    fn describe(&self) -> String {
        "LINE for Windows".to_string()
    }
}

/// A short name for a text that does not give the text away.
fn mark_of(text: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Pictures of the rows of a chat with what LINE tells of each: what a reader of text can be
/// taught and judged with. Only kept when `GLB_READER_PIECES` names a folder; everything
/// stays in that folder.
struct Pieces {
    folder: std::path::PathBuf,
    /// The chat being read, by a mark of its title.
    chat: Option<String>,
    /// The rows kept already.
    known: std::collections::HashSet<String>,
}

impl Pieces {
    fn from_env() -> Option<Self> {
        let folder = std::path::PathBuf::from(std::env::var_os("GLB_READER_PIECES")?);
        std::fs::create_dir_all(folder.join("rows")).ok()?;
        Some(Self {
            folder,
            chat: None,
            known: std::collections::HashSet::new(),
        })
    }

    /// Keep the rows that are whole in view, each once.
    fn keep(&mut self, window: HWND, rows: &[Node], list: Frame) -> Result<()> {
        use std::io::Write;
        let Some(chat) = self.chat.clone() else {
            return Ok(());
        };
        let wanted: Vec<&Node> = rows
            .iter()
            .filter(|row| {
                let f = row.frame;
                f.y >= list.y && f.bottom() <= list.bottom() && f.height >= 8.0 && f.width >= 8.0
            })
            .filter(|row| row.walk().iter().any(|n| !n.text().trim().is_empty()))
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        let picture = crate::winocr::picture_at(window, 1)?;
        let (wide, high) = (picture.width as usize, picture.height as usize);
        let mut index = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.folder.join("rows.jsonl"))?;
        for row in wanted {
            let told: Vec<&Node> = row
                .walk()
                .into_iter()
                .filter(|n| !n.text().trim().is_empty())
                .collect();
            let words: String = told.iter().map(|n| n.text()).collect::<Vec<_>>().join("\n");
            let name = mark_of(&format!("{chat}|{}|{words}", row.frame.height));
            if !self.known.insert(name.clone()) {
                continue;
            }
            let left = (row.frame.x - f64::from(picture.place.left)).max(0.0) as usize;
            let top = (row.frame.y - f64::from(picture.place.top)).max(0.0) as usize;
            let right = (left + row.frame.width as usize).min(wide);
            let bottom = (top + row.frame.height as usize).min(high);
            if right <= left + 8 || bottom <= top + 8 {
                continue;
            }
            let mut pixels = Vec::with_capacity((right - left) * (bottom - top) * 3);
            for y in top..bottom {
                for x in left..right {
                    let at = (y * wide + x) * 4;
                    // The window's picture is blue, green, red.
                    pixels.extend([
                        picture.points[at + 2],
                        picture.points[at + 1],
                        picture.points[at],
                    ]);
                }
            }
            let png = crate::vlm::encode(&pixels, (right - left) as u32, (bottom - top) as u32)?;
            std::fs::write(self.folder.join("rows").join(format!("{name}.png")), png)?;
            let parts: Vec<serde_json::Value> = told
                .iter()
                .map(|n| {
                    serde_json::json!({
                        "role": n.native_role,
                        "label": n.label,
                        "value": n.value,
                        "x": n.frame.x - row.frame.x,
                        "y": n.frame.y - row.frame.y,
                        "width": n.frame.width,
                        "height": n.frame.height,
                    })
                })
                .collect();
            writeln!(
                index,
                "{}",
                serde_json::json!({
                    "file": format!("{name}.png"),
                    "chat": chat,
                    "width": right - left,
                    "height": bottom - top,
                    "parts": parts,
                })
            )?;
        }
        Ok(())
    }
}
