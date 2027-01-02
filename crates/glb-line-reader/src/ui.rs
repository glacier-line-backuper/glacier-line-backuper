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

/// A picture of a part of the screen.
pub struct Picture {
    /// The picture as a PNG file.
    pub png: Vec<u8>,
    /// Where on the screen its top left corner is, in the units of [`Frame`].
    pub left: f64,
    pub top: f64,
    /// How many points of the picture one unit of [`Frame`] is.
    pub scale: f64,
}

/// What the top of a list tells of older rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Older {
    /// It cannot be told: the whole list has to be read.
    Unknown,
    /// Older rows came in.
    Came,
    /// None came in, and this is where the first row stands.
    None { top: f64 },
}

/// What rows that were kept from the look before tell of the way a list went since.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kept {
    /// This screen keeps none, or they do not agree.
    Untold,
    /// The app knows none of them any more: it laid out its list anew (it put older messages in).
    Gone,
    /// They are so much further down.
    Went(f64),
}

/// What came of opening a photo in the app's own viewer.
pub enum Opened {
    Photo(crate::vlm::Picture),
    /// The photo is so high that buttons of the viewer lie over it.
    Covered,
    /// It is not where it was seen: nothing was touched.
    Moved,
    /// It did not come up.
    NotHad,
}

/// A sticker, a photo or a video as a row of the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct InView {
    /// `sticker`, `image` or `video`.
    pub kind: &'static str,
    pub frame: Frame,
    /// Whether it is one photo, which the app's viewer shows.
    pub opens: bool,
    /// What lies over it.
    pub over: Vec<Frame>,
}

/// A small picture of a photo or a video that the app keeps as a file where files of all apps
/// are shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// The folder of its chat, which is not called as the chat is.
    pub folder: String,
    /// The number the app has for the message.
    pub number: u64,
    pub size: u64,
    /// How large the files of the photo or video itself are, where the app has those too.
    pub whole: Whole,
}

/// The sizes of the files the app has beside a thumbnail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Whole {
    /// As the app shows it: a photo made smaller by LINE, or a video.
    pub shown: Option<u64>,
    /// As it was sent: a photo sent in its original quality, once that was fetched.
    pub sent: Option<u64>,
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

    /// Whether a row of the list of chats is drawn with a mark of unread messages, told from a
    /// picture of it and not from what the app says of its elements: the two check each other.
    /// `Some(false)` only where nothing is drawn in the place of one, `None` where there is no
    /// picture or that cannot be told from it. The handle is as for [`Screen::press`].
    fn draws_unread(&mut self, _row: usize) -> Option<bool> {
        None
    }

    /// Activate an element the way a click would. The handle is of the latest call of
    /// [`Screen::read`] or [`Screen::rows_in_view`], whichever came last.
    fn press(&mut self, handle: usize) -> Result<()>;

    /// Put text into a field, replacing what is there. The handle is as for [`Screen::press`].
    /// A screen that is only looked at has no fields.
    fn set_text(&mut self, _handle: usize, _text: &str) -> Result<()> {
        anyhow::bail!("this way of reading does not write into fields")
    }

    /// Move a list's contents down by so many units of [`Frame`] (negative: up), so that with a
    /// positive number earlier rows come into view. `Ok(false)` if this device cannot do that.
    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool>;

    /// End the app and start it again, so that it holds nothing of what it showed before.
    /// `Ok(false)` where that is not done: a computer's LINE is the user's to end.
    fn start_anew(&mut self) -> Result<bool> {
        Ok(false)
    }

    /// Go to a day of the open chat, by what the app itself offers and without typing: the
    /// list then stands with the divider of that day in view. `Ok(false)` where the app does
    /// not offer that, or the day was not found.
    fn go_to_day(&mut self, _day: chrono::NaiveDate) -> Result<bool> {
        Ok(false)
    }

    /// Whether the app is still where it can be read (in front, on a computer where a
    /// covered window stops filling its lists). Where it is not, it is put back there and the
    /// answer is `false`: what was just seen says nothing about the chat.
    fn in_place(&mut self) -> bool {
        true
    }

    /// Whether the app at times takes no notice of the wheel for a while, so that a list that
    /// stands still is not yet at its end.
    fn may_ignore_the_wheel(&self) -> bool {
        false
    }

    /// Whether the rows of the list stand edge to edge, so that room between two of them is a
    /// row that told nothing.
    fn rows_touch(&self) -> bool {
        false
    }

    /// Whether a row of the messages is told whole, with its real place, also where the edge of
    /// the list cuts it.
    fn whole_rows(&self) -> bool {
        false
    }

    /// How much of the list's height it is moved by at a time at most, on the way through a chat.
    fn step_part(&self) -> f64 {
        0.5
    }

    /// How far the list may stand from where it was though it did not go: one that gives way to
    /// a finger at its end comes to rest a few points beside it.
    fn sways(&self) -> f64 {
        1.0
    }

    /// Whether the screen itself saw that another chat was opened.
    fn elsewhere(&self) -> bool {
        false
    }

    /// Of a list that tells all its rows: whether older ones came in since the last look,
    /// asked of its top only, so that it costs the same however long the chat is. From then
    /// on [`Screen::rows_in_view`] tells what was gathered, until [`Screen::tell_anew`].
    fn older(&mut self, _list: Frame) -> Result<Older> {
        Ok(Older::Unknown)
    }

    /// Move a list that tells all its rows by this far at least, as [`Screen::scroll`] does
    /// about: no row has to come into view on the way.
    fn go(&mut self, list: Frame, distance: f64) -> Result<bool> {
        self.scroll(list, distance)
    }

    /// Of a list that tells all its rows: where the last one ends, asked for alone. `None`
    /// where that cannot be.
    fn end_of_list(&mut self, _list: Frame) -> Option<f64> {
        None
    }

    /// Where the first row of the list stands at this moment, asked for alone. `None` where
    /// that cannot be.
    fn first_row(&mut self, _list: Frame) -> Option<f64> {
        None
    }

    /// Press the button that goes to the newest message at once and wait until the chat went
    /// there, where the app shows one that has no name of its own. Whether it was pressed.
    fn to_newest(&mut self, _window: &Node, _list: Frame) -> bool {
        false
    }

    /// The next look reads every row from the app again. Whether the last ones told only what
    /// was gathered.
    fn tell_anew(&mut self) -> bool {
        false
    }

    /// A picture of a part of the screen as the app draws it right now, for a device that
    /// can take one without anything else in it. `Ok(None)` where it cannot.
    fn picture(&mut self, _part: Frame) -> Result<Option<Picture>> {
        Ok(None)
    }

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

    /// What the app saved beside the photo of the row last asked of [`Screen::photo_of_row`],
    /// where that row stands for several sent at once: the older ones, the newest of them first.
    fn further_of_row(&mut self) -> Vec<PathBuf> {
        Vec::new()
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

    /// What the latest look at the rows of the list showed, for a user who wants the screens
    /// kept: the picture that look was read from where there is one, else one taken now.
    /// Nothing where LINE's own window or screen cannot be had without anything else in it.
    fn shown(&mut self, _list: Frame) -> Result<Option<crate::keep::Shown>> {
        Ok(None)
    }

    /// The stickers, photos and videos in the latest look at the rows, where the app tells which
    /// element of a row is the picture itself.
    fn pictures_in_view(&self) -> Vec<InView> {
        Vec::new()
    }

    /// Whether [`Screen::pictures_in_view`] can tell anything here.
    fn tells_pictures(&self) -> bool {
        false
    }

    /// The photo that is at this place of the list, as large as the app's own viewer shows it:
    /// it is opened there, pictured, and the viewer left again by going back, so that the list
    /// stands where it stood. An error where no further one is to be tried.
    fn photo_opened(&mut self, _place: Frame) -> Result<Opened> {
        Ok(Opened::NotHad)
    }

    /// The thumbnails the app keeps as files, where this program may read them as anybody may.
    fn thumbnails(&mut self) -> Vec<Thumbnail> {
        Vec::new()
    }

    /// The bytes of these, in the same order: none at all where not all of them came.
    fn thumbnail_files(&mut self, _wanted: &[Thumbnail]) -> Vec<Vec<u8>> {
        Vec::new()
    }

    /// The photo or video itself, as the best file the app has beside this thumbnail.
    fn whole_file(&mut self, _of: &Thumbnail) -> Option<Vec<u8>> {
        None
    }

    /// What lay over the list in the latest look at its rows, where the device tells that.
    fn covered(&self) -> &[Frame] {
        &[]
    }

    /// How much of a message of this text the picture of the screen showed (0–100), for a
    /// screen that lays its own pictures against what the app tells.
    fn seen(&self, _text: &str) -> Option<u8> {
        None
    }

    /// How far such a screen's pictures agreed with the app, summed up.
    fn agreement(&self) -> Option<crate::ocr::Agreement> {
        None
    }

    /// How far the rows of the list had moved down the screen, by the last [`Screen::scroll`],
    /// when the screen was last looked at: where the device tells, which is more exact than
    /// what can be worked out from the rows.
    fn scrolled(&self) -> Option<f64> {
        None
    }

    /// How far the list went between the last two looks at its rows, asked of rows of the first
    /// one: that holds also where all rows read the same.
    fn kept(&self) -> Kept {
        Kept::Untold
    }

    /// Where the list stood when the screen was last looked at, if the screen itself can
    /// tell that against earlier looks, to the dot: a number for the stretch of the chat it
    /// is in, and how far its rows had gone down the screen in that stretch in all. Two
    /// looks of one stretch lie apart by the difference, however many looks were between
    /// them and whether those could be followed or not; of two looks in two stretches
    /// nothing is known. A stretch that turns out to be part of another is not told again.
    fn place(&self) -> Option<(u32, f64)> {
        None
    }

    /// Whether the screen, when it was last looked at, showed that newer messages lie
    /// below what is in view (LINE's button that goes to the newest one): then the list
    /// does not stand at its newest end, whatever else says so.
    fn newer_below(&self) -> bool {
        false
    }

    /// Whether the rows are read from pictures of the screen: then a row may be read
    /// differently from one look to the next, and a look that cannot be joined to the one
    /// before may be a misreading rather than a jump of the list.
    fn reads_pictures(&self) -> bool {
        false
    }

    /// Whether the screen showed only the beginning of the message with this text, and said
    /// so. What an app tells of a message is always the whole of it.
    fn cut_short(&self, _text: &str) -> bool {
        false
    }

    /// How many messages such a screen knows it did not see whole in any look, so that they
    /// are written without their words or missing.
    fn lost(&self) -> usize {
        0
    }

    /// Tells such a screen how far the rows had gone down between its last two looks, as
    /// the rows themselves told it (or that they did not): it asks where its pictures did
    /// not tell.
    fn went(&mut self, _moved: Option<f64>) {}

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

    /// How often the list may be moved without waiting, where it only has to get to its end.
    fn turns_at_once(&self) -> usize {
        1
    }

    /// Wait after the list was moved until it has come to rest, `most` at the longest, for a
    /// screen that can tell. `false`, at once, where it cannot: then somebody has to wait.
    fn rests(&mut self, _most: std::time::Duration) -> bool {
        false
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
    /// The window with the albums and the notes of the open chat, where they can be read.
    fn shelf(&mut self) -> Option<&mut dyn crate::line::shelf::Shelf> {
        None
    }
    fn describe(&self) -> String;

    /// Which version of the LINE app is read, where that can be told.
    fn line_version(&self) -> Option<String> {
        None
    }
}
