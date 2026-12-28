//! What a LINE app shows, as a tree of elements, whichever system it runs on.
//!
//! Every system has its own way to read the screen of another program (the accessibility
//! interface on macOS and Windows, the layout dump on Android). The readers under this module
//! turn each into the same [`Node`] tree, so that everything that understands LINE's screens is
//! written once.

use anyhow::Result;
use std::path::{Path, PathBuf};

/// The few kinds of element LINE's screens are told apart by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Window,
    List,
    Row,
    Text,
    Button,
    /// A field text is typed into.
    Edit,
    Other,
}

/// Where an element is on the screen, in the system's own units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }
}

/// One element of the screen.
#[derive(Debug, Clone)]
pub struct Node {
    pub role: Role,
    /// The role as the system names it, for diagnosis.
    pub native_role: String,
    /// What the element is called: a button's label, a row's description.
    pub label: String,
    /// What the element holds: the text of a message, of a field.
    pub value: String,
    pub frame: Frame,
    /// Names this element in [`Screen::press`] and the like, until the next [`Screen::read`].
    pub handle: usize,
    pub children: Vec<Node>,
}

impl Node {
    /// The name the app itself gives the element, where the platform tells it.
    pub fn id(&self) -> &str {
        self.native_role.split_once('#').map_or("", |(_, id)| id)
    }

    /// The label, or the value where there is no label.
    pub fn text(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }

    /// This element and everything below it, parents before children.
    pub fn walk(&self) -> Vec<&Node> {
        let mut found = Vec::new();
        let mut open = vec![self];
        while let Some(node) = open.pop() {
            found.push(node);
            open.extend(node.children.iter().rev());
        }
        found
    }
}

/// The LINE app on one device.
pub trait Screen {
    /// Make LINE readable for a while: on a computer this brings its window to the front.
    fn begin(&mut self) -> Result<()> {
        Ok(())
    }

    /// Put back what [`Screen::begin`] changed.
    fn end(&mut self) {}

    /// Take what lets the user pause the run, on a device where the reader shows that itself
    /// (a cover over LINE's window). Called before [`Screen::begin`].
    fn attach(&mut self, _control: std::sync::Arc<crate::control::Control>) {}

    /// Whether [`Screen::rows_in_view`] hands out every row of a list, not only those in view.
    fn tells_all_rows(&self) -> bool {
        false
    }

    /// Told before a chat is read, with its title: for a screen that keeps something by chat.
    fn reading_chat(&mut self, _title: &str) {}

    /// Read LINE's main window: what its parts are and where. The rows of its lists are not
    /// to be taken from here but from [`Screen::rows_in_view`].
    fn read(&mut self) -> Result<Node>;

    /// The rows of a list that are in view right now, from the top down. Each is read with what
    /// is inside it.
    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>>;

    /// Activate an element the way a click would. The handle is of the latest call of
    /// [`Screen::read`] or [`Screen::rows_in_view`], whichever came last.
    fn press(&mut self, handle: usize) -> Result<()>;

    /// Put text into a field, replacing what is there. The handle is as for [`Screen::press`].
    fn set_text(&mut self, handle: usize, text: &str) -> Result<()>;

    /// Move a list's contents down by so many units of [`Frame`] (negative: up), so that with a
    /// positive number earlier rows come into view. `Ok(false)` if this device cannot do that.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool>;

    /// Have LINE itself save the chat on screen as a text file `name`.txt in `folder`, where the
    /// app can do that: it is all of the chat, in LINE's own words. `Ok(None)` where it cannot.
    fn save_chat(&mut self, _folder: &Path, _name: &str) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    /// The photo a row of the chat on screen stands for, written as `name` with its ending
    /// into `folder`. The app is asked to show the photo; where it can also be asked to save
    /// it, the file is the photo itself ([`Screen::keeps_photos_whole`]), else its window is
    /// pictured, so it is as large as it is shown, not the photo itself. `own` says whether
    /// the row is a message of the signed-in user, which the app shows on the other side.
    /// `Ok(None)` where this device cannot do that or the photo did not come up.
    fn photo_of_row(
        &mut self,
        _handle: usize,
        _own: bool,
        _folder: &Path,
        _name: &str,
    ) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    /// Whether the row last asked of [`Screen::photo_of_row`] or [`Screen::file_of_row`] gave
    /// nothing because the app has saved its file before and does not save it a second time:
    /// a run before this one has it, so it is no sign that the app keeps the file no longer.
    fn saved_before(&self) -> bool {
        false
    }

    /// A picture of how the app shows the photo of a row, where the app would not save the
    /// row last asked of [`Screen::photo_of_row`] because it offers no saving there. As large
    /// as it is shown, not the photo itself. `Ok(None)` where this device cannot do that.
    fn photo_pictured_of_row(
        &mut self,
        _handle: usize,
        _own: bool,
        _folder: &Path,
        _name: &str,
    ) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    /// Have the app save the file the row `handle` of the open chat stands for, into `folder`
    /// under `name` with the ending the app gives it. `sent_as` is the name the file was sent
    /// under and `not_before` the day it was sent, by which a file the app has fetched
    /// already is found where the app puts such files. `Ok(None)` where this device cannot
    /// do that or the file is not to be had.
    fn file_of_row(
        &mut self,
        _handle: usize,
        _own: bool,
        _folder: &Path,
        _name: &str,
        _sent_as: &str,
        _not_before: chrono::NaiveDate,
    ) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    /// How far the rows of the list had moved down the screen, by the last [`Screen::scroll`],
    /// when the screen was last looked at: where the device tells, which is more exact than
    /// what can be worked out from the rows.
    fn scrolled(&self) -> Option<f64> {
        None
    }

    /// Whether a look at the screen waits by itself until nothing on it moves any more, so
    /// that nobody has to wait before looking.
    fn waits_for_rest(&self) -> bool {
        false
    }

    /// Whether [`Screen::photo_of_row`] can do anything here.
    fn shows_photos(&self) -> bool {
        false
    }

    /// Whether what [`Screen::photo_of_row`] writes is the photo as it was sent, not a
    /// picture of how the app shows it.
    fn keeps_photos_whole(&self) -> bool {
        false
    }

    /// Leave the chat on screen for the chat list, on a device that shows one of them at a
    /// time. `Ok(false)` where both are on screen.
    fn back(&mut self) -> Result<bool> {
        Ok(false)
    }

    /// How many minutes the clock of the device is ahead of world time, where the app runs on
    /// another device than this program: the times it shows and writes are that device's.
    fn utc_offset_minutes(&self) -> Option<i32> {
        None
    }

    /// A short name of the device and reader, for messages.
    /// The day it is where the app runs.
    fn today(&self) -> chrono::NaiveDate {
        chrono::Local::now().date_naive()
    }
    fn describe(&self) -> String;
}
