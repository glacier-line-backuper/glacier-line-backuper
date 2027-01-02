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
use crate::ui::{Frame, Node, Older, Role, Screen};
use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Ole::SafeArrayDestroy;
use windows::Win32::UI::Accessibility::{
    AutomationElementMode_Full, CUIAutomation, IUIAutomation, IUIAutomation2,
    IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationElementArray, IUIAutomationInvokePattern, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, TreeScope, TreeScope_Children, TreeScope_Element, TreeScope_Subtree,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID,
    UIA_CheckBoxControlTypeId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
    UIA_EditControlTypeId, UIA_InvokePatternId, UIA_ListControlTypeId, UIA_NamePropertyId,
    UIA_TabItemControlTypeId, UIA_TextControlTypeId, UIA_ValuePatternId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowExW, GetClassNameW, GetDlgCtrlID, GetForegroundWindow,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SendMessageW,
    SetWindowPos, ShowWindow, WM_CLOSE, WM_COMMAND, WM_GETTEXT, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETTEXT, WindowFromPoint,
};
use windows::core::{BOOL, BSTR, Interface, PCWSTR, w};

mod looks;
mod plain;
pub use crate::plain::Plain;
use looks::{FIRST, Gathered, Grasp, Id, Pace};

/// What LINE's main window is called by the program itself.
const MAIN_WINDOW: &str = "AllInOneWindow";
/// The menu that opens from the header of a chat.
const MENU: &str = "LcContextMenu";

/// The standard buttons of a dialog, by their numbers.
const DIALOG_SAVE: usize = 1;
const DIALOG_CANCEL: usize = 2;

/// With `GLB_READER_TRACE` set, the steps are told on the error output, for diagnosis.
fn trace(step: &str) {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let began = BEGAN.get_or_init(Instant::now);
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        eprintln!("windows: {:.1} s: {step}", began.elapsed().as_secs_f64());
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
    /// Of each element of the latest reading: its class, its words and where it is.
    told: Vec<(String, String, Frame)>,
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
    pieces: Option<crate::pieces::Pieces>,
    /// Whether LINE had saved the file of the row last asked for before, and so offers no
    /// saving of it again.
    saved_before: bool,
    /// What LINE has laid over the top of the message list in the latest reading: the
    /// announcements of a chat, which open into a panel that covers much of it.
    covers: Vec<Frame>,
    /// Whether a panel over the list was told of already, for the chat that is open.
    cover_told: bool,
    /// Whether the row last asked for its photo had no line of links under it: a chat of a
    /// kind in which LINE offers no saving.
    no_links: bool,
    /// How the window is asked in bulk, once that was seen to tell the same.
    bulk: Option<Bulk>,
    /// Whether that was tried.
    tried: bool,
    pace: Pace,
    /// For diagnosis: read every list both ways and count what differs.
    both: bool,
    /// How many times the rows of a list were read.
    looks: usize,
    /// The list that was read last, its rows, and how deep in the window it is.
    listed: Option<Listed>,
}

/// A list whose rows were read once as a whole, so that its top is enough from then on.
struct Listed {
    element: IUIAutomationElement,
    depth: usize,
    gathered: Gathered,
    /// Whether its top was asked for since: the rows told are the gathered ones then.
    by_top: bool,
}

/// What is asked along when elements are fetched, so that they need not be asked one by one.
struct Bulk {
    /// An element with everything in it.
    whole: IUIAutomationCacheRequest,
    /// An element alone.
    alone: IUIAutomationCacheRequest,
}

/// What an element tells of itself.
struct Told {
    kind: Option<UIA_CONTROLTYPE_ID>,
    class: String,
    label: String,
    frame: Frame,
}

/// The window without what is in its lists.
struct Outline {
    /// Each list, where it is and how deep in the window.
    lists: Vec<(IUIAutomationElement, Frame, usize)>,
    buttons: Vec<Frame>,
    top: f64,
}

/// How deep the window is followed.
const DEEPEST: usize = 40;
/// How long LINE is given to answer for a whole list, in milliseconds.
const PATIENCE: u32 = 8000;

fn text(value: windows::core::Result<BSTR>) -> String {
    value.map(|b| b.to_string()).unwrap_or_default()
}

fn framed(value: windows::core::Result<RECT>) -> Frame {
    value.map_or_else(
        |_| Frame::default(),
        |r| Frame {
            x: f64::from(r.left),
            y: f64::from(r.top),
            width: f64::from(r.right - r.left),
            height: f64::from(r.bottom - r.top),
        },
    )
}

fn role_of(kind: Option<UIA_CONTROLTYPE_ID>) -> Role {
    match kind {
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
    }
}

/// How far two lists are from being in the same place.
fn apart(one: &Frame, other: &Frame) -> f64 {
    (one.x - other.x).abs() + (one.y - other.y).abs()
}

/// The elements of an answer. No answer without an error is how Windows says "none"; an
/// error is an error here, never an empty list.
fn elements(
    answer: windows::core::Result<IUIAutomationElementArray>,
) -> Result<Vec<IUIAutomationElement>> {
    let array = match answer {
        Ok(array) => array,
        Err(error) if error.code().is_ok() => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    // SAFETY: as in `connect`.
    unsafe {
        (0..array.Length()?)
            .map(|index| Ok(array.GetElement(index)?))
            .collect()
    }
}

impl Bulk {
    /// `filter` tells which elements count: the same must be told as when asked one by one.
    fn new(automation: &IUIAutomation, filter: &IUIAutomationCondition) -> Result<Self> {
        let request = |scope: TreeScope| -> Result<IUIAutomationCacheRequest> {
            // SAFETY: as in `connect`.
            unsafe {
                let request = automation.CreateCacheRequest()?;
                for property in [
                    UIA_ControlTypePropertyId,
                    UIA_ClassNamePropertyId,
                    UIA_NamePropertyId,
                    UIA_BoundingRectanglePropertyId,
                ] {
                    request.AddProperty(property)?;
                }
                request.SetTreeScope(scope)?;
                request.SetTreeFilter(filter)?;
                // The elements stay ones that can be pressed.
                request.SetAutomationElementMode(AutomationElementMode_Full)?;
                Ok(request)
            }
        };
        Ok(Self {
            whole: request(TreeScope_Subtree)?,
            alone: request(TreeScope_Element)?,
        })
    }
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
        // For measuring: `old` asks for every element on its own, `both` reads both ways.
        let way = std::env::var("GLB_READER_TREE").ok();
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
                told: Vec::new(),
                control: None,
                cover: None,
                front: None,
                was_small: false,
                lists: Vec::new(),
                viewer_home: None,
                pieces: crate::pieces::Pieces::from_env(),
                title_bar: 0.0,
                no_links: false,
                saved_before: false,
                covers: Vec::new(),
                cover_told: false,
                bulk: None,
                tried: false,
                pace: if way.as_deref() == Some("old") {
                    Pace::single()
                } else {
                    Pace::default()
                },
                both: way.as_deref() == Some("both"),
                looks: 0,
                listed: None,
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
        let told = unsafe {
            Told {
                frame: framed(element.CurrentBoundingRectangle()),
                kind: element.CurrentControlType().ok(),
                class: text(element.CurrentClassName()),
                label: text(element.CurrentName()),
            }
        };
        let inner = if depth < DEEPEST {
            self.children(&element)
        } else {
            Vec::new()
        };
        let mut node = self.kept(element, told);
        node.children = inner
            .into_iter()
            .map(|child| self.node(child, depth + 1))
            .collect();
        node
    }

    /// Keep an element of this reading under a handle.
    fn kept(&mut self, element: IUIAutomationElement, told: Told) -> Node {
        let role = role_of(told.kind);
        let handle = self.handles.len();
        self.handles.push(element);
        self.told
            .push((told.class.clone(), told.label.clone(), told.frame));
        Node {
            role,
            native_role: if told.class.is_empty() {
                format!("{role:?}")
            } else {
                told.class
            },
            label: told.label,
            value: String::new(),
            frame: told.frame,
            handle,
            children: Vec::new(),
        }
    }

    /// What was fetched along with an element.
    fn cached(element: &IUIAutomationElement) -> Result<Told> {
        // SAFETY: as in `connect`.
        unsafe {
            Ok(Told {
                kind: Some(element.CachedControlType()?),
                class: text(element.CachedClassName()),
                label: text(element.CachedName()),
                frame: framed(element.CachedBoundingRectangle()),
            })
        }
    }

    /// As [`WinLine::node`], of an element that was fetched with everything in it.
    fn cached_node(&mut self, element: IUIAutomationElement, depth: usize) -> Result<Node> {
        let told = Self::cached(&element)?;
        let inner = if depth < DEEPEST {
            // SAFETY: as in `connect`.
            elements(unsafe { element.GetCachedChildren() })?
        } else {
            Vec::new()
        };
        let mut node = self.kept(element, told);
        node.children = inner
            .into_iter()
            .map(|child| self.cached_node(child, depth + 1))
            .collect::<Result<_>>()?;
        Ok(node)
    }

    /// The whole window in one question.
    fn window_in_bulk(&mut self, bulk: &Bulk) -> Result<Node> {
        self.handles.clear();
        self.told.clear();
        // SAFETY: as in `connect`.
        let window = unsafe { self.window.BuildUpdatedCache(&bulk.whole)? };
        self.cached_node(window, 0)
    }

    /// The whole window, every element on its own.
    fn window_singly(&mut self) -> Node {
        self.handles.clear();
        self.told.clear();
        self.node(self.window.clone(), 0)
    }

    /// The window without what is in its lists: one question for each element that is no list.
    /// What it costs does not grow with the chat.
    fn outline(&self, bulk: &Bulk) -> Result<Outline> {
        // SAFETY: as in `connect`.
        let window = unsafe { self.window.BuildUpdatedCache(&bulk.alone)? };
        let mut outline = Outline {
            lists: Vec::new(),
            buttons: Vec::new(),
            top: Self::cached(&window)?.frame.y,
        };
        let mut open = vec![(window, 0)];
        while let Some((element, depth)) = open.pop() {
            let told = Self::cached(&element)?;
            match role_of(told.kind) {
                Role::List => {
                    outline.lists.push((element, told.frame, depth));
                    continue;
                }
                Role::Button => outline.buttons.push(told.frame),
                _ => {}
            }
            if depth < DEEPEST {
                // SAFETY: as in `connect`.
                let inner = elements(unsafe {
                    element.FindAllBuildCache(TreeScope_Children, &self.all, &bulk.alone)
                })?;
                open.extend(inner.into_iter().rev().map(|child| (child, depth + 1)));
            }
        }
        Ok(outline)
    }

    /// Take the way in bulk only if it tells this window exactly as asking one by one does:
    /// the same elements in the same order, called the same, in the same places. What the
    /// second way told is handed out.
    fn try_bulk(&mut self) -> Node {
        self.tried = true;
        // SAFETY: as in `connect`.
        let filters = unsafe {
            [
                ("raw", self.automation.RawViewCondition()),
                ("control", self.automation.ControlViewCondition()),
            ]
        };
        for (name, filter) in filters {
            let Ok(bulk) = filter
                .map_err(anyhow::Error::from)
                .and_then(|filter| Bulk::new(&self.automation, &filter))
            else {
                continue;
            };
            // LINE may change something between two readings: a second try.
            for _ in 0..2 {
                let at_once = self.window_in_bulk(&bulk);
                let outline = self.outline(&bulk);
                let singly = self.window_singly();
                let (at_once, outline) = match (at_once, outline) {
                    (Ok(at_once), Ok(outline)) => (at_once, outline),
                    (Err(error), _) | (_, Err(error)) => {
                        trace(&format!("in bulk ({name}): {error:#}"));
                        break;
                    }
                };
                let unlike = looks::unlike(
                    std::slice::from_ref(&at_once),
                    std::slice::from_ref(&singly),
                );
                let lists = looks::outer_lists(&singly);
                let same_lists = lists.len() == outline.lists.len()
                    && lists
                        .iter()
                        .zip(&outline.lists)
                        .all(|((node, deep), (_, frame, depth))| {
                            node.frame == *frame && deep == depth
                        });
                trace(&format!(
                    "in bulk ({name}): {} elements, {} differ, {} elsewhere, lists {}",
                    self.handles.len(),
                    unlike.elements,
                    unlike.places,
                    if same_lists {
                        "the same"
                    } else {
                        "not the same"
                    }
                ));
                if unlike == looks::Unlike::default() && same_lists {
                    self.bulk = Some(bulk);
                    return singly;
                }
            }
        }
        trace("reading in bulk does not tell the same: every element is asked on its own");
        self.window_singly()
    }

    fn whole_window(&mut self) -> Node {
        if self.pace.grasp() == Grasp::Single {
            return self.window_singly();
        }
        if !self.tried {
            return self.try_bulk();
        }
        // A window whose list takes long to tell is not asked for in one question either.
        if self.pace.grasp() == Grasp::List
            && let Some(bulk) = self.bulk.take()
        {
            let read = self.window_in_bulk(&bulk);
            self.bulk = Some(bulk);
            match read {
                Ok(root) => return root,
                Err(error) => {
                    trace(&format!("the window in bulk: {error:#}"));
                    self.pace.failed();
                }
            }
        }
        self.window_singly()
    }

    /// What is remembered of a window that was read: its lists, and the strip at the top with
    /// the buttons of the window itself, which stays the user's.
    fn remember(&mut self, lists: impl Iterator<Item = Frame>, buttons: &[Frame], top: f64) {
        self.lists = lists
            .filter(|frame| frame.width > 50.0 && frame.height > 50.0)
            .collect();
        self.title_bar = buttons
            .iter()
            .filter(|frame| frame.y - top < 12.0 && frame.height < 60.0)
            .map(|frame| frame.bottom() - top)
            .fold(0.0, f64::max);
        if let Some(cover) = &self.cover {
            cover.leave_top(self.title_bar as i32);
        }
    }

    /// The rows of the list nearest to a place, out of a reading of the whole window.
    fn rows_of_window(&mut self, list: Frame) -> Result<Vec<Node>> {
        let root = self.read()?;
        Ok(root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            .min_by(|a, b| apart(&a.frame, &list).total_cmp(&apart(&b.frame, &list)))
            .map(|n| n.children.clone())
            .unwrap_or_default())
    }

    /// The same rows without reading the rest of the window. The list is looked for in the
    /// window anew at every look, as before, so one that LINE has taken away or put
    /// elsewhere is never read on.
    fn rows_of_list(&mut self, bulk: &Bulk, list: Frame) -> Result<Vec<Node>> {
        let outline = self.outline(bulk)?;
        self.remember(
            outline.lists.iter().map(|(_, frame, _)| *frame),
            &outline.buttons,
            outline.top,
        );
        self.handles.clear();
        self.told.clear();
        let Some((element, _, depth)) = outline
            .lists
            .into_iter()
            .min_by(|(_, a, _), (_, b, _)| apart(a, &list).total_cmp(&apart(b, &list)))
        else {
            return Ok(Vec::new());
        };
        if self.pace.grasp() == Grasp::List {
            let began = Instant::now();
            let patient = self.automation.cast::<IUIAutomation2>().ok();
            // SAFETY: as in `connect`.
            let fetched = unsafe {
                let usual = patient.as_ref().and_then(|p| p.TransactionTimeout().ok());
                if let Some(patient) = &patient {
                    let _ = patient.SetTransactionTimeout(PATIENCE);
                }
                let fetched = element.BuildUpdatedCache(&bulk.whole);
                if let (Some(patient), Some(usual)) = (&patient, usual) {
                    let _ = patient.SetTransactionTimeout(usual);
                }
                fetched
            };
            self.pace.took(began.elapsed());
            let fetched = fetched?;
            // SAFETY: as in `connect`.
            let ids = elements(unsafe { fetched.GetCachedChildren() })?
                .iter()
                .map(|row| self.id(row))
                .collect();
            let rows = self.cached_node(fetched, depth)?.children;
            self.listed = Gathered::new(ids, rows.clone()).map(|gathered| Listed {
                element,
                depth,
                gathered,
                by_top: false,
            });
            return Ok(rows);
        }
        // SAFETY: as in `connect`.
        let rows = elements(unsafe {
            element.FindAllBuildCache(TreeScope_Children, &self.all, &bulk.alone)
        })?;
        let mut ids = Vec::new();
        // While LINE fetches messages this takes long: the user need not wait for its end.
        // (A look that begins after they asked to stop is the last one, and is finished.)
        let stopped = self.stopping();
        let rows = rows
            .into_iter()
            .map(|row| {
                if !stopped && self.stopping() {
                    anyhow::bail!("stopped by the user");
                }
                // SAFETY: as in `connect`.
                let row = unsafe { row.BuildUpdatedCache(&bulk.whole)? };
                ids.push(self.id(&row));
                self.cached_node(row, depth + 1)
            })
            .collect::<Result<Vec<_>>>()?;
        self.listed = Gathered::new(ids, rows.clone()).map(|gathered| Listed {
            element,
            depth,
            gathered,
            by_top: false,
        });
        Ok(rows)
    }

    /// By what Windows tells an element from every other; empty where it does not.
    fn id(&self, element: &IUIAutomationElement) -> Id {
        // SAFETY: as in `connect`; the array is copied as long as Windows says it is, and
        // given back the way Windows asks for.
        unsafe {
            let Ok(array) = element.GetRuntimeId() else {
                return Id::new();
            };
            let mut numbers = std::ptr::null_mut();
            let count = self
                .automation
                .IntSafeArrayToNativeArray(array, &mut numbers);
            let _ = SafeArrayDestroy(array);
            let Ok(count) = count else {
                return Id::new();
            };
            if numbers.is_null() {
                return Id::new();
            }
            let id = std::slice::from_raw_parts(numbers, usize::try_from(count).unwrap_or(0));
            let id = id.to_vec();
            CoTaskMemFree(Some(numbers.cast()));
            id
        }
    }

    /// One row after the other from the top of a list, until `enough` says so.
    fn from_top(
        &mut self,
        list: &IUIAutomationElement,
        depth: usize,
        mut enough: impl FnMut(&mut Vec<(Id, Node)>) -> bool,
    ) -> Result<bool> {
        /// So many rows are asked for singly at most: with more, the whole list is as quick.
        const MOST: usize = 300;
        let Some(bulk) = self.bulk.take() else {
            return Ok(false);
        };
        let mut top = Vec::new();
        // SAFETY: as in `connect`.
        let read = (|| unsafe {
            let walker: IUIAutomationTreeWalker = self.automation.CreateTreeWalker(&self.all)?;
            let mut next = walker.GetFirstChildElementBuildCache(list, &bulk.whole);
            while top.len() < MOST {
                let row = match next {
                    Ok(row) => row,
                    // No answer without an error: that was the last row.
                    Err(error) if error.code().is_ok() => break,
                    Err(error) => return Err(error.into()),
                };
                next = walker.GetNextSiblingElementBuildCache(&row, &bulk.whole);
                top.push((self.id(&row), self.cached_node(row, depth + 1)?));
                if enough(&mut top) {
                    return Ok(true);
                }
            }
            Ok(false)
        })();
        self.bulk = Some(bulk);
        read
    }

    /// As [`Screen::older`], of the list that was read last.
    fn older_in(&mut self, listed: &mut Listed, list: Frame) -> Result<Older> {
        // The list still has to be where it was, or something else is read.
        // SAFETY: as in `connect`.
        let place = framed(unsafe { listed.element.CurrentBoundingRectangle() });
        if apart(&place, &list) > 4.0 {
            return Ok(Older::Unknown);
        }
        let (handles, told) = (self.handles.len(), self.told.len());
        let mut first = None;
        let mut same = false;
        let gathered = &listed.gathered;
        self.from_top(&listed.element, listed.depth, |top| {
            first = top.first().map(|(_, row)| row.frame.y);
            same = gathered.same_top(top);
            top.len() >= FIRST
        })?;
        self.handles.truncate(handles);
        self.told.truncate(told);
        let Some(first) = first else {
            return Ok(Older::Unknown);
        };
        if same {
            listed.gathered.stands_at(first);
            return Ok(Older::None { top: first });
        }
        let gathered = &mut listed.gathered;
        let before = gathered.rows().len();
        let began = Instant::now();
        let laid = self.from_top(&listed.element, listed.depth, |top| gathered.lay(top))?;
        trace(&format!(
            "older: {} rows, {} before, {} ms{}",
            gathered.rows().len(),
            before,
            began.elapsed().as_millis(),
            if laid { "" } else { ", not reached" }
        ));
        if !laid {
            return Ok(Older::Unknown);
        }
        listed.by_top = true;
        Ok(Older::Came)
    }

    fn stopping(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| control.stopping())
    }

    /// Where the first or the last row of the list that was read last stands now.
    fn edge_row(&self, list: Frame, last: bool) -> Option<Frame> {
        let listed = self.listed.as_ref()?;
        let bulk = self.bulk.as_ref()?;
        // SAFETY: as in `connect`.
        unsafe {
            let place = framed(listed.element.CurrentBoundingRectangle());
            if apart(&place, &list) > 4.0 {
                return None;
            }
            let walker = self.automation.CreateTreeWalker(&self.all).ok()?;
            let row = if last {
                walker.GetLastChildElementBuildCache(&listed.element, &bulk.alone)
            } else {
                walker.GetFirstChildElementBuildCache(&listed.element, &bulk.alone)
            };
            Some(Self::cached(&row.ok()?).ok()?.frame)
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
            let list = self.free(*list);
            let list = &list;
            let margin = (f64::from(frame.bottom - frame.top) / 2.0).min(list.height / 2.0 - 1.0);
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

    /// Look in a new reading of the window for what an element of the latest one told of:
    /// the same kind and words, nearest to where it was. The other elements stay as read.
    fn find_again(&mut self, handle: usize) {
        let Some((class, label, frame)) = self.told.get(handle).cloned() else {
            return;
        };
        let handles = std::mem::take(&mut self.handles);
        let told = std::mem::take(&mut self.told);
        let read = self.read().is_ok();
        let new_handles = std::mem::replace(&mut self.handles, handles);
        let new_told = std::mem::replace(&mut self.told, told);
        if !read {
            return;
        }
        let far = |other: &Frame| (other.x - frame.x).abs() + (other.y - frame.y).abs();
        let found = new_told
            .iter()
            .enumerate()
            .filter(|(_, (c, l, _))| *c == class && *l == label)
            .min_by(|(_, a), (_, b)| far(&a.2).total_cmp(&far(&b.2)))
            .map(|(at, _)| at);
        if let Some(at) = found {
            self.handles[handle] = new_handles[at].clone();
            self.told[handle] = new_told[at].clone();
        }
    }

    fn press_once(&mut self, handle: usize) -> Result<()> {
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

    /// The part of a list nothing lies over: LINE lays the announcements of a chat over the
    /// top of its messages, and opened they cover much of the list. A turn of the wheel or a
    /// click there would go to them, not to the list.
    fn free(&self, list: Frame) -> Frame {
        let top = self
            .covers
            .iter()
            .filter(|cover| {
                cover.y < list.y + 2.0
                    && cover.bottom() > list.y
                    && cover.x < list.x + list.width
                    && cover.x + cover.width > list.x
            })
            .map(Frame::bottom)
            .fold(list.y, f64::max)
            .min(list.bottom());
        Frame {
            x: list.x,
            y: top,
            width: list.width,
            height: list.bottom() - top,
        }
    }

    /// Bring the foot of a row, where LINE draws the links for saving, into view by turning
    /// the wheel over its list. Whether it is in view then.
    fn foot_into_view(&self, handle: usize) -> Result<bool> {
        let element = self.element(handle)?;
        for _ in 0..60 {
            // SAFETY: as in `connect`.
            let frame = unsafe { element.CurrentBoundingRectangle()? };
            let x = f64::from(frame.left + frame.right) / 2.0;
            let Some(list) = self
                .lists
                .iter()
                .find(|list| x >= list.x && x < list.x + list.width)
            else {
                return Ok(false);
            };
            let list = self.free(*list);
            let list = &list;
            if list.height < FOOT + 40.0 {
                return Ok(false);
            }
            let foot = f64::from(frame.bottom);
            let off = if foot - FOOT < list.y {
                foot - FOOT - list.y
            } else if foot > list.bottom() + 0.5 {
                // (The last row of a chat ends where the list ends.)
                foot - list.bottom()
            } else {
                return Ok(true);
            };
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
            sleep(Duration::from_millis(150));
        }
        Ok(false)
    }

    /// Where on the screen the "Save as" under a row is, by a picture of LINE's window: LINE
    /// tells nothing of those links to UI Automation.
    fn save_link(&self, handle: usize) -> Result<Option<Under>> {
        // SAFETY: as in `connect`.
        let row = unsafe { self.element(handle)?.CurrentBoundingRectangle()? };
        let picture = crate::winocr::picture_at(self.hwnd, 1)?;
        let (left, top) = (picture.place.left, picture.place.top);
        let within = |value: i32, most: i32| value.clamp(0, most) as usize;
        // Only what lies in the list: above it LINE may show something else.
        let x = f64::from(row.left + row.right) / 2.0;
        let list_top = self
            .lists
            .iter()
            .find(|list| x >= list.x && x < list.x + list.width)
            .map_or(row.top, |list| self.free(*list).y as i32);
        let band = crate::links::Band {
            left: within(row.left - left, picture.width),
            right: within(row.right - left, picture.width),
            top: within(
                (row.bottom - FOOT as i32).max(list_top) - top,
                picture.height,
            ),
            bottom: within(row.bottom - top, picture.height),
        };
        let found = crate::links::links(&picture.points, picture.width as usize, band);
        if found.is_none() && std::env::var_os("GLB_READER_TRACE").is_some() {
            eprintln!(
                "windows: under the row, {}",
                crate::links::told(&picture.points, picture.width as usize, band)
            );
        }
        // The place in the picture becomes the place on the screen.
        Ok(found.map(|found| match found {
            crate::links::Links::Offered { save_as: x, y, .. } => Under::SaveAs(Frame {
                x: f64::from(left) + x as f64,
                y: f64::from(top) + y as f64,
                width: 0.0,
                height: 0.0,
            }),
            crate::links::Links::Saved => Under::Saved,
        }))
    }

    /// Close the windows of LINE's that were not there `before`: a notice that something
    /// cannot be saved, or whatever else a click brought up.
    fn close_new(&self, before: &[HWND]) -> bool {
        let mut closed = false;
        for (top, _, _) in self.tops() {
            if !before.contains(&top) {
                closed = true;
                // SAFETY: as in `file_dialog`.
                let _ = unsafe { PostMessageW(Some(top), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
        }
        closed
    }

    /// Have LINE save what a row of the open chat stands for (a photo, a video, a file) as the
    /// file it is, through the "Save as" LINE draws under the row and the file dialog that
    /// follows. `Ok(None)` where the row has no such link or LINE does not have the file any
    /// more.
    fn save_row(&mut self, handle: usize, folder: &Path, name: &str) -> Result<Option<PathBuf>> {
        self.no_links = false;
        self.saved_before = false;
        if self.file_dialog().is_some() {
            self.tidy();
        }
        if !self.foot_into_view(handle)? {
            trace("the foot of the row did not come into view");
            return Ok(None);
        }
        // The list may still be moving: a second and a third look.
        let mut link = None;
        for _ in 0..3 {
            sleep(Duration::from_millis(250));
            link = self.save_link(handle)?;
            if link.is_some() {
                break;
            }
        }
        let link = match link {
            Some(Under::SaveAs(place)) => place,
            Some(Under::Saved) => {
                self.saved_before = true;
                trace("LINE has saved the file of that row before and offers no saving again");
                return Ok(None);
            }
            None => {
                self.no_links = true;
                trace("no links for saving under the row");
                return Ok(None);
            }
        };
        let before: Vec<HWND> = self.tops().into_iter().map(|top| top.0).collect();
        self.click_in(self.hwnd, link, false)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        let dialog = loop {
            if let Some(dialog) = self.file_dialog()
                && name_field(dialog).is_some()
            {
                break dialog;
            }
            if Instant::now() > deadline {
                let notice = self.close_new(&before);
                self.tidy();
                trace(if notice {
                    "LINE answered with a notice, not with the dialog for saving"
                } else {
                    "LINE did not ask where to save"
                });
                return Ok(None);
            }
            sleep(Duration::from_millis(100));
        };
        let field =
            name_field(dialog).context("the dialog for saving has no field for the name")?;
        // The name LINE proposes tells what kind of file it is.
        let mut ending = None;
        for _ in 0..10 {
            let mut proposed = [0u16; 520];
            // SAFETY: the buffer outlives the call, which is told how long it is.
            let length = unsafe {
                SendMessageW(
                    field,
                    WM_GETTEXT,
                    Some(WPARAM(proposed.len())),
                    Some(LPARAM(proposed.as_mut_ptr() as isize)),
                )
            }
            .0;
            let length = usize::try_from(length).unwrap_or(0).min(proposed.len());
            let proposed = String::from_utf16_lossy(&proposed[..length]);
            ending = Path::new(proposed.trim())
                .extension()
                .map(|ending| ending.to_string_lossy().to_lowercase())
                .filter(|ending| {
                    (1..=5).contains(&ending.len())
                        && ending.chars().all(|c| c.is_ascii_alphanumeric())
                });
            if ending.is_some() {
                break;
            }
            sleep(Duration::from_millis(150));
        }
        let Some(ending) = ending else {
            trace("the name LINE proposed tells no kind of file");
            self.answer(dialog, DIALOG_CANCEL)?;
            return Ok(None);
        };
        let target = folder.join(format!("{name}.{ending}"));
        let _ = std::fs::remove_file(&target);
        let wide: Vec<u16> = plain_path(&target).encode_utf16().chain([0]).collect();
        // SAFETY: `wide` ends with a zero and lives until the call has returned.
        unsafe {
            SendMessageW(
                field,
                WM_SETTEXT,
                Some(WPARAM(0)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
        }
        self.answer(dialog, DIALOG_SAVE)?;
        // The file is there once it has stopped growing and the dialog is gone. LINE may have
        // to fetch it first; where it cannot, it says so in a window of its own.
        let started = Instant::now();
        let mut last = None;
        let mut still = 0;
        loop {
            sleep(Duration::from_millis(300));
            let size = std::fs::metadata(&target).map(|m| m.len()).ok();
            let dialog = self.file_dialog();
            if dialog.is_some_and(|open| name_field(open).is_none()) {
                // Not the file dialog any more, but a notice on top of it.
                self.tidy();
                let _ = std::fs::remove_file(&target);
                trace("Windows would not save the file there");
                return Ok(None);
            }
            if dialog.is_none() {
                still = if size.is_some_and(|size| size > 0) && size == last {
                    still + 1
                } else {
                    0
                };
                if still >= 2 {
                    self.close_new(&before);
                    return Ok(Some(target));
                }
                if size.is_none() && self.tops().iter().any(|top| !before.contains(&top.0)) {
                    self.close_new(&before);
                    trace("LINE answered with a notice: the file is not to be had");
                    return Ok(None);
                }
            }
            last = size;
            let waited = started.elapsed();
            if (size.is_none() && waited > Duration::from_secs(45))
                || waited > Duration::from_secs(240)
            {
                self.tidy();
                self.close_new(&before);
                let _ = std::fs::remove_file(&target);
                trace("LINE did not save the file");
                return Ok(None);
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

/// What LINE calls the panel with the announcements of a chat, which lies over the top of
/// its messages.
const ANNOUNCEMENTS: &str = "ChatAnnouncementPanel";

/// What LINE has drawn under a row: the link that saves it, with its place on the screen, or
/// the line that says LINE has saved it before.
enum Under {
    SaveAs(Frame),
    Saved,
}

/// How far above the end of a row the links for saving are looked for.
const FOOT: f64 = 64.0;

/// The kind of window LINE shows one photo or video in.
const VIEWER_WINDOW: &str = "MediaViewerWindow";

/// The program LINE shows photos and videos with: a process of its own.
const VIEWER: &str = "linemediaplayer.exe";

/// Whether a process is LINE's viewer of photos and videos.
fn is_viewer(process: u32) -> bool {
    program_of(process).is_some_and(|path| path.to_lowercase().ends_with(VIEWER))
}

/// The path of the program a process runs.
fn program_of(process: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    // SAFETY: the handle is closed again; the buffer outlives the call that fills it.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return None;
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
        told.ok()?;
        Some(String::from_utf16_lossy(&path[..length as usize]))
    }
}

/// The version a program file says it is.
fn version_of_file(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let path = windows::core::HSTRING::from(path);
    // SAFETY: the buffer is as long as it was asked to be and outlives what points into it;
    // the block is read only where it is as long as what is read.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut told = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, told.as_mut_ptr().cast()).ok()?;
        let mut block = std::ptr::null_mut();
        let mut length = 0;
        let found = VerQueryValueW(
            told.as_ptr().cast(),
            windows::core::w!("\\"),
            &mut block,
            &mut length,
        );
        if !found.as_bool() || (length as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        let info = block.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
        Some(format!(
            "{}.{}.{}.{}",
            high >> 16,
            high & 0xffff,
            low >> 16,
            low & 0xffff
        ))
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

impl WinLine {
    /// The whole window as a PNG file with each of its points as it is, and where it is on
    /// the screen: for collecting pictures to measure LINE's layout on.
    pub fn window_png(&mut self) -> Result<(Vec<u8>, Frame)> {
        self.show_behind();
        let picture = crate::winocr::picture_at(self.hwnd, 1)?;
        let frame = Frame {
            x: f64::from(picture.place.left),
            y: f64::from(picture.place.top),
            width: f64::from(picture.width),
            height: f64::from(picture.height),
        };
        Ok((picture.part(frame)?.png, frame))
    }

    /// Which ways of acting an element of the latest reading offers, by their numbers.
    pub fn patterns(&self, handle: usize) -> Vec<i32> {
        let Ok(element) = self.element(handle) else {
            return Vec::new();
        };
        // SAFETY: as in `connect`.
        (10000..10035)
            .filter(|id| unsafe {
                element
                    .GetCurrentPattern(windows::Win32::UI::Accessibility::UIA_PATTERN_ID(*id))
                    .is_ok_and(|p| !windows::core::Interface::as_raw(&p).is_null())
            })
            .collect()
    }

    /// Move the list an element is in until the element is in view.
    pub fn show(&mut self, handle: usize) -> Result<bool> {
        self.bring_into_view(handle)
    }

    /// Whether a part of the window is drawn in one colour, but for where `but` lies over it:
    /// the share of its points that are not of its commonest colour.
    pub fn drawn_over(&mut self, part: Frame, but: Option<Frame>) -> Result<(usize, usize)> {
        let picture = crate::winocr::picture_at(self.hwnd, 1)?;
        let (left, top) = (f64::from(picture.place.left), f64::from(picture.place.top));
        let mut counts = std::collections::HashMap::new();
        let mut all = 0;
        for y in part.y as i64..part.bottom() as i64 {
            for x in part.x as i64..(part.x + part.width) as i64 {
                let (fx, fy) = (x as f64, y as f64);
                if but.is_some_and(|b| {
                    fx >= b.x - 2.0
                        && fx < b.x + b.width + 2.0
                        && fy >= b.y - 2.0
                        && fy < b.bottom() + 2.0
                }) {
                    continue;
                }
                let (px, py) = (x - left as i64, y - top as i64);
                if px < 0
                    || py < 0
                    || px >= i64::from(picture.width)
                    || py >= i64::from(picture.height)
                {
                    continue;
                }
                let at = (py as usize * picture.width as usize + px as usize) * 4;
                let colour = (
                    picture.points[at],
                    picture.points[at + 1],
                    picture.points[at + 2],
                );
                *counts.entry(colour).or_insert(0usize) += 1;
                all += 1;
            }
        }
        let most = counts.values().copied().max().unwrap_or(0);
        Ok((all - most, all))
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
            && control.shows_cover()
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
        let mut root = self.whole_window();
        root.role = Role::Window;
        self.covers = root
            .walk()
            .into_iter()
            .filter(|n| n.native_role == ANNOUNCEMENTS && n.frame.height > 1.0)
            .map(|n| n.frame)
            .collect();
        let of = |role: Role| -> Vec<Frame> {
            root.walk()
                .into_iter()
                .filter(|n| n.role == role)
                .map(|n| n.frame)
                .collect()
        };
        self.remember(of(Role::List).into_iter(), &of(Role::Button), root.frame.y);
        Ok(root)
    }

    /// LINE for Windows tells every row of a list, also those out of view.
    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        self.show_behind();
        if let Some(listed) = self.listed.as_ref().filter(|listed| listed.by_top) {
            return Ok(listed.gathered.rows().to_vec());
        }
        self.listed = None;
        self.looks += 1;
        let stopped = self.stopping();
        let began = Instant::now();
        let mut grasp = self.pace.grasp();
        let mut rows = Vec::new();
        if grasp != Grasp::Single
            && let Some(bulk) = self.bulk.take()
        {
            let read = self.rows_of_list(&bulk, list);
            self.bulk = Some(bulk);
            match read {
                Ok(read) => {
                    self.pace.answered();
                    rows = read;
                }
                Err(error) if !stopped && self.stopping() => return Err(error),
                Err(error) => {
                    trace(&format!("the list in bulk: {error:#}"));
                    self.pace.failed();
                }
            }
        }
        // Nothing read that way: the whole window is read, as if there were no other way.
        if rows.is_empty() {
            grasp = Grasp::Single;
            rows = self.rows_of_window(list)?;
        }
        let mut told = format!(
            "look {}: {} ms, {} elements, {} rows, {}",
            self.looks,
            began.elapsed().as_millis(),
            self.handles.len(),
            rows.len(),
            match grasp {
                Grasp::List => "list",
                Grasp::Rows => "row by row",
                Grasp::Single => "window",
            }
        );
        if self.both && grasp != Grasp::Single {
            let handles = std::mem::take(&mut self.handles);
            let kept = std::mem::take(&mut self.told);
            let pace = std::mem::replace(&mut self.pace, Pace::single());
            let began = Instant::now();
            let singly = self.rows_of_window(list);
            let took = began.elapsed().as_millis();
            let elements = self.handles.len();
            self.handles = handles;
            self.told = kept;
            self.pace = pace;
            let singly = singly?;
            let unlike = looks::unlike(&rows, &singly);
            told.push_str(&format!(
                "; the old way {took} ms, {elements} elements, {} rows, {} differ, {} elsewhere",
                singly.len(),
                unlike.elements,
                unlike.places
            ));
        }
        trace(&told);
        if let Some(pieces) = &mut self.pieces
            && let Err(error) = pieces.keep(&rows, list, || shot_of(self.hwnd))
        {
            eprintln!("pieces: {error:#}");
        }
        Ok(rows)
    }

    fn reading_chat(&mut self, title: &str) {
        self.cover_told = false;
        if let Some(pieces) = &mut self.pieces {
            pieces.reading(title);
        }
    }

    /// LINE goes half a screen at most for one message of the wheel, however far that tells it
    /// to go: a long way is told in many.
    fn go(&mut self, list: Frame, distance: f64) -> Result<bool> {
        /// What moves the list as far as one message can.
        const NOTCHES: isize = 12;
        let (x, y) = (list.x + list.width / 2.0, list.y + list.height / 2.0);
        // (Half a screen is taken for less than it is: going too far does no harm.)
        let times = (distance.abs() / (list.height * 0.4)).ceil() + 1.0;
        let turn = if distance > 0.0 { NOTCHES } else { -NOTCHES } * 120;
        let place = LPARAM(((y as isize) << 16) | (x as isize & 0xffff));
        for _ in 0..times.min(150.0) as usize {
            // SAFETY: as in `scroll`.
            unsafe {
                PostMessageW(
                    Some(self.hwnd),
                    WM_MOUSEWHEEL,
                    WPARAM(((turn & 0xffff) << 16) as usize),
                    place,
                )?;
            }
            sleep(Duration::from_millis(4));
        }
        Ok(true)
    }

    fn to_newest(&mut self, window: &Node, list: Frame) -> bool {
        let Some(arrow) = looks::arrow_down(window, list) else {
            trace("no button to the newest message");
            return false;
        };
        if let Err(error) = self.press(arrow.handle) {
            trace(&format!("the button to the newest message: {error:#}"));
            return false;
        }
        // LINE puts other rows into the list then. Turned in the middle of that, the wheel
        // would hold it where it was: the button goes when LINE is done.
        let began = Instant::now();
        let mut asked = false;
        while began.elapsed() < Duration::from_secs(8) && !self.stopping() {
            sleep(Duration::from_millis(150));
            // A click told to LINE's window may come to nothing while something lies over it.
            if !asked && began.elapsed() > Duration::from_millis(1500) {
                asked = true;
                if let Err(error) = self.invoke(arrow.handle) {
                    trace(&format!("the button could not be asked to act: {error:#}"));
                }
            }
            let Some(bulk) = self.bulk.take() else {
                sleep(Duration::from_secs(1));
                break;
            };
            let outline = self.outline(&bulk);
            self.bulk = Some(bulk);
            if outline.is_ok_and(|outline| !outline.buttons.contains(&arrow.frame)) {
                break;
            }
        }
        trace(&format!(
            "to the newest message by LINE's own button: {} ms",
            began.elapsed().as_millis()
        ));
        true
    }

    fn first_row(&mut self, list: Frame) -> Option<f64> {
        self.edge_row(list, false).map(|row| row.y)
    }

    fn end_of_list(&mut self, list: Frame) -> Option<f64> {
        self.edge_row(list, true).map(|row| row.bottom())
    }

    fn older(&mut self, list: Frame) -> Result<Older> {
        self.show_behind();
        // (With both ways asked for, each look is a whole one: that is for measuring.)
        let Some(mut listed) = self.listed.take().filter(|_| !self.both) else {
            return Ok(Older::Unknown);
        };
        // LINE may put rows in between two questions, and then one of them is not answered.
        let mut answer = self.older_in(&mut listed, list);
        for _ in 0..3 {
            if answer.is_ok() {
                break;
            }
            sleep(Duration::from_millis(60));
            answer = self.older_in(&mut listed, list);
        }
        match answer {
            Ok(Older::Unknown) => Ok(Older::Unknown),
            Ok(older) => {
                self.listed = Some(listed);
                Ok(older)
            }
            Err(error) => {
                trace(&format!("the top of the list: {error:#}"));
                Ok(Older::Unknown)
            }
        }
    }

    fn tell_anew(&mut self) -> bool {
        self.listed.take_if(|listed| listed.by_top).is_some()
    }

    fn draws_unread(&mut self, row: usize) -> Option<bool> {
        // SAFETY: as in `connect`.
        let row = framed(unsafe { self.element(row).ok()?.CurrentBoundingRectangle() });
        crate::unread::drawn_in(&self.picture(row).ok()??)
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        // LINE may draw a list anew between the reading and the pressing: then what was
        // told of is gone, and Windows says so. It is looked for in a new reading.
        let mut tries = 0;
        loop {
            match self.press_once(handle) {
                Ok(()) => return Ok(()),
                Err(error) if tries >= 3 => return Err(error),
                Err(_) => {
                    tries += 1;
                    trace("what was to be pressed is gone, the window is read again");
                    sleep(Duration::from_millis(300));
                    self.find_again(handle);
                }
            }
        }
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
        let whole = list;
        let list = self.free(list);
        if list.height < whole.height - 8.0 && !self.cover_told {
            self.cover_told = true;
            trace(&format!(
                "something lies over the top of the list: {:.0} of {:.0} are free",
                list.height, whole.height
            ));
        }
        if list.height < 24.0 {
            return Ok(false);
        }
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

    fn keeps_photos_whole(&self) -> bool {
        true
    }

    fn photo_of_row(
        &mut self,
        handle: usize,
        _own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        let outcome = self.save_row(handle, folder, name);
        if outcome.is_err() {
            self.tidy();
        }
        outcome
    }

    fn file_of_row(
        &mut self,
        handle: usize,
        _own: bool,
        folder: &Path,
        name: &str,
        _sent_as: &str,
        _not_before: chrono::NaiveDate,
    ) -> Result<Option<PathBuf>> {
        let outcome = self.save_row(handle, folder, name);
        if outcome.is_err() {
            self.tidy();
        }
        outcome
    }

    fn saved_before(&self) -> bool {
        self.saved_before
    }

    fn photo_pictured_of_row(
        &mut self,
        handle: usize,
        own: bool,
        folder: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>> {
        // Only where LINE offers no saving: a photo it would not save any more shows
        // nothing worth a picture either.
        if !self.no_links {
            return Ok(None);
        }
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
        let mut outcome = self.save_open_chat(folder, name);
        if matches!(outcome, Ok(None)) {
            // Right after a chat has been opened LINE may not open its menu yet: once more.
            trace("the chat's menu gave no saving: one more try");
            sleep(Duration::from_millis(2500));
            outcome = self.save_open_chat(folder, name);
        }
        if outcome.is_err() {
            self.tidy();
        }
        outcome
    }

    /// The window is asked for its own picture, so it is the same whether the window is in
    /// front, behind others or under the cover.
    fn picture(&mut self, part: Frame) -> Result<Option<crate::ui::Picture>> {
        crate::winocr::picture_of(self.hwnd)?.part(part).map(Some)
    }

    /// The window's own picture in its own size: nothing of other windows is in it.
    fn shown(&mut self, list: Frame) -> Result<Option<crate::keep::Shown>> {
        let picture = crate::winocr::picture_at(self.hwnd, 1)?.part(list)?;
        let (left, top) = (picture.left, picture.top);
        Ok(Some(crate::keep::Shown::of(
            crate::keep::Dots::Png(picture.png),
            list,
            left,
            top,
            picture.scale,
        )))
    }

    fn line_version(&self) -> Option<String> {
        let program = program_of(self.process)?;
        crate::version_in(&program).or_else(|| version_of_file(&program))
    }

    fn describe(&self) -> String {
        "LINE for Windows".to_string()
    }
}

/// A picture of LINE's window for the rows to be cut from.
fn shot_of(window: HWND) -> Result<crate::pieces::Shot> {
    let picture = crate::winocr::picture_at(window, 1)?;
    // The window's picture is blue, green, red and one more.
    let rgb = picture
        .points
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|point| [point[2], point[1], point[0]])
        .collect();
    Ok(crate::pieces::Shot {
        rgb,
        width: picture.width as usize,
        height: picture.height as usize,
        left: f64::from(picture.place.left),
        top: f64::from(picture.place.top),
        scale: 1.0,
    })
}

impl WinLine {
    /// How much larger than at 100 % Windows draws the window.
    pub fn scale(&self) -> f64 {
        // SAFETY: as in `file_dialog`.
        let dots = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd) };
        if dots == 0 {
            1.0
        } else {
            f64::from(dots) / 96.0
        }
    }

    /// Turn the wheel over a place of the screen by so many 120ths of a notch (up, towards
    /// older messages, if positive), told to LINE's window as a message.
    pub fn wheel(&self, x: f64, y: f64, turn: i32) -> Result<()> {
        let place = LPARAM(((y as isize) << 16) | (x as isize & 0xffff));
        // SAFETY: as in `file_dialog`.
        unsafe {
            PostMessageW(
                Some(self.hwnd),
                WM_MOUSEWHEEL,
                WPARAM(((turn as isize & 0xffff) << 16) as usize),
                place,
            )?;
        }
        Ok(())
    }

    /// Click at a place of the screen, told to LINE's window as messages.
    pub fn click_at(&self, x: f64, y: f64) -> Result<()> {
        let mut at = POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        // SAFETY: as in `click`.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut at);
            let place = LPARAM(((at.y as isize) << 16) | (at.x as isize & 0xffff));
            PostMessageW(Some(self.hwnd), WM_MOUSEMOVE, WPARAM(0), place)?;
            PostMessageW(Some(self.hwnd), WM_LBUTTONDOWN, WPARAM(1), place)?;
            PostMessageW(Some(self.hwnd), WM_LBUTTONUP, WPARAM(0), place)?;
        }
        Ok(())
    }
}

/// LINE's window as what shows a chat to [`crate::sight::Sight`]: pictures of the window,
/// and the wheel turned over its list. Nothing the window tells of itself is asked for.
pub struct WinGlass {
    line: WinLine,
    /// Where the window was on the screen when its picture was last taken, and where the
    /// chat is in it.
    place: Frame,
    desk: Option<crate::sight::Desk>,
    /// The turn of the wheel, in 120ths of a notch, after which two looks still share rows.
    turn: i32,
    /// The colour a chat is given whose background is not of one colour, if that was asked
    /// for.
    plain: Option<crate::plain::Swatch>,
}

impl WinGlass {
    pub fn new(line: WinLine) -> Self {
        Self {
            line,
            place: Frame::default(),
            desk: None,
            turn: 120,
            plain: None,
        }
    }

    /// Give a chat whose background is not of one colour this one of LINE's colours, through
    /// LINE's own window, before it is read.
    pub fn making_plain(mut self, swatch: Option<crate::plain::Swatch>) -> Self {
        self.plain = swatch;
        self
    }

    /// What each row of the list shows, once the list stands still.
    fn marks(&mut self) -> Result<Vec<u64>> {
        use crate::sight::{Glass, Layout};
        let mut before: Option<Vec<u64>> = None;
        for _ in 0..12 {
            sleep(Duration::from_millis(90));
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

    /// A place of the picture of the chat as a place of the screen.
    fn on_screen(&self, x: f64, y: f64) -> (f64, f64) {
        let left = self.desk.map_or(0, |desk| desk.left) as f64;
        (self.place.x + left + x, self.place.y + y)
    }
}

impl crate::sight::Glass for WinGlass {
    fn begin(&mut self) -> Result<()> {
        Screen::begin(&mut self.line)
    }

    fn end(&mut self) {
        Screen::end(&mut self.line)
    }

    fn today(&self) -> chrono::NaiveDate {
        Screen::today(&self.line)
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        Screen::utc_offset_minutes(&self.line)
    }

    fn picture(&mut self) -> Result<crate::vlm::Picture> {
        let (png, place) = self.line.window_png()?;
        let whole = crate::vlm::Picture::decode(&png)?;
        self.place = place;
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
        crate::sight::Measures::desk(&desk, self.line.scale())
    }

    fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        let (x, y) = self.on_screen(x, y);
        self.line.click_at(x, y)
    }

    /// How far a notch of the wheel moves LINE's list is LINE's matter (rows, not points):
    /// the wheel is turned a little at a time and each turn measured on pictures, so that
    /// the list goes about as far as asked and two looks always share rows.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        // At the left edge of the list, where nothing of a message is drawn: LINE takes
        // the place the wheel is turned over for where the pointer is, and a bubble there
        // shows a button to answer with a sticker where its time stands.
        let (x, y) = self.on_screen(list.x + 3.0, list.y + list.height / 2.0);
        let turn = self.turn;
        let glass = std::cell::RefCell::new(&mut *self);
        let (gone, turn) = crate::sight::turn_wheel(
            distance,
            turn,
            |turn| glass.borrow().line.wheel(x, y, turn),
            || glass.borrow_mut().marks(),
        )?;
        self.turn = turn;
        Ok(gone != 0.0)
    }

    fn make_plain(&mut self, reader: &mut dyn crate::ocr::Recognizer) -> Result<bool> {
        let Some(swatch) = self.plain else {
            return Ok(false);
        };
        let set = self
            .line
            .plain_by_picture(swatch, reader)
            .context("the background of this chat could not be set to one colour")?;
        let [r, g, b] = set.colour;
        eprintln!(
            "the background of this chat was set to colour {} of the eight LINE \
             offers (#{r:02x}{g:02x}{b:02x}): it is kept by LINE for this chat, on this \
             computer",
            set.nth
        );
        Ok(true)
    }

    fn describe(&self) -> String {
        Screen::describe(&self.line)
    }
}
