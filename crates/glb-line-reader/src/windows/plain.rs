//! Giving the open chat a background of one colour, and telling the kinds of chats: the
//! pressing, the clicking and the pictures for what [`crate::plain`] looks for.
//!
//! Two ways lead through LINE's own window. By what the window tells of itself, the buttons
//! are found by their names and asked to act. By pictures alone, they are found by their
//! looks and their words read by the reader of pictures, and clicked with the pointer:
//! LINE's menu takes no click told to its window as a message. Either way only the menu of
//! the chat, the tab with the colours, one colour and the button that closes are touched;
//! where one of them is not surely found, what was opened is closed and nothing is changed.

use super::{WinLine, trace};
use crate::line::Window;
use crate::ocr::Recognizer;
use crate::plain::{self, ChatKind, Colour, Swatch};
use crate::sight::{Desk, Rect};
use crate::ui::{Frame, Node, Screen};
use anyhow::{Context, Result, bail};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEINPUT, SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW, SetCursorPos, WM_CLOSE,
    WindowFromPoint,
};
use windows::core::PCWSTR;

/// What the program calls the menu of a chat and the window of its background.
const MENU: &str = "LcContextMenu";
const SETTINGS: &str = "BgImageChangeWindow";

const NOTHING_CHANGED: &str = "nothing was changed";

/// What became of giving a chat a background of one colour.
#[derive(Debug, Clone, Copy)]
pub struct Plain {
    /// Which of the colours LINE offers, counted from 1.
    pub nth: usize,
    /// The colour as LINE shows it among those it offers.
    pub colour: Colour,
    /// Whether the chat had that colour already, so that nothing was pressed.
    pub had_it: bool,
}

fn class_of(window: HWND) -> String {
    let mut class = [0u16; 96];
    // SAFETY: the name is written into a buffer of ours, as long as told.
    let length = usize::try_from(unsafe { GetClassNameW(window, &mut class) }).unwrap_or(0);
    String::from_utf16_lossy(&class[..length])
}

fn place_of(window: HWND) -> Option<RECT> {
    let mut place = RECT::default();
    // SAFETY: the place is written into a value of ours.
    unsafe { GetWindowRect(window, &mut place).ok()? };
    Some(place)
}

fn open(window: HWND) -> bool {
    // SAFETY: plain questions about a handle Windows gave.
    unsafe { IsWindow(Some(window)).as_bool() && IsWindowVisible(window).as_bool() }
}

/// A part of a picture of a window that an element stands on, by where both are on the
/// screen.
fn part_of(frame: Frame, place: RECT, picture: &crate::vlm::Picture) -> Option<Rect> {
    let (x0, y0) = (
        frame.x - f64::from(place.left),
        frame.y - f64::from(place.top),
    );
    let within = x0 >= 0.0
        && y0 >= 0.0
        && x0 + frame.width <= f64::from(picture.width)
        && y0 + frame.height <= f64::from(picture.height);
    within.then_some(Rect {
        x0: x0 as usize,
        y0: y0 as usize,
        x1: (x0 + frame.width) as usize,
        y1: (y0 + frame.height) as usize,
    })
}

/// What a reader of pictures reads at each of some places of a picture.
fn read_at(
    reader: &mut dyn Recognizer,
    picture: &crate::vlm::Picture,
    places: &[Rect],
) -> Result<Vec<String>> {
    let frames: Vec<Frame> = places
        .iter()
        .map(|place| Frame {
            x: place.x0 as f64,
            y: place.y0 as f64,
            width: place.width() as f64,
            height: place.height() as f64,
        })
        .collect();
    if frames.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(read) = reader.texts_of(picture, &frames, 4)? {
        return Ok(read);
    }
    let png = crate::vlm::encode(&picture.pixels, picture.width, picture.height)?;
    reader
        .texts_at(&png, &frames)?
        .context("this reader of pictures does not read a place it is given")
}

impl WinLine {
    /// The windows LINE shows right now, each on its own on the screen.
    fn own_windows(&self) -> Vec<HWND> {
        let mut found = Vec::new();
        let mut after = None;
        // SAFETY: the handles come from Windows and are only passed back to it.
        unsafe {
            while let Ok(window) = FindWindowExW(None, after, PCWSTR::null(), PCWSTR::null()) {
                if window.is_invalid() {
                    break;
                }
                let mut owner = 0u32;
                GetWindowThreadProcessId(window, Some(&mut owner));
                if owner == self.process && IsWindowVisible(window).as_bool() {
                    found.push(window);
                }
                after = Some(window);
            }
        }
        found
    }

    /// The window LINE opened since `before` was listed: the one the program calls `class`,
    /// or else the largest of the new ones (a window may come with small ones for its
    /// shadow). Waited for a few seconds.
    fn appeared(&self, before: &[HWND], class: &str) -> Option<HWND> {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(4) {
            sleep(Duration::from_millis(120));
            let new: Vec<(HWND, i64)> = self
                .own_windows()
                .into_iter()
                .filter(|window| !before.contains(window))
                .filter_map(|window| {
                    let place = place_of(window)?;
                    let area =
                        i64::from(place.right - place.left) * i64::from(place.bottom - place.top);
                    (area > 40 * 40).then_some((window, area))
                })
                .collect();
            let found = new
                .iter()
                .find(|(window, _)| class_of(*window) == class)
                .or_else(|| new.iter().max_by_key(|(_, area)| *area));
            if let Some((window, _)) = found {
                trace(&format!("a window `{}` opened", class_of(*window)));
                // A moment more, until it is drawn.
                sleep(Duration::from_millis(350));
                return Some(*window);
            }
        }
        None
    }

    /// A picture of one of LINE's windows, and where the window is on the screen: as the
    /// window draws itself, or, where it gives no picture of itself, as the screen shows it.
    fn picture_of(&self, window: HWND) -> Result<(crate::vlm::Picture, RECT)> {
        if let Ok(picture) = crate::winocr::picture_at(window, 1) {
            let dots = picture.dots();
            let all = Rect {
                x0: 0,
                y0: 0,
                x1: dots.width as usize,
                y1: dots.height as usize,
            };
            if plain::commonest(&dots, all).1 < 0.999 {
                return Ok((dots, picture.place));
            }
        }
        let place = place_of(window).context("the window does not tell where it is")?;
        let picture = crate::winocr::screen_at(place)?;
        Ok((picture.dots(), picture.place))
    }

    /// What another of LINE's windows tells of itself. The handles are of that window then.
    fn read_other(&mut self, window: HWND) -> Result<Node> {
        // SAFETY: as in `connect`.
        let element = unsafe { self.automation.ElementFromHandle(window)? };
        self.handles.clear();
        self.told.clear();
        Ok(self.node(element, 0))
    }

    /// Ask a window that is still open to close.
    fn shut(&self, window: HWND) {
        if open(window) {
            trace("a window left open was asked to close");
            // SAFETY: a message to a window of LINE's, by its handle.
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            sleep(Duration::from_millis(300));
        }
    }

    fn gone_within(window: HWND, time: Duration) -> bool {
        let began = Instant::now();
        while began.elapsed() < time {
            if !open(window) {
                return true;
            }
            sleep(Duration::from_millis(100));
        }
        !open(window)
    }

    /// Click at a place of the screen with the pointer itself. Only where one of LINE's
    /// windows is what lies there: nothing else is ever clicked.
    fn click_real(&self, x: i32, y: i32) -> Result<()> {
        let at = POINT { x, y };
        // SAFETY: plain calls with values of ours; the input is two presses of the left
        // button of the mouse and nothing else.
        unsafe {
            let under = GetAncestor(WindowFromPoint(at), GA_ROOT);
            let mut owner = 0u32;
            GetWindowThreadProcessId(under, Some(&mut owner));
            if owner != self.process {
                bail!(
                    "something else lies over LINE's window where a click was to go: bring \
                     LINE's window in front and leave it free"
                );
            }
            SetCursorPos(x, y)?;
            sleep(Duration::from_millis(80));
            let press = |flags: MOUSE_EVENT_FLAGS| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            SendInput(&[press(MOUSEEVENTF_LEFTDOWN)], size_of::<INPUT>() as i32);
            sleep(Duration::from_millis(50));
            SendInput(&[press(MOUSEEVENTF_LEFTUP)], size_of::<INPUT>() as i32);
        }
        sleep(Duration::from_millis(150));
        Ok(())
    }

    /// Work with LINE's own windows: the cover over LINE is down meanwhile, LINE may come in
    /// front, and the pointer is put back where it was.
    fn with_own_windows<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let covered = self.cover.take().is_some();
        if let Some(front) = &self.front {
            front.hold(true);
        }
        let mut pointer = POINT::default();
        // SAFETY: the place is written into a value of ours.
        let had = unsafe { GetCursorPos(&mut pointer).is_ok() };
        let outcome = work(self);
        if had {
            // SAFETY: a place the pointer was at.
            let _ = unsafe { SetCursorPos(pointer.x, pointer.y) };
        }
        if let Some(front) = &self.front {
            front.hold(false);
        }
        if covered && let Some(control) = &self.control {
            self.cover = crate::cover::Cover::over(self.hwnd, std::sync::Arc::clone(control));
        }
        // What was read last may be of a window that is closed now.
        self.handles.clear();
        self.told.clear();
        outcome
    }

    /// Whether LINE is in its dark theme, by a picture of its window.
    fn dark(&mut self) -> Result<(crate::vlm::Picture, Frame, bool)> {
        let (png, place) = self.window_png()?;
        let whole = crate::vlm::Picture::decode(&png)?;
        let dark = plain::dark(&whole);
        Ok((whole, place, dark))
    }

    /// Give the open chat a background of one colour, through what LINE's windows tell of
    /// themselves.
    pub fn plain_by_tree(&mut self, swatch: Swatch) -> Result<Plain> {
        self.with_own_windows(|line| {
            let scale = line.scale();
            let (_, _, dark) = line.dark()?;
            let root = line.read()?;
            let messages = Window::of(&root)
                .message_list
                .map(|list| list.frame)
                .context("LINE's window shows no chat")?;
            let button = plain::menu_button(&root, messages, scale)
                .with_context(|| {
                    format!(
                        "the button that opens the chat's menu was not found at the right \
                         end of its header: {NOTHING_CHANGED}"
                    )
                })?
                .clone();
            trace(&format!("the menu button at {:?}", button.frame));
            let button = button.handle;
            let before = line.own_windows();
            line.invoke(button)?;
            let menu = line
                .appeared(&before, MENU)
                .with_context(|| format!("the chat's menu did not open: {NOTHING_CHANGED}"))?;
            let outcome = line.through_menu_by_tree(menu, swatch, dark);
            line.shut(menu);
            outcome
        })
    }

    /// From the settings of a group or an OpenChat to its background, by what that window
    /// tells of itself. As seen on a real LINE it tells nothing of what is in it: then nothing
    /// is pressed.
    fn through_chat_settings_by_tree(
        &mut self,
        opened: HWND,
        swatch: Swatch,
        dark: bool,
    ) -> Result<Plain> {
        let told = self.read_other(opened)?;
        Self::trace_shape("the chat's settings", &told);
        let item = plain::named(&told, plain::BACKGROUND)
            .with_context(|| {
                format!(
                    "the background of a group or an OpenChat is set from the chat's \
                     settings, and that window tells nothing of what is in it (no `{}`): \
                     it can be gone through by pictures (`--method picture`, with `--ocr`). \
                     {NOTHING_CHANGED}",
                    plain::BACKGROUND[0]
                )
            })?
            .handle;
        let before = self.own_windows();
        self.invoke(item)?;
        let settings = self.appeared(&before, SETTINGS).with_context(|| {
            format!("the window for the chat's background did not open: {NOTHING_CHANGED}")
        })?;
        let outcome = self.colour_by_tree(settings, swatch, dark);
        self.shut(settings);
        outcome
    }

    /// What one of LINE's own small windows (a menu, the settings of a background) tells
    /// of itself: for following a walk. Their words are LINE's, not a chat's.
    fn trace_shape(what: &str, told: &Node) {
        if std::env::var_os("GLB_READER_TRACE").is_none() {
            return;
        }
        for n in told.walk() {
            trace(&format!(
                "{what}: {:?} `{}` `{}`, {}x{} at {},{}",
                n.role, n.native_role, n.label, n.frame.width, n.frame.height, n.frame.x, n.frame.y
            ));
        }
    }

    fn through_menu_by_tree(&mut self, menu: HWND, swatch: Swatch, dark: bool) -> Result<Plain> {
        let told = self.read_other(menu)?;
        Self::trace_shape("the menu", &told);
        let Some(item) = plain::named(&told, plain::BACKGROUND).map(|item| item.handle) else {
            // The menu of a group or an OpenChat has the background under its settings.
            let further = plain::named(&told, plain::CHAT_SETTINGS)
                .with_context(|| {
                    format!(
                        "the chat's menu has no item for its background (`{}`) and none for \
                         its settings (`{}`): {NOTHING_CHANGED}",
                        plain::BACKGROUND[0],
                        plain::CHAT_SETTINGS[0]
                    )
                })?
                .handle;
            let before = self.own_windows();
            self.invoke(further)?;
            let opened = self.appeared(&before, MENU).with_context(|| {
                format!("the settings of the chat did not open: {NOTHING_CHANGED}")
            })?;
            let outcome = self.through_chat_settings_by_tree(opened, swatch, dark);
            self.shut(opened);
            return outcome;
        };
        let before = self.own_windows();
        self.invoke(item)?;
        let settings = self.appeared(&before, SETTINGS).with_context(|| {
            format!("the window for the chat's background did not open: {NOTHING_CHANGED}")
        })?;
        let outcome = self.colour_by_tree(settings, swatch, dark);
        if let Ok(told) = self.read_other(settings)
            && let Some(close) = plain::named(&told, plain::CLOSE)
        {
            let _ = self.invoke(close.handle);
            Self::gone_within(settings, Duration::from_millis(1500));
        }
        self.shut(settings);
        outcome
    }

    fn colour_by_tree(&mut self, settings: HWND, swatch: Swatch, dark: bool) -> Result<Plain> {
        let told = self.read_other(settings)?;
        Self::trace_shape("the settings", &told);
        let tab = plain::named(&told, plain::COLOURS)
            .with_context(|| {
                format!(
                    "the window for the chat's background has no tab for colours (`{}`): \
                     {NOTHING_CHANGED}",
                    plain::COLOURS[0]
                )
            })?
            .handle;
        self.invoke(tab)?;
        sleep(Duration::from_millis(600));
        let told = self.read_other(settings)?;
        let buttons = plain::swatch_buttons(&told).with_context(|| {
            format!("the eight colours were not found in two rows of four: {NOTHING_CHANGED}")
        })?;
        let nth = swatch.at(dark);
        let (handle, frame) = (buttons[nth].handle, buttons[nth].frame);
        // Which colour is chosen is told by nothing but the picture: LINE frames it green.
        let seen = |line: &Self| -> Result<(bool, Colour)> {
            let (picture, place) = line.picture_of(settings)?;
            let at = part_of(frame, place, &picture)
                .context("the colour is not in the picture of its window")?;
            Ok((plain::framed(&picture, at), plain::colour_in(&picture, at)))
        };
        let (had_it, colour) = seen(self)
            .with_context(|| format!("before a colour was pressed: {NOTHING_CHANGED}"))?;
        if !had_it {
            self.invoke(handle)?;
            sleep(Duration::from_millis(800));
            if !seen(self)?.0 {
                bail!(
                    "the colour was pressed, but LINE does not show it as chosen: look at \
                     the chat's background in LINE"
                );
            }
        }
        Ok(Plain {
            nth: nth + 1,
            colour,
            had_it,
        })
    }

    /// Give the open chat a background of one colour, by pictures of LINE's windows alone:
    /// nothing a window tells of itself is asked for.
    pub fn plain_by_picture(
        &mut self,
        swatch: Swatch,
        reader: &mut dyn Recognizer,
    ) -> Result<Plain> {
        self.with_own_windows(|line| {
            let scale = line.scale();
            let (whole, place, dark) = line.dark()?;
            let desk = Desk::of(&whole).context("LINE's window shows no chat")?;
            let (x, y) = plain::menu_spot(&whole, &desk, scale).with_context(|| {
                format!(
                    "what opens the chat's menu was not found at the right end of its \
                     header: {NOTHING_CHANGED}"
                )
            })?;
            let before = line.own_windows();
            line.click_real(place.x as i32 + x as i32, place.y as i32 + y as i32)
                .with_context(|| NOTHING_CHANGED.to_string())?;
            let menu = line
                .appeared(&before, MENU)
                .with_context(|| format!("the chat's menu did not open: {NOTHING_CHANGED}"))?;
            let outcome = line.through_menu_by_picture(menu, swatch, dark, scale, reader);
            line.shut(menu);
            outcome
        })
    }

    fn through_menu_by_picture(
        &mut self,
        menu: HWND,
        swatch: Swatch,
        dark: bool,
        scale: f64,
        reader: &mut dyn Recognizer,
    ) -> Result<Plain> {
        let mut before = self.own_windows();
        let mut chat_settings = None;
        match self.item_by_picture(menu, plain::BACKGROUND, reader)? {
            Some((x, y)) => self
                .click_real(x, y)
                .with_context(|| NOTHING_CHANGED.to_string())?,
            None => {
                // The menu of a group or an OpenChat has the background under its settings.
                let (x, y) = self
                    .item_by_picture(menu, plain::CHAT_SETTINGS, reader)?
                    .with_context(|| {
                        format!(
                            "no item for the chat's background (`{}`) and none for its \
                             settings (`{}`) was read in its menu: {NOTHING_CHANGED}",
                            plain::BACKGROUND[0],
                            plain::CHAT_SETTINGS[0]
                        )
                    })?;
                self.click_real(x, y)
                    .with_context(|| NOTHING_CHANGED.to_string())?;
                let opened = self.appeared(&before, MENU).with_context(|| {
                    format!("the settings of the chat did not open: {NOTHING_CHANGED}")
                })?;
                chat_settings = Some(opened);
                // What opens from here on is new against the settings as well.
                before = self.own_windows();
                let found = self.item_by_picture(opened, plain::BACKGROUND, reader);
                let place = match found {
                    Ok(Some(place)) => place,
                    other => {
                        self.shut(opened);
                        other?;
                        bail!(
                            "no row for the chat's background (`{}`) was read in the \
                             chat's settings: {NOTHING_CHANGED}",
                            plain::BACKGROUND[0]
                        );
                    }
                };
                if let Err(error) = self.click_real(place.0, place.1) {
                    self.shut(opened);
                    return Err(error.context(NOTHING_CHANGED));
                }
            }
        }
        let settings = self.appeared(&before, SETTINGS);
        let Some(settings) = settings else {
            if let Some(opened) = chat_settings {
                self.shut(opened);
            }
            bail!("the window for the chat's background did not open: {NOTHING_CHANGED}");
        };
        let outcome = self.colour_by_picture(settings, swatch, dark, reader);
        // Closed by what is drawn in its top right corner.
        if let Ok((picture, place)) = self.picture_of(settings)
            && let Some((x, y)) = plain::cross(&picture, scale)
            && self
                .click_real(place.left + x as i32, place.top + y as i32)
                .is_ok()
        {
            Self::gone_within(settings, Duration::from_millis(1500));
        }
        self.shut(settings);
        if let Some(opened) = chat_settings {
            self.shut(opened);
        }
        outcome
    }

    /// Where on the screen the one row of a window stands that reads as one of these names,
    /// by a picture of the window. `None` where no row reads so; two that do are an error.
    fn item_by_picture(
        &mut self,
        window: HWND,
        names: &[&str],
        reader: &mut dyn Recognizer,
    ) -> Result<Option<(i32, i32)>> {
        let (picture, place) = self.picture_of(window)?;
        // A menu of LINE's is drawn with a shadow around it inside its own window: the
        // writing is looked for inside that edge.
        let edge = (12.0 * self.scale()) as usize;
        let inside = Rect {
            x0: edge,
            y0: edge,
            x1: (picture.width as usize).saturating_sub(edge),
            y1: (picture.height as usize).saturating_sub(edge),
        };
        let rows = plain::written(&picture, inside);
        let read = read_at(reader, &picture, &rows)?;
        trace(&format!(
            "{} rows of writing in a window of LINE's ({}x{}), looked through for `{}`: {:?}",
            rows.len(),
            picture.width,
            picture.height,
            names[0],
            rows.iter()
                .zip(&read)
                .map(|(row, words)| (
                    row.x0,
                    row.y0,
                    row.x1 - row.x0,
                    row.y1 - row.y0,
                    words.chars().count()
                ))
                .collect::<Vec<_>>()
        ));
        // The settings are the item of exactly that name: longer names end in it.
        let exact = names == plain::CHAT_SETTINGS;
        let bare =
            |text: &str| -> String { text.chars().filter(|c| c.is_alphanumeric()).collect() };
        let mut items = rows.iter().zip(&read).filter(|(_, words)| {
            plain::reads_as(words, names)
                && (!exact
                    || names
                        .iter()
                        .any(|name| bare(words).eq_ignore_ascii_case(name)))
        });
        let Some((row, _)) = items.next() else {
            return Ok(None);
        };
        if items.next().is_some() {
            bail!(
                "two rows of a window of LINE's read as `{}`: {NOTHING_CHANGED}",
                names[0]
            );
        }
        Ok(Some((
            place.left + ((row.x0 + row.x1) / 2) as i32,
            place.top + ((row.y0 + row.y1) / 2) as i32,
        )))
    }

    fn colour_by_picture(
        &mut self,
        settings: HWND,
        swatch: Swatch,
        dark: bool,
        reader: &mut dyn Recognizer,
    ) -> Result<Plain> {
        let (picture, place) = self.picture_of(settings)?;
        // The words of the tabs stand in the upper third of the window.
        let upper = Rect {
            x0: 0,
            y0: 0,
            x1: picture.width as usize,
            y1: picture.height as usize / 3,
        };
        let words = plain::written(&picture, upper);
        let read = read_at(reader, &picture, &words)?;
        let mut tabs = words
            .iter()
            .zip(&read)
            .filter(|(_, words)| plain::reads_as(words, plain::COLOURS));
        let (tab, _) = tabs.next().with_context(|| {
            format!(
                "no tab for colours (`{}`) was read in the window for the chat's \
                 background: {NOTHING_CHANGED}",
                plain::COLOURS[0]
            )
        })?;
        if tabs.next().is_some() {
            bail!("two tabs read alike: {NOTHING_CHANGED}");
        }
        self.click_real(
            place.left + ((tab.x0 + tab.x1) / 2) as i32,
            place.top + ((tab.y0 + tab.y1) / 2) as i32,
        )
        .with_context(|| NOTHING_CHANGED.to_string())?;
        sleep(Duration::from_millis(600));
        let nth = swatch.at(dark);
        let seen = |line: &Self| -> Result<(RECT, Rect, bool, Colour)> {
            let (picture, place) = line.picture_of(settings)?;
            let grid = plain::swatches_in(&picture)
                .context("the eight colours were not found in two rows of four")?;
            Ok((
                place,
                grid[nth],
                plain::framed(&picture, grid[nth]),
                plain::colour_in(&picture, grid[nth]),
            ))
        };
        let (place, at, had_it, colour) =
            seen(self).with_context(|| NOTHING_CHANGED.to_string())?;
        if !had_it {
            self.click_real(
                place.left + ((at.x0 + at.x1) / 2) as i32,
                place.top + ((at.y0 + at.y1) / 2) as i32,
            )
            .with_context(|| NOTHING_CHANGED.to_string())?;
            sleep(Duration::from_millis(800));
            if !seen(self)?.2 {
                bail!(
                    "the colour was clicked, but LINE does not show it as chosen: look at \
                     the chat's background in LINE"
                );
            }
        }
        Ok(Plain {
            nth: nth + 1,
            colour,
            had_it,
        })
    }

    /// The colour most of the open chat's list is drawn in, and how much of the list is of
    /// it: what a chat shows after its background was set.
    pub fn ground_of_chat(&mut self) -> Result<(Colour, f64)> {
        let scale = self.scale();
        let (whole, _, _) = self.dark()?;
        let desk = Desk::of(&whole).context("LINE's window shows no chat")?;
        Ok(plain::ground_of_chat(&desk.cut(&whole), scale))
    }

    /// Choose a tab over the chat list: a click told to LINE's window at the tab. Asked to
    /// act through UI Automation, LINE only says the tab is chosen and shows the same chats;
    /// and a tab is in no list, so nothing is turned to bring it into view.
    fn choose_tab(&mut self, tab: usize) -> Result<()> {
        trace("a tab is chosen by a click told to the window");
        self.click(tab)
    }

    /// The rows of the chat list under each of the tabs that sort the chats by kind, as
    /// each row tells itself. The tab that shows every chat is chosen again afterwards.
    pub fn kinds(&mut self) -> Result<Vec<(ChatKind, Vec<String>)>> {
        let root = self.read()?;
        let tabs = plain::tabs(&root);
        if Window::of(&root).chat_list.is_none()
            || !tabs.iter().any(|(kind, _)| kind.is_none())
            || !tabs.iter().any(|(kind, _)| kind.is_some())
        {
            bail!(
                "LINE's window shows no chat list with the tabs that sort the chats by kind: \
                 is LINE signed in, and its main window open?"
            );
        }
        let mut found = Vec::new();
        let mut walk = || -> Result<()> {
            for (kind, _) in plain::TABS {
                let root = self.read()?;
                let Some((_, tab)) = plain::tabs(&root)
                    .into_iter()
                    .find(|(of, _)| *of == Some(kind))
                else {
                    continue;
                };
                self.choose_tab(tab)?;
                sleep(Duration::from_millis(900));
                let root = self.read()?;
                let list = Window::of(&root)
                    .chat_list
                    .map(|list| list.frame)
                    .context("LINE shows no chat list")?;
                let rows = self.rows_in_view(list)?;
                found.push((
                    kind,
                    rows.iter().map(|row| row.text().to_string()).collect(),
                ));
            }
            Ok(())
        };
        let outcome = walk();
        // Back to every chat, whatever happened.
        let back = self.read().and_then(|root| {
            match plain::tabs(&root).into_iter().find(|(of, _)| of.is_none()) {
                Some((_, tab)) => self.choose_tab(tab),
                None => Ok(()),
            }
        });
        sleep(Duration::from_millis(600));
        outcome?;
        back.context("the tab that shows every chat could not be chosen again")?;
        if found.is_empty() {
            bail!("none of the tabs that sort the chats by kind could be looked into");
        }
        Ok(found)
    }

    /// What kind the open chat is: the one kind whose tab lists a chat of its title. `None`
    /// where no tab or more than one does.
    pub fn kind_of_open_chat(&mut self) -> Result<Option<ChatKind>> {
        let root = self.read()?;
        let title = Window::of(&root)
            .title
            .context("LINE's window shows no chat")?;
        let kinds: Vec<ChatKind> = self
            .kinds()?
            .into_iter()
            .filter(|(_, rows)| rows.iter().any(|row| plain::is_row_of(row, &title)))
            .map(|(kind, _)| kind)
            .collect();
        Ok(match kinds.as_slice() {
            [one] => Some(*one),
            _ => None,
        })
    }
}
