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
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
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
    EnumChildWindows, FindWindowExW, GetClassNameW, GetDlgCtrlID, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, PostMessageW, SW_SHOWNOACTIVATE, SendMessageW, ShowWindow, WM_CLOSE,
    WM_COMMAND, WM_SETTEXT,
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
}

fn text(value: windows::core::Result<BSTR>) -> String {
    value.map(|b| b.to_string()).unwrap_or_default()
}

impl WinLine {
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

    /// LINE's other windows (a menu that is open), read like the main one.
    fn other_windows(&mut self, class: &str) -> Vec<Node> {
        // SAFETY: as in `connect`.
        let tops = unsafe {
            self.automation
                .GetRootElement()
                .map(|desktop| self.children(&desktop))
                .unwrap_or_default()
        };
        let mut found = Vec::new();
        for top in tops {
            // SAFETY: as in `connect`.
            let ours = unsafe {
                top.CurrentProcessId()
                    .is_ok_and(|id| u32::try_from(id).ok() == Some(self.process))
                    && text(top.CurrentClassName()) == class
            };
            if ours {
                found.push(self.node(top, 0));
            }
        }
        found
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
        self.press(menu)?;
        trace("menu pressed");
        let mut item = None;
        let deadline = Instant::now() + Duration::from_secs(4);
        while item.is_none() && Instant::now() < deadline {
            sleep(Duration::from_millis(250));
            item = self
                .other_windows(MENU)
                .iter()
                .flat_map(|menu| menu.walk())
                .find(|n| SAVE_CHAT_LABELS.contains(&n.text()))
                .map(|n| n.handle);
        }
        let Some(item) = item else {
            // A chat without that item (an official account's, say), or a LINE in a language
            // not known here: close the menu again and say that it cannot be saved.
            let _ = self.press(menu);
            return Ok(None);
        };
        self.press(item)?;
        trace("save item pressed");

        let deadline = Instant::now() + Duration::from_secs(8);
        let dialog = loop {
            if let Some(dialog) = self.file_dialog() {
                break dialog;
            }
            if Instant::now() > deadline {
                bail!("LINE did not ask where to save the chat");
            }
            sleep(Duration::from_millis(200));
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

/// The field of a file dialog that takes the name of the file.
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
        // SAFETY: as in `file_dialog`.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                // Shown again, but without taking the keyboard from what the user is doing.
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                sleep(Duration::from_millis(500));
            }
        }
        self.tidy();
        Ok(())
    }

    fn end(&mut self) {
        self.tidy();
    }

    fn read(&mut self) -> Result<Node> {
        self.handles.clear();
        let window = self.window.clone();
        let mut root = self.node(window, 0);
        root.role = Role::Window;
        Ok(root)
    }

    /// LINE for Windows tells every row of a list, also those out of view.
    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        let root = self.read()?;
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        Ok(root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            .min_by(|a, b| near(&a.frame).total_cmp(&near(&b.frame)))
            .map(|n| n.children.clone())
            .unwrap_or_default())
    }

    fn press(&mut self, handle: usize) -> Result<()> {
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

    /// The lists cannot be moved from outside; they need not be, since they tell all their rows.
    fn scroll(&mut self, _list: Frame, _distance: f64) -> Result<bool> {
        Ok(false)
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
