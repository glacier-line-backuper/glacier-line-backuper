//! LINE for Android, read over the Android Debug Bridge.
//!
//! The device is a phone or tablet with LINE signed in (as an additional device or as the main
//! one), connected by USB or over the network with "USB debugging" allowed. What is on its screen
//! is asked of Android's own layout dump; taps and swipes go through `adb shell input`. Nothing
//! is installed on the device.

use crate::ui::{Frame, InView, Node, Opened, Role, Screen, Thumbnail, Whole};
use crate::vlm::Picture;
use anyhow::{Context, Result, bail};
use regex::Regex;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, LazyLock};

/// The helper, as the device runs it: see `android-helper/`.
const HELPER: &[u8] = include_bytes!("../android-helper/helper.dex");
const HELPER_PATH: &str = "/data/local/tmp/glb-helper.dex";

/// The helper while it runs on the device. It describes the screen in a fraction of the two
/// seconds Android's own `uiautomator dump` takes, which is started anew for every look and
/// then waits a full second for the screen to stand still.
struct Helper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    answers: std::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
}

impl Helper {
    fn start(adb: &str, serial: Option<&str>) -> Result<Self> {
        use std::io::{BufRead, Read, Write};
        let command = || {
            let mut command = Command::new(adb);
            if let Some(serial) = serial {
                command.args(["-s", serial]);
            }
            command
        };
        // The helper goes to where the shell user may write and Android may run from.
        let mut put = command()
            .args(["shell", &format!("cat > {HELPER_PATH}")])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        put.stdin
            .take()
            .context("no way to the device")?
            .write_all(HELPER)?;
        if !put.wait()?.success() {
            bail!("the helper could not be put on the device");
        }
        let mut child = command()
            .args([
                "shell",
                &format!("CLASSPATH={HELPER_PATH} exec app_process / glb.Helper"),
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().context("no way to the helper")?;
        let out = child.stdout.take().context("no way back from the helper")?;
        // Answers are waited for with a limit, so that a helper that hangs does not hold up
        // the run: they are read on a thread of their own.
        let (send, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = std::io::BufReader::new(out);
            loop {
                let mut head = String::new();
                let answer = match out.read_line(&mut head) {
                    Ok(0) | Err(_) => Err("the helper on the device ended".to_string()),
                    Ok(_) => match head.trim().strip_prefix("OK ") {
                        Some(length) => {
                            let mut bytes = vec![0; length.trim().parse().unwrap_or(0)];
                            out.read_exact(&mut bytes)
                                .map(|()| bytes)
                                .map_err(|error| error.to_string())
                        }
                        None => Err(head.trim().trim_start_matches("ERR ").to_string()),
                    },
                };
                let ended = answer.as_ref().is_err_and(|why| why.contains("ended"));
                if send.send(answer).is_err() || ended {
                    break;
                }
            }
        });
        let mut helper = Self {
            child,
            stdin,
            answers,
        };
        helper.answer(std::time::Duration::from_secs(10))?;
        Ok(helper)
    }

    fn answer(&mut self, limit: std::time::Duration) -> Result<Vec<u8>> {
        match self.answers.recv_timeout(limit) {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(why)) => bail!("{why}"),
            Err(_) => bail!("the helper on the device did not answer"),
        }
    }

    fn ask(&mut self, line: &str, limit: std::time::Duration) -> Result<Vec<u8>> {
        use std::io::Write;
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()?;
        self.answer(limit)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        use std::io::Write;
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// LINE on one Android device.
pub struct AndroidLine {
    adb: String,
    serial: Option<String>,
    /// Where the elements of the latest reading are, by handle.
    frames: Vec<Frame>,
    /// The latest reading, as long as nothing was done to the screen since. Asking Android
    /// takes two seconds, so a second look right after the first uses the same answer.
    latest: Option<(std::time::Instant, String)>,
    /// The helper on the device, once it was started; `Err` once it would not start or
    /// stopped answering, after which Android's own slower means are used.
    helper: std::cell::RefCell<Option<Result<Helper, ()>>>,
    /// How far the device said the rows had moved when the screen was last described.
    scrolled: std::cell::Cell<Option<f64>>,
    /// Whether the last move of the list was one the device can tell the length of.
    dragged: std::cell::Cell<bool>,
    /// What lay over the list whose rows were last handed out.
    covers: Vec<Frame>,
    /// The stickers, photos and videos among those rows.
    in_view: Vec<InView>,
    /// The picture of the screen, as long as nothing was done to it and it was not looked at
    /// again since.
    pictured: Option<Picture>,
    /// How many times as high as wide a photo may be at most so that none of the viewer's buttons
    /// lies over it, once that was seen.
    viewer: Option<f64>,
    /// When LINE last came back from its viewer.
    returned: Option<std::time::Instant>,
    /// The covers already named in the trace.
    named: std::collections::HashSet<String>,
    /// Whether the picture of the screen comes sooner as its bare dots than as a PNG, once
    /// both were tried on this device.
    bare: std::cell::Cell<Option<bool>>,
    /// How much memory Android lets LINE use, in KB, once it was asked for.
    heap_limit: Option<u64>,
    /// LINE is read on a screen of its own that nobody sees, and the phone's screen stays its
    /// user's: the number of that screen, 0 until it is open.
    second: Option<Arc<AtomicI32>>,
}

impl AndroidLine {
    /// Read LINE on a second screen that nobody sees. The number of that screen is written to
    /// `number` when the reading begins, for whoever else looks after the same device.
    pub fn on_second_screen(mut self, number: Arc<AtomicI32>) -> Self {
        self.second = Some(number);
        self
    }

    /// The number of the second screen, once it is open.
    fn second_screen(&self) -> Option<i32> {
        self.second
            .as_ref()
            .map(|number| number.load(Ordering::SeqCst))
            .filter(|number| *number != 0)
    }

    /// Open the second screen and move LINE there, with the chat that is open in it.
    fn open_second_screen(&mut self, number: &AtomicI32) -> Result<()> {
        let version = self.shell("getprop ro.build.version.sdk")?;
        if version.trim().parse::<u32>().unwrap_or(0) < 30 {
            bail!("--in-background needs Android 11 or later");
        }
        let (width, height) = last_size(&self.shell("wm size")?)
            .context("the device did not tell the size of its screen")?;
        let density = self
            .density()
            .context("the device did not tell the density of its screen")?;
        let opened = self
            .helped(&format!(
                "second {width} {height} {density:.0} {LINE_PACKAGE}"
            ))
            .and_then(|told| String::from_utf8_lossy(&told).trim().parse::<i32>().ok())
            .filter(|number| *number > 0)
            .context(
                "This phone did not open a second screen for LINE. Try again without \
                 --in-background",
            )?;
        number.store(opened, Ordering::SeqCst);
        match task_of_line(&self.shell("am stack list")?) {
            Some(task) => self.shell(&format!("am display move-stack {task} {opened}"))?,
            None => self.shell(&format!(
                "am start --display {opened} -n \
                 $(cmd package resolve-activity --brief -a android.intent.action.MAIN \
                 -c android.intent.category.LAUNCHER {LINE_PACKAGE} | tail -n 1)"
            ))?,
        };
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if self.shows_line_in_front() {
                // It draws itself anew for the other screen.
                std::thread::sleep(std::time::Duration::from_millis(1000));
                self.latest = None;
                self.pictured = None;
                return Ok(());
            }
        }
        bail!("LINE did not move to the second screen. Try again without --in-background")
    }

    /// What Android says of the screen in front on the screen that is read.
    fn front(&self) -> Result<String> {
        // A screen LINE has left goes on naming it, so where LINE is comes first.
        if let Some(number) = self.second_screen()
            && display_of_line(&self.shell("am stack list")?) != Some(number)
        {
            return Ok(String::new());
        }
        self.shell(&match self.second_screen() {
            Some(number) => format!(
                "dumpsys activity activities | sed -n '/^Display #{number} /,/^Display #/p' \
                 | grep -m1 ResumedActivity"
            ),
            None => "dumpsys activity activities | grep -m1 ResumedActivity".to_string(),
        })
    }

    /// `input`, for the screen that is read.
    fn input(&self) -> String {
        self.second_screen()
            .map_or_else(|| "input".to_string(), |n| format!("input -d {n}"))
    }

    /// What lay over the list whose rows [`Screen::rows_in_view`] last handed out.
    pub fn covers(&self) -> &[Frame] {
        &self.covers
    }

    /// Find the device. `serial` is needed when more than one is connected.
    pub fn connect(serial: Option<String>) -> Result<Self> {
        let adb = std::env::var("GLB_ADB").unwrap_or_else(|_| find_adb());
        let line = Self {
            adb,
            serial,
            frames: Vec::new(),
            latest: None,
            covers: Vec::new(),
            in_view: Vec::new(),
            pictured: None,
            viewer: None,
            returned: None,
            named: std::collections::HashSet::new(),
            bare: std::cell::Cell::new(None),
            heap_limit: None,
            second: None,
            helper: std::cell::RefCell::new(None),
            scrolled: std::cell::Cell::new(None),
            dragged: std::cell::Cell::new(false),
        };
        let state = line
            .adb(&["get-state"])
            .context("No Android device answers. Connect it and allow USB debugging on it")?;
        if state.trim() != "device" {
            bail!("The Android device is not ready ({})", state.trim());
        }
        Ok(line)
    }

    fn adb(&self, arguments: &[&str]) -> Result<String> {
        let mut command = Command::new(&self.adb);
        if let Some(serial) = &self.serial {
            command.args(["-s", serial]);
        }
        let out = command.args(arguments).output().with_context(|| {
            format!(
                "could not run {}, which comes with Android's platform-tools. Put this program in \
                     the platform-tools folder",
                self.adb
            )
        })?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    fn shell(&self, command: &str) -> Result<String> {
        self.adb(&["shell", command])
    }

    /// Run a command on the device and take what it writes as it is, byte for byte.
    fn bytes(&self, command: &str) -> Result<Vec<u8>> {
        let mut adb = Command::new(&self.adb);
        if let Some(serial) = &self.serial {
            adb.args(["-s", serial]);
        }
        let out = adb
            .args(["exec-out", command])
            .output()
            .with_context(|| format!("could not run {}", self.adb))?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(out.stdout)
    }

    /// The picture of the screen, as a PNG.
    pub fn screenshot(&self) -> Result<Vec<u8>> {
        if self.second_screen().is_some() {
            let picture = self.picture()?;
            return crate::vlm::encode(&picture.pixels, picture.width, picture.height);
        }
        self.bytes("screencap -p")
    }

    /// The picture of the screen. It can be had as its bare dots (the device has no PNG to
    /// pack and this program none to unpack, but far more goes over the wire) or as a PNG:
    /// which is sooner depends on the device and the wire, so the first picture is taken
    /// both ways and the sooner way is kept. Where the bare dots come in a way that is not
    /// understood, the PNG is taken.
    pub fn picture(&self) -> Result<crate::vlm::Picture> {
        // Android's own pictures are of the phone's screen.
        if self.second_screen().is_some() {
            return self
                .helped("picture")
                .and_then(|raw| bare_picture(&raw))
                .context("there is no picture of the second screen");
        }
        let bare = || {
            self.bytes("screencap")
                .ok()
                .and_then(|raw| bare_picture(&raw))
        };
        let packed = || crate::vlm::Picture::decode(&self.screenshot()?);
        match self.bare.get() {
            Some(true) => bare().map_or_else(packed, Ok),
            Some(false) => packed(),
            None => {
                let began = std::time::Instant::now();
                let dots = bare();
                let for_dots = began.elapsed();
                let began = std::time::Instant::now();
                let picture = packed()?;
                let sooner = dots.is_some() && for_dots < began.elapsed();
                self.bare.set(Some(sooner));
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!(
                        "android: a picture as bare dots took {} ms, as a PNG {} ms",
                        for_dots.as_millis(),
                        began.elapsed().as_millis()
                    );
                }
                Ok(picture)
            }
        }
    }

    /// How many dots the screen has to the inch, as it is set now.
    pub fn density(&self) -> Option<f64> {
        let told = self.shell("wm density").ok()?;
        // `Physical density: 420`, and `Override density: 480` under it where one is set.
        told.lines()
            .filter_map(|line| line.rsplit(':').next()?.trim().parse::<f64>().ok())
            .next_back()
    }

    /// How large letters are set to be on the device: 1.0 is what it comes with.
    pub fn font_scale(&self) -> Option<f64> {
        let told = self.shell("settings get system font_scale").ok()?;
        told.trim().parse().ok()
    }

    /// How high the bar at the top of the screen is, in pixels.
    pub fn status_bar(&self) -> Option<usize> {
        let told = self
            .shell("dumpsys window displays | grep -m1 statusBars")
            .ok()?;
        RE_STATUS_BAR.captures(&told)?[1].parse().ok()
    }

    /// Whether the screen in front is a chat of LINE, by the name Android knows it under.
    pub fn shows_chat(&self) -> bool {
        self.front().is_ok_and(|front| {
            // The menu of a chat has "chathistory" in its name too, and is no chat.
            front.contains(LINE_PACKAGE) && front.to_lowercase().contains("chathistoryactivity")
        })
    }

    /// Whether the screen in front is one of LINE's.
    pub fn shows_line_in_front(&self) -> bool {
        self.front().is_ok_and(|front| front.contains(LINE_PACKAGE))
    }

    /// Light the screen, whatever it shows.
    pub fn wake(&self) -> Result<()> {
        self.shell("input keyevent KEYCODE_WAKEUP").map(drop)
    }

    /// The key that goes back.
    pub fn press_back(&mut self) -> Result<()> {
        self.latest = None;
        self.pictured = None;
        self.shell(&format!("{} keyevent KEYCODE_BACK", self.input()))
            .map(drop)
    }

    /// Touch the screen at one place.
    pub fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        self.latest = None;
        self.pictured = None;
        self.shell(&format!("{} tap {x:.0} {y:.0}", self.input()))
            .map(drop)
    }

    /// Touch the screen at one place, at once: the helper on the device does it sooner than a
    /// command that has to be started.
    fn touch(&mut self, x: f64, y: f64) -> Result<()> {
        self.latest = None;
        self.pictured = None;
        match self.helped(&format!("drag {x:.0} {y:.0} {x:.0} {y:.0} 24 0")) {
            Some(_) => Ok(()),
            None => self.tap(x, y),
        }
    }

    /// The photo LINE's viewer shows after one was touched in the chat, `high` times as high as
    /// wide there. Nothing where the viewer did not come, or something lies over the photo.
    fn photo_in_viewer(&mut self, high: f64) -> Result<Opened> {
        const MOMENT: std::time::Duration = std::time::Duration::from_millis(150);
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let began = std::time::Instant::now();
        while !self.front()?.contains(VIEWER) {
            if began.elapsed() > std::time::Duration::from_secs(3) {
                if trace {
                    eprintln!("android: no viewer came up for the photo");
                }
                return Ok(Opened::NotHad);
            }
            std::thread::sleep(MOMENT);
        }
        // Until the photo is there and stands still.
        let mut before: Option<Picture> = None;
        while began.elapsed() < std::time::Duration::from_secs(12) {
            std::thread::sleep(MOMENT);
            let root = self.read()?;
            let Some(room) = room_in_viewer(&root) else {
                continue;
            };
            if high > room.high {
                self.viewer = Some(room.high);
                if trace {
                    eprintln!("android: the viewer's buttons lie over a photo of this height");
                }
                return Ok(Opened::Covered);
            }
            let waits = root
                .walk()
                .iter()
                .any(|n| n.native_role.contains("ProgressBar"));
            let screen = AndroidLine::picture(self)?;
            let dot = |length: f64| length.max(0.0) as u32;
            let room = room.frame;
            let part = (dot(room.x), dot(room.y), dot(room.width), dot(room.height));
            let (pixels, width, height) = screen.cut(part);
            let now = Picture {
                width,
                height,
                pixels,
            };
            if !waits && before.as_ref().is_some_and(|b| b.pixels == now.pixels) {
                let photo = on_black(&now);
                if trace {
                    let size = photo.as_ref().map(|p| (p.width, p.height));
                    eprintln!(
                        "android: a photo in the viewer, {size:?}, {} ms",
                        began.elapsed().as_millis()
                    );
                }
                return Ok(match photo {
                    // One that fills the room goes on under the buttons.
                    Some(photo) if photo.height >= now.height => Opened::Covered,
                    Some(photo) => Opened::Photo(photo),
                    None => Opened::NotHad,
                });
            }
            before = Some(now);
        }
        if trace {
            eprintln!("android: a photo in the viewer did not come to rest");
        }
        Ok(Opened::NotHad)
    }

    /// Back to the chat, by the key that goes back alone, and only as long as it is not there.
    fn leave_viewer(&mut self) -> Result<()> {
        let mut pressed = false;
        for _ in 0..4 {
            // It takes a moment to go: pressed twice, the key would leave the chat as well.
            let began = std::time::Instant::now();
            while began.elapsed() < std::time::Duration::from_secs(2) {
                if self.shows_chat() && part(&self.read()?, MESSAGES).is_some() {
                    return Ok(());
                }
                if self.front()?.contains(VIEWER) && !pressed {
                    pressed = true;
                    self.press_back()?;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            pressed = true;
            self.press_back()?;
        }
        bail!("LINE did not come back to the chat from a photo")
    }

    /// How a command is to be worded so that it may read an app's private folder, if the
    /// device allows that at all: an emulator, a container running Android, a rooted phone.
    fn as_owner(&self) -> Option<&'static str> {
        const WAYS: [&str; 3] = ["{}", "su 0 sh -c '{}'", "su -c '{}'"];
        let allowed = |way: &str| {
            self.shell(&way.replace("{}", "id -u"))
                .is_ok_and(|out| out.trim() == "0")
        };
        if let Some(way) = WAYS.into_iter().find(|way| allowed(way)) {
            return Some(way);
        }
        // A development build lets the debug bridge itself run as the owner.
        let _ = self.adb(&["root"]);
        std::thread::sleep(std::time::Duration::from_secs(2));
        if let Some(serial) = self.serial.as_deref().filter(|s| s.contains(':')) {
            let _ = Command::new(&self.adb).args(["connect", serial]).output();
        }
        let _ = self.adb(&["wait-for-device"]);
        WAYS.into_iter().find(|way| allowed(way))
    }

    /// Copy LINE's databases of chats into `folder`. Fails with an explanation on a device
    /// that does not let its owner read an app's private folder.
    pub fn copy_files(&self, folder: &std::path::Path) -> Result<()> {
        let way = self.as_owner().context(
            "This device does not let LINE's own files be read (that takes an emulator, a \
             container running Android, or a rooted phone). Read the screen instead",
        )?;
        for name in crate::files::DATABASES {
            // With the journals, so that what LINE has not folded into the file yet comes along.
            for suffix in ["", "-wal", "-shm"] {
                let path = format!("{}/{name}{suffix}", crate::files::FOLDER);
                let command = way.replace("{}", &format!("cat {path} 2>/dev/null"));
                let bytes = self.bytes(&command).unwrap_or_default();
                if !bytes.is_empty() {
                    std::fs::write(folder.join(format!("{name}{suffix}")), bytes)?;
                }
            }
        }
        Ok(())
    }

    /// The files LINE holds for the messages of its chats, as `chat/name` with their sizes.
    /// Empty where the device does not let them be listed.
    pub fn media_files(&self) -> std::collections::HashMap<String, u64> {
        let Some(way) = self.as_owner() else {
            return std::collections::HashMap::new();
        };
        let root = crate::files::MEDIA_FOLDER;
        // One line per file: its size and its path below the folder.
        let list = format!(
            "cd {root} 2>/dev/null && find . -path \"./*/messages/*\" -type f -exec stat -c \"%s %n\" {{}} +"
        );
        let out = self.shell(&way.replace("{}", &list)).unwrap_or_default();
        out.lines()
            .filter_map(|line| {
                let (size, path) = line.trim().split_once(' ')?;
                let mut parts = path.strip_prefix("./")?.split('/');
                let (chat, _, name) = (parts.next()?, parts.next()?, parts.next()?);
                Some((format!("{chat}/{name}"), size.parse().ok()?))
            })
            .collect()
    }

    /// One of those files, byte for byte. The names come from LINE's own database; anything
    /// but letters, digits and a dot is not taken, so that nothing else can be asked for.
    pub fn media_file(&self, chat: &str, name: &str) -> Result<Vec<u8>> {
        let plain = |text: &str| {
            !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        };
        if !plain(chat) || !plain(name) || name.contains("..") {
            bail!("not the name of a file of LINE's");
        }
        let way = self
            .as_owner()
            .context("this device does not let LINE's files be read")?;
        let path = format!("{}/{chat}/messages/{name}", crate::files::MEDIA_FOLDER);
        self.bytes(&way.replace("{}", &format!("cat {path}")))
    }

    /// Press a day in the calendar of the search in the open chat. `false` where one of the
    /// steps to it is not there.
    fn day_in_calendar(&mut self, day: chrono::NaiveDate) -> Result<bool> {
        use chrono::Datelike as _;
        let trace = std::env::var_os("GLB_READER_TRACE").is_some();
        let missing = |what: &str| {
            if trace {
                eprintln!("android: going to a day: {what} is not there");
            }
            Ok(false)
        };
        let today = self.today();
        let month = |day: chrono::NaiveDate| day.year() * 12 + day.month0() as i32;
        let mut root = self.read()?;
        if part(&root, "chat_ui_searchinchat_show_calendar_button").is_none() {
            let search = root.walk().into_iter().find(|node| {
                node.id() == "left_header_button"
                    && node
                        .walk()
                        .iter()
                        .any(|inner| SEARCH_LABELS.iter().any(|word| inner.label.contains(word)))
            });
            let Some(search) = search.map(|node| node.handle) else {
                return missing("the search");
            };
            self.press(search)?;
            std::thread::sleep(CALENDAR_RESTS);
            root = self.read()?;
        }
        let Some(calendar) = part(&root, "chat_ui_searchinchat_show_calendar_button") else {
            return missing("the calendar");
        };
        let calendar = calendar.handle;
        self.press(calendar)?;
        std::thread::sleep(CALENDAR_RESTS);
        // Ten years back at most.
        for _ in 0..120 {
            let root = self.read()?;
            let Some(week) = part(&root, "searchinchat_calendar_header").map(|node| node.frame)
            else {
                return missing("the month");
            };
            let days = calendar_days(&root, today);
            // Days of the months around it may be shown as well: the middle one is of the month.
            let Some(shown) = days.get(days.len() / 2).map(|(day, _)| month(*day)) else {
                return missing("a day in the calendar");
            };
            if shown == month(day) {
                let Some((_, handle)) = days.iter().find(|(there, _)| *there == day) else {
                    return missing("the day");
                };
                self.press(*handle)?;
                // Loading what is around the day takes LINE longer than drawing it.
                std::thread::sleep(3 * CALENDAR_RESTS);
                return Ok(true);
            }
            let (near, far) = (week.x + week.width * 0.25, week.x + week.width * 0.83);
            let (from, to) = if shown > month(day) {
                (near, far)
            } else {
                (far, near)
            };
            let y = week.bottom() + week.height * 2.0;
            self.latest = None;
            self.pictured = None;
            self.shell(&format!("input swipe {from:.0} {y:.0} {to:.0} {y:.0} 200"))?;
            std::thread::sleep(CALENDAR_RESTS);
        }
        missing("the month")
    }

    /// Press the Back key.
    pub fn back(&self) -> Result<()> {
        self.shell("input keyevent 4").map(drop)
    }

    /// Ask the helper on the device, starting it at the first question. `None`: there is no
    /// helper (any more), and Android's own means have to do.
    fn helped(&self, line: &str) -> Option<Vec<u8>> {
        let mut helper = self.helper.borrow_mut();
        if helper.is_none() {
            let started = if std::env::var_os("GLB_READER_NO_HELPER").is_some() {
                Err(anyhow::anyhow!("switched off"))
            } else {
                Helper::start(&self.adb, self.serial.as_deref())
            };
            if let Err(error) = &started
                && std::env::var_os("GLB_READER_TRACE").is_some()
            {
                eprintln!("android: no helper on the device: {error:#}");
            }
            *helper = Some(started.map_err(drop));
        }
        let Some(Ok(running)) = helper.as_mut() else {
            return None;
        };
        let answer = running.ask(line, std::time::Duration::from_secs(15));
        match answer {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                if std::env::var_os("GLB_READER_TRACE").is_some() {
                    eprintln!("android: the helper gave up ({error:#}); going on without it");
                }
                *helper = Some(Err(()));
                None
            }
        }
    }

    /// The layout of the screen as Android describes it.
    pub fn dump(&self) -> Result<String> {
        // Once nothing has moved for a moment, or after a second and a half at most.
        if let Some(xml) = self.helped("dump 60 1500") {
            let xml = String::from_utf8_lossy(&xml).to_string();
            // Android counts a list as scrolled further the further down it shows: the rows
            // then moved up the screen.
            let told = RE_SCROLLED
                .captures(&xml)
                .and_then(|found| found[1].parse::<f64>().ok())
                .map(|down| -down);
            self.scrolled
                .set(self.dragged.get().then_some(told).flatten());
            return Ok(xml);
        }
        self.scrolled.set(None);
        if self.second.is_some() {
            // It went with the helper, and what is on the phone's own screen is not ours.
            bail!("the second screen was closed");
        }
        // The dump fails while something on screen keeps moving; a second try usually works.
        let mut last = String::new();
        for _ in 0..4 {
            last = self.adb(&["exec-out", "uiautomator", "dump", "/dev/tty"])?;
            if last.contains("<hierarchy") {
                return Ok(last);
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        bail!("Android did not describe the screen: {}", last.trim())
    }
}

static RE_SCROLLED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<hierarchy[^>]*\bscrolled="(-?\d+)""#).unwrap());
static RE_STATUS_BAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"frame=\[\d+,\d+\]\[\d+,(\d+)\]").unwrap());
static RE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(/?)node\b([^>]*?)(/?)>").unwrap());
static RE_ATTRIBUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([\w:-]+)="([^"]*)""#).unwrap());
static RE_BOUNDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]").unwrap());

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#10;", "\n")
        .replace("&#13;", "")
        .replace("&amp;", "&")
}

fn role_of(class: &str) -> Role {
    let name = class.rsplit('.').next().unwrap_or(class);
    if name.contains("RecyclerView") || name.contains("ListView") {
        Role::List
    } else if name.contains("EditText") {
        Role::Edit
    } else if name.contains("Button") {
        Role::Button
    } else if name.contains("TextView") {
        Role::Text
    } else {
        Role::Other
    }
}

/// What lies over a list: in LINE an advertisement at the top of a community's chat, the bar
/// of a new message at the bottom. Android still tells of the rows under them, where the
/// picture of the screen shows the cover. These are the elements the app gave a name that
/// come after the list in the tree (so are drawn later), overlap it and are not as large as
/// it: what is as large as the list is a layer that holds such things, not one of them.
pub fn covers_of(root: &Node, list: &Node) -> Vec<Frame> {
    let all = root.walk();
    let Some(at) = all.iter().position(|n| n.handle == list.handle) else {
        return Vec::new();
    };
    let within = list.walk().len();
    let l = list.frame;
    all[at + within..]
        .iter()
        .filter(|n| !n.id().is_empty() && n.frame != l)
        .map(|n| n.frame)
        .filter(|f| f.width > 0.0 && f.height > 0.0 && overlap(f, &l))
        .collect()
}

/// What is drawn over the list and lies over `place`, which is in the list. What
/// holds other elements shows nothing itself: LINE keeps a space over the list for what floats
/// there, most of it empty.
fn lies_over(root: &Node, list: &Node, place: Frame) -> Vec<Frame> {
    let all = root.walk();
    let Some(at) = all.iter().position(|n| n.handle == list.handle) else {
        return Vec::new();
    };
    all[at + list.walk().len()..]
        .iter()
        .filter(|n| n.children.is_empty() && n.frame != list.frame)
        .filter(|n| overlap(&n.frame, &place))
        .map(|n| n.frame)
        .collect()
}

/// Where a finger is put down and where it is lifted to move a list by this far. LINE lays an
/// announcement, and in some chats an advertisement, over the top of the list: a finger put
/// down on those moves nothing, so it is put down under them.
fn finger(list: Frame, covers: &[Frame], distance: f64) -> (f64, f64) {
    let room = list.height * 0.8;
    let distance = distance.clamp(-room, room);
    let from = list.y + list.height / 2.0 - distance / 2.0;
    let middle = list.x + list.width / 2.0;
    let highest = covers
        .iter()
        .filter(|c| c.x <= middle && middle <= c.x + c.width)
        .map(|c| c.bottom() + list.height * 0.01)
        // (What reaches further down than this is no banner.)
        .filter(|bottom| *bottom < list.y + list.height * 0.45)
        .fold(list.y + list.height * 0.27, f64::max);
    if distance > 0.0 && from < highest {
        (
            highest,
            (highest + distance).min(list.y + list.height * 0.97),
        )
    } else {
        (from, from + distance)
    }
}

/// Whether two places share any of the screen.
pub fn overlap(a: &Frame, b: &Frame) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.bottom() && b.y < a.bottom()
}

/// Turn Android's layout dump into the tree every reader shares.
pub fn parse_dump(xml: &str, frames: &mut Vec<Frame>) -> Node {
    let mut stack: Vec<Node> = vec![Node {
        role: Role::Window,
        native_role: "hierarchy".to_string(),
        label: String::new(),
        value: String::new(),
        frame: Frame::default(),
        handle: frames.len(),
        children: Vec::new(),
    }];
    frames.push(Frame::default());
    let close = |stack: &mut Vec<Node>| {
        if stack.len() > 1 {
            let node = stack.pop().expect("more than the root");
            stack.last_mut().expect("the root").children.push(node);
        }
    };
    for tag in RE_TAG.captures_iter(xml) {
        if &tag[1] == "/" {
            close(&mut stack);
            continue;
        }
        let mut class = String::new();
        let mut text = String::new();
        let mut description = String::new();
        let mut id = String::new();
        let mut frame = Frame::default();
        for attribute in RE_ATTRIBUTE.captures_iter(&tag[2]) {
            let value = &attribute[2];
            match &attribute[1] {
                "class" => class = value.to_string(),
                "text" => text = unescape(value),
                "content-desc" => description = unescape(value),
                "resource-id" => id = value.rsplit('/').next().unwrap_or(value).to_string(),
                "bounds" => {
                    if let Some(b) = RE_BOUNDS.captures(value) {
                        let n = |i: usize| b[i].parse::<f64>().unwrap_or(0.0);
                        frame = Frame {
                            x: n(1),
                            y: n(2),
                            width: n(3) - n(1),
                            height: n(4) - n(2),
                        };
                    }
                }
                _ => {}
            }
        }
        let short = class.rsplit('.').next().unwrap_or(&class);
        let node = Node {
            role: role_of(&class),
            // The name the app gives the element tells more than its kind.
            native_role: if id.is_empty() {
                short.to_string()
            } else {
                format!("{short}#{id}")
            },
            label: description,
            value: text,
            frame,
            handle: frames.len(),
            children: Vec::new(),
        };
        frames.push(frame);
        stack.push(node);
        if &tag[3] == "/" {
            close(&mut stack);
        }
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    let mut root = stack.pop().expect("the root");
    // The screen is as large as what is on it.
    if let Some(first) = root.children.first() {
        root.frame = first.frame;
    }
    crate::line::phone::name_new_chat_list(&mut root);
    root
}

/// The element the app calls `id`, where it is on the screen.
fn part<'a>(root: &'a Node, id: &str) -> Option<&'a Node> {
    root.walk()
        .into_iter()
        .find(|node| node.id() == id && node.frame.height > 0.0)
}

/// How long LINE takes to draw the next month, or to close the search.
const CALENDAR_RESTS: std::time::Duration = std::time::Duration::from_millis(1200);

/// The days the calendar of the search shows, each with what to press for it.
fn calendar_days(root: &Node, today: chrono::NaiveDate) -> Vec<(chrono::NaiveDate, usize)> {
    root.walk()
        .into_iter()
        .filter(|node| !node.label.is_empty())
        .filter_map(
            |node| match crate::line::parse::parse_day(&node.label, today) {
                Some(crate::line::parse::Item::Date(day)) => Some((day, node.handle)),
                _ => None,
            },
        )
        .collect()
}

/// "Search" in a chat, in the languages of LINE's interface. The button beside it may be the
/// one for calls: only what is called this is pressed.
const SEARCH_LABELS: [&str; 6] = ["搜尋", "搜索", "Search", "検索", "ค้นหา", "검색"];
/// Where `adb` is. A window opened from the Finder or the Explorer does not know the folders a
/// terminal does, so it is looked for beside this program first, then where it is usually put.
fn find_adb() -> String {
    let name = format!("adb{}", std::env::consts::EXE_SUFFIX);
    let mut folders = Vec::new();
    if let Ok(program) = std::env::current_exe() {
        // Beside the program, and beside the app it is part of (`….app/Contents/MacOS`).
        for folder in [program.ancestors().nth(1), program.ancestors().nth(4)] {
            folders.extend(folder.map(std::path::Path::to_path_buf));
        }
    }
    for folder in folders.clone() {
        folders.push(folder.join("platform-tools"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&path));
    }
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(std::path::Path::new(&home).join("Library/Android/sdk/platform-tools"));
    }
    if let Some(data) = std::env::var_os("LOCALAPPDATA") {
        folders.push(std::path::Path::new(&data).join("Android/Sdk/platform-tools"));
    }
    folders.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    folders
        .into_iter()
        .map(|folder| folder.join(&name))
        .find(|adb| adb.is_file())
        .map_or(name, |adb| adb.to_string_lossy().into_owned())
}

/// The size of the screen as `wm size` tells it: `Physical size: 1008x2244`, and under it an
/// `Override size` where one is set.
fn last_size(told: &str) -> Option<(u32, u32)> {
    let (width, height) = told
        .lines()
        .filter_map(|line| line.rsplit(':').next()?.trim().split_once('x'))
        .next_back()?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The task LINE runs in, by what `am stack list` tells.
fn task_of_line(told: &str) -> Option<u32> {
    told.lines()
        .filter_map(|line| line.trim().strip_prefix("taskId="))
        .filter_map(|line| line.split_once(": "))
        .find(|(_, what)| what.starts_with(LINE_PACKAGE))
        .and_then(|(number, _)| number.parse().ok())
}

/// The screen LINE's task is on, by what `am stack list` tells.
fn display_of_line(told: &str) -> Option<i32> {
    let mut display = None;
    for line in told.lines() {
        if line.starts_with("RootTask ") || line.starts_with("Stack ") {
            display = line
                .split_whitespace()
                .find_map(|word| word.strip_prefix("displayId="))
                .and_then(|number| number.parse().ok());
        } else if task_of_line(line).is_some() {
            return display;
        }
    }
    None
}

/// A photo in the list of messages, and that list.
pub(crate) const PHOTO: &str = "chat_ui_row_image";
const MESSAGES: &str = "chathistory_message_list";

/// How long LINE is left alone after its viewer before the list is moved.
const AFTER_VIEWER: std::time::Duration = std::time::Duration::from_millis(2200);

/// LINE's viewer of photos, as Android names it.
const VIEWER: &str = "ChatVisualEndPageActivity";

/// The room LINE's viewer shows a photo in that none of its own parts lies over.
struct Room {
    frame: Frame,
    /// How many times as high as wide a photo in its middle may be.
    high: f64,
}

/// That room: the buttons stand in rows over and under the middle. Nothing where no photo is
/// shown.
fn room_in_viewer(root: &Node) -> Option<Room> {
    let all = root.walk();
    let at = all
        .iter()
        .position(|node| node.id() == "zoom_image_view" && node.frame.height > 0.0)?;
    let photo = all[at].frame;
    let middle = photo.y + photo.height / 2.0;
    let (mut top, mut bottom) = (photo.y, photo.bottom());
    for node in &all[at + 1..] {
        let over = node.frame;
        // (The shade under the lower buttons lets the photo through.)
        if node.id().contains("dim_background") || !overlap(&over, &photo) {
            continue;
        }
        if over.y > middle {
            bottom = bottom.min(over.y);
        } else if over.bottom() < middle {
            top = top.max(over.bottom());
        } else if node.children.is_empty() {
            return None;
        }
    }
    Some(Room {
        frame: Frame {
            y: top,
            height: bottom - top,
            ..photo
        },
        high: 2.0 * (middle - top).min(bottom - middle) / photo.width,
    })
}

/// The photo on a picture of the viewer: all of it but the black around.
fn on_black(shown: &Picture) -> Option<Picture> {
    let wide = shown.width as usize;
    let dots = shown.pixels.as_chunks::<3>().0;
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for (at, dot) in dots.iter().enumerate() {
        if dot.iter().any(|colour| *colour > 6) {
            let (x, y) = (at % wide, at / wide);
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
        }
    }
    if right <= left {
        return None;
    }
    let part = (left, top, right - left, bottom - top);
    let part = (part.0 as u32, part.1 as u32, part.2 as u32, part.3 as u32);
    let (pixels, width, height) = shown.cut(part);
    Some(Picture {
        width,
        height,
        pixels,
    })
}

const LINE_PACKAGE: &str = "jp.naver.line.android";

/// Where LINE writes the text file of a chat before it offers to share it.
const EXPORTS: &str = "/data/data/jp.naver.line.android/cache/external_share/chat_export";

/// "Settings" in the menu of a chat, in the languages of LINE's interface.
const SETTINGS_LABELS: [&str; 6] = ["Settings", "其他設定", "設定", "其他设置", "ตั้งค่า", "설정"];

/// "Export chat history" in the settings of a chat.
const EXPORT_LABELS: [&str; 7] = [
    "Export chat history",
    "匯出聊天記錄",
    "傳送聊天記錄",
    "トーク履歴を送信",
    "导出聊天记录",
    "ส่งออกประวัติแชท",
    "대화 내보내기",
];

/// No larger file is taken: it is held in memory as a whole.
const LARGEST_FILE: u64 = 1 << 30;

/// The thumbnails of a list of the files of LINE's chats, each with what lies beside it:
/// `15023 ./<chat>/messages/1234.thumb`, and `1234` or `1234.original` in the same folder. Of a
/// folder only a name of letters and figures is taken, as it goes into a command.
fn thumbnails_in(list: &str) -> Vec<Thumbnail> {
    let mut small: Vec<Thumbnail> = Vec::new();
    let mut whole: std::collections::HashMap<(&str, u64), Whole> = Default::default();
    for line in list.lines() {
        let Some((size, path)) = line.trim().split_once(' ') else {
            continue;
        };
        let Some((folder, file)) =
            (path.strip_prefix("./")).and_then(|p| p.split_once("/messages/"))
        else {
            continue;
        };
        let plain = !folder.is_empty() && folder.chars().all(|c| c.is_ascii_alphanumeric());
        let (number, ending) = file.split_once('.').unwrap_or((file, ""));
        let (true, Ok(number), Ok(size)) = (plain, number.parse(), size.parse()) else {
            continue;
        };
        match ending {
            "thumb" => small.push(Thumbnail {
                folder: folder.to_string(),
                number,
                size,
                whole: Whole::default(),
            }),
            "original" => whole.entry((folder, number)).or_default().sent = Some(size),
            "" => whole.entry((folder, number)).or_default().shown = Some(size),
            _ => {}
        }
    }
    for one in &mut small {
        if let Some(whole) = whole.get(&(one.folder.as_str(), one.number)) {
            one.whole = *whole;
        }
    }
    small
}

/// Whether there is a coloured mark at the right end of a row of the list of chats, below the
/// time: the number of unread messages stands in one. Whatever else LINE draws there is grey.
fn draws_unread(picture: &crate::vlm::Picture, row: Frame) -> bool {
    const COLOURED: u8 = 60;
    const DOTS: usize = 150;
    let (wide, high) = (picture.width as usize, picture.height as usize);
    let within = |at: f64, most: usize| (at.max(0.0) as usize).min(most);
    let across = within(row.x + row.width * 0.84, wide)..within(row.x + row.width, wide);
    let down = within(row.y + row.height * 0.45, high)..within(row.bottom(), high);
    let coloured = down
        .flat_map(|y| across.clone().map(move |x| (y * wide + x) * 3))
        .filter_map(|at| picture.pixels.get(at..at + 3))
        .filter(|dot| {
            let (least, most) = (dot.iter().min(), dot.iter().max());
            least.zip(most).is_some_and(|(l, m)| m - l > COLOURED)
        })
        .count();
    coloured > DOTS
}

/// What `screencap` writes without `-p`: width, height and the kind of dot as numbers of four
/// bytes (newer Androids add a fourth, the colours meant), then four bytes a dot, row by row.
fn bare_picture(raw: &[u8]) -> Option<crate::vlm::Picture> {
    let number = |at: usize| {
        raw.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let (width, height, kind) = (number(0)?, number(4)?, number(8)?);
    let dots = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    let head = raw.len().checked_sub(dots)?;
    // Red, green, blue and how solid, a byte each.
    if width == 0 || height == 0 || kind != 1 || !(head == 12 || head == 16) {
        return None;
    }
    let mut pixels = Vec::with_capacity(dots / 4 * 3);
    for dot in raw[head..].as_chunks::<4>().0 {
        pixels.extend_from_slice(&dot[..3]);
    }
    Some(crate::vlm::Picture {
        width,
        height,
        pixels,
    })
}

/// How much LINE holds in the memory Android limits, in KB, from `dumpsys meminfo`: of the
/// processes it names, the one that holds the most. The last three columns of the line are the
/// size of that heap, what is in it, and what is free.
fn heap_in_use(told: &str) -> Option<u64> {
    told.lines()
        .filter_map(|line| line.trim().strip_prefix("Dalvik Heap"))
        .filter_map(|line| line.split_whitespace().rev().nth(1)?.parse().ok())
        .max()
}

/// `512m`, as Android writes it, in KB.
fn kilobytes(told: &str) -> Option<u64> {
    let told = told.trim().to_ascii_lowercase();
    let (number, unit) = told.split_at(told.len().checked_sub(1)?);
    let number: u64 = number.parse().ok()?;
    match unit {
        "g" => Some(number * 1024 * 1024),
        "m" => Some(number * 1024),
        "k" => Some(number),
        _ => None,
    }
}

impl crate::line::Beside for AndroidLine {
    fn memory(&mut self) -> Option<crate::line::Memory> {
        if self.heap_limit.is_none() {
            // To try on a short chat what is done with a long one.
            self.heap_limit = std::env::var("GLB_READER_HEAP_LIMIT_MB")
                .ok()
                .and_then(|limit| Some(limit.parse::<u64>().ok()? * 1024));
        }
        if self.heap_limit.is_none() {
            // An app that asked for a large heap may use all of `heapsize`, others less.
            let large = self
                .shell(&format!(
                    "dumpsys package {LINE_PACKAGE} | grep -m1 LARGE_HEAP"
                ))
                .is_ok_and(|told| told.contains("LARGE_HEAP"));
            let name = if large { "heapsize" } else { "heapgrowthlimit" };
            self.heap_limit = kilobytes(&self.shell(&format!("getprop dalvik.vm.{name}")).ok()?);
        }
        Some(crate::line::Memory {
            used: heap_in_use(
                &self
                    .shell(&format!("dumpsys meminfo {LINE_PACKAGE}"))
                    .ok()?,
            )?,
            limit: self.heap_limit?,
        })
    }

    fn chat_in_front(&mut self) -> Option<bool> {
        self.shell("true").ok()?;
        Some(self.shows_chat())
    }
}

impl Screen for AndroidLine {
    /// Wake the device and bring LINE to the front, as tapping its icon would.
    fn begin(&mut self) -> Result<()> {
        if let Some(number) = self.second.clone() {
            return self.open_second_screen(&number);
        }
        self.wake()?;
        let front = self
            .shell("dumpsys activity activities | grep -m1 ResumedActivity")
            .unwrap_or_default();
        if !front.contains(LINE_PACKAGE) {
            let started = self.shell(&format!(
                "monkey -p {LINE_PACKAGE} -c android.intent.category.LAUNCHER 1"
            ))?;
            if started.contains("No activities found") {
                bail!("LINE is not installed on the Android device");
            }
            std::thread::sleep(std::time::Duration::from_secs(4));
        }
        // A run that was cut short may have left a chat open: back to the chat list.
        for _ in 0..3 {
            let front = self
                .shell("dumpsys activity activities | grep -m1 ResumedActivity")
                .unwrap_or_default();
            if !front.contains("ChatHistoryActivity") {
                break;
            }
            self.back()?;
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        Ok(())
    }

    /// The second screen goes with the helper, and Android moves LINE back by itself.
    fn end(&mut self) {
        if self.second.is_some() {
            self.helper.replace(Some(Err(())));
        }
    }

    fn utc_offset_minutes(&self) -> Option<i32> {
        // `+0800`, `-0330`.
        let told = self.shell("date +%z").ok()?;
        let told = told.trim();
        let (sign, digits) = match told.split_at_checked(1)? {
            ("+", digits) => (1, digits),
            ("-", digits) => (-1, digits),
            _ => return None,
        };
        if digits.len() != 4 {
            return None;
        }
        let hours: i32 = digits[..2].parse().ok()?;
        let minutes: i32 = digits[2..].parse().ok()?;
        Some(sign * (hours * 60 + minutes))
    }

    fn today(&self) -> chrono::NaiveDate {
        self.shell("date +%Y-%m-%d")
            .ok()
            .and_then(|out| out.trim().parse().ok())
            .unwrap_or_else(|| chrono::Local::now().date_naive())
    }

    fn read(&mut self) -> Result<Node> {
        let xml = self.dump()?;
        self.frames.clear();
        let root = parse_dump(&xml, &mut self.frames);
        self.latest = Some((std::time::Instant::now(), xml));
        Ok(root)
    }

    fn scrolled(&self) -> Option<f64> {
        self.scrolled.get()
    }

    fn step_part(&self) -> f64 {
        // As the app on the device does. Without the helper nothing tells how far the list went,
        // and more rows in common are needed.
        if matches!(*self.helper.borrow(), Some(Ok(_))) {
            0.65
        } else {
            0.5
        }
    }

    fn shown(&mut self, list: Frame) -> Result<Option<crate::keep::Shown>> {
        if self.pictured.is_none() {
            // (As bare dots or packed, whichever this device is quicker with.)
            let picture = AndroidLine::picture(self)?;
            // Something else may have come in front since the rows were read.
            if !self.shows_chat() {
                return Ok(None);
            }
            self.pictured = Some(picture);
        }
        let dots = self.pictured.clone().map(crate::keep::Dots::Plain);
        Ok(dots.map(|dots| crate::keep::Shown::of(dots, list, 0.0, 0.0, 1.0)))
    }

    fn pictures_in_view(&self) -> Vec<InView> {
        self.in_view.clone()
    }

    fn tells_pictures(&self) -> bool {
        true
    }

    fn thumbnails(&mut self) -> Vec<Thumbnail> {
        let root = crate::files::MEDIA_FOLDER;
        // As the plain shell user: where Android does not let it in, there are none.
        let list = format!(
            "cd {root} 2>/dev/null && find . -path './*/messages/*' -type f \
             -exec stat -c '%s %n' {{}} +"
        );
        let told = self.shell(&list).unwrap_or_default();
        thumbnails_in(&told)
    }

    fn whole_file(&mut self, of: &Thumbnail) -> Option<Vec<u8>> {
        let root = crate::files::MEDIA_FOLDER;
        let (folder, number) = (&of.folder, of.number);
        // What was sent before what LINE made of it.
        let files = [(".original", of.whole.sent), ("", of.whole.shown)];
        files.into_iter().find_map(|(ending, size)| {
            let size = size.filter(|size| (1..=LARGEST_FILE).contains(size))?;
            let file = format!("{root}/{folder}/messages/{number}{ending}");
            // One that is still being fetched is not whole.
            let bytes = self.bytes(&format!("cat {file}")).ok()?;
            (bytes.len() as u64 == size && crate::files::ending_of(&bytes).is_some())
                .then_some(bytes)
        })
    }

    fn thumbnail_files(&mut self, wanted: &[Thumbnail]) -> Vec<Vec<u8>> {
        let mut files = Vec::new();
        // (A command has only so much room.)
        for some in wanted.chunks(60) {
            let names: Vec<String> = some
                .iter()
                .map(|one| format!("{}/messages/{}.thumb", one.folder, one.number))
                .collect();
            let root = crate::files::MEDIA_FOLDER;
            let all = self
                .bytes(&format!("cd {root} && cat {}", names.join(" ")))
                .unwrap_or_default();
            // One that changed meanwhile would put the others out of their places.
            if all.len() as u64 != some.iter().map(|one| one.size).sum::<u64>() {
                return Vec::new();
            }
            let mut rest = &all[..];
            for one in some {
                let (file, after) = rest.split_at(one.size as usize);
                files.push(file.to_vec());
                rest = after;
            }
        }
        files
    }

    fn photo_opened(&mut self, place: Frame) -> Result<Opened> {
        let high = place.height / place.width;
        if self.viewer.is_some_and(|room| high > room) {
            return Ok(Opened::Covered);
        }
        // The list may have moved since it was looked at: what is touched has to be the photo.
        let root = self.read()?;
        let there = root
            .walk()
            .iter()
            .any(|node| node.id() == PHOTO && node.frame == place);
        if !there || !self.shows_chat() {
            return Ok(Opened::Moved);
        }
        self.touch(place.x + place.width / 2.0, place.y + place.height / 2.0)?;
        let photo = self.photo_in_viewer(high);
        self.leave_viewer()?;
        self.returned = Some(std::time::Instant::now());
        photo
    }

    fn covered(&self) -> &[Frame] {
        &self.covers
    }

    fn waits_for_rest(&self) -> bool {
        // The helper on the device does; Android's own means do, too, for a full second.
        true
    }

    fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
        let root = match self.latest.take() {
            Some((at, xml)) if at.elapsed() < std::time::Duration::from_millis(300) => {
                self.frames.clear();
                parse_dump(&xml, &mut self.frames)
            }
            _ => self.read()?,
        };
        // Whoever looks next wants to see what the screen has become.
        self.latest = None;
        self.pictured = None;
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        let found = root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            // Of lists in the same place the innermost holds the rows.
            .rev()
            .min_by(|a, b| near(&a.frame).total_cmp(&near(&b.frame)));
        self.covers = found.map(|list| covers_of(&root, list)).unwrap_or_default();
        self.in_view = (found.iter())
            .flat_map(|list| &list.children)
            .flat_map(crate::line::phone::pictures)
            .collect();
        if let Some(list) = found {
            for one in &mut self.in_view {
                one.over = lies_over(&root, list, one.frame);
            }
        }
        self.pictured = None;
        if std::env::var_os("GLB_READER_TRACE").is_some() {
            // Each kind of cover is named once, with where it was first seen.
            for node in root.walk() {
                let covers = self.covers.contains(&node.frame) && !node.id().is_empty();
                if covers && self.named.insert(node.id().to_string()) {
                    let f = node.frame;
                    eprintln!(
                        "over the list: {} at {},{} {}x{}",
                        node.id(),
                        f.x,
                        f.y,
                        f.width,
                        f.height
                    );
                }
            }
        }
        Ok(found.map(|n| n.children.clone()).unwrap_or_default())
    }

    fn draws_unread(&mut self, row: usize) -> Option<bool> {
        let row = *self.frames.get(row)?;
        Some(draws_unread(&AndroidLine::picture(self).ok()?, row))
    }

    fn press(&mut self, handle: usize) -> Result<()> {
        let frame = self
            .frames
            .get(handle)
            .context("that element is from an older reading of the screen")?;
        let (x, y) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
        self.tap(x, y)
    }

    fn set_text(&mut self, _handle: usize, _text: &str) -> Result<()> {
        bail!("typing into LINE is not possible on Android: its input takes no text from outside")
    }

    fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
        // A list that is moved right after the viewer was left jumped to the newest message.
        if let Some(returned) = self.returned.take() {
            std::thread::sleep(AFTER_VIEWER.saturating_sub(returned.elapsed()));
        }
        let x = list.x + list.width / 2.0;
        let (from, to) = finger(list, &self.covers, distance);
        let distance = to - from;
        self.latest = None;
        self.pictured = None;
        // A finger that rests before it lifts: lifted in motion, it would fling the list on by
        // an unknown amount.
        if self
            .helped(&format!("drag {x:.0} {from:.0} {x:.0} {to:.0} 120 80"))
            .is_some()
        {
            self.dragged.set(true);
            return Ok(true);
        }
        if self.second.is_some() {
            bail!("the second screen was closed");
        }
        self.dragged.set(false);
        let at = |part: f64| format!("{x:.0} {:.0}", from + distance * part);
        let drag = format!(
            "input motionevent DOWN {} && sleep 0.05 && input motionevent MOVE {} && sleep 0.05 \
             && input motionevent MOVE {} && sleep 0.05 && input motionevent MOVE {} && sleep 0.05 \
             && input motionevent MOVE {end} && sleep 0.3 && input motionevent MOVE {end} \
             && sleep 0.05 && input motionevent UP {end}",
            at(0.0),
            at(0.25),
            at(0.5),
            at(0.75),
            end = at(1.0),
        );
        if self.shell(&drag).is_err() {
            // An Android too old to take single touch events: a slow swipe comes nearest.
            self.shell(&format!("input swipe {x:.0} {from:.0} {x:.0} {to:.0} 900"))?;
        }
        Ok(true)
    }

    /// Have LINE export the open chat as a text file ("Export chat history") and fetch the
    /// file. LINE writes it into its private folder before it offers to share it, so this
    /// works only where that folder can be read; elsewhere the answer is `None`.
    fn save_chat(
        &mut self,
        folder: &std::path::Path,
        name: &str,
    ) -> Result<Option<std::path::PathBuf>> {
        let Some(way) = self.as_owner() else {
            return Ok(None);
        };
        let run = |line: &AndroidLine, command: &str| line.shell(&way.replace("{}", command));
        let exported = |line: &AndroidLine| -> Result<Vec<(String, u64)>> {
            let listing = run(line, &format!("ls -l {EXPORTS} 2>/dev/null"))?;
            Ok(listing
                .lines()
                .filter(|l| l.ends_with(".txt"))
                .filter_map(|l| {
                    let size = l.split_whitespace().nth(4)?.parse().ok()?;
                    // The name is the title of the chat and may hold spaces: take it whole.
                    let at = l.find(':').map(|at| at + 4)?;
                    Some((l.get(at..)?.to_string(), size))
                })
                .collect())
        };
        run(self, &format!("rm -f {EXPORTS}/*.txt"))?;

        let outcome = (|| -> Result<Option<std::path::PathBuf>> {
            // The menu of the chat, its settings, and there the export.
            let root = self.read()?;
            let menu = root
                .walk()
                .into_iter()
                .filter(|n| n.id() == "header_button_layout")
                .max_by(|a, b| a.frame.x.total_cmp(&b.frame.x))
                .map(|n| n.handle)
                .context("the open chat shows no menu button")?;
            self.press(menu)?;
            for labels in [&SETTINGS_LABELS[..], &EXPORT_LABELS[..]] {
                let mut found = None;
                for _ in 0..6 {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    let root = self.read()?;
                    found = root
                        .walk()
                        .into_iter()
                        .find(|n| labels.contains(&n.text()))
                        .map(|n| n.handle);
                    if found.is_some() {
                        break;
                    }
                }
                let Some(item) = found else {
                    // A version or a language of LINE whose menu is not known here.
                    return Ok(None);
                };
                self.press(item)?;
            }
            // LINE writes the file, then asks where to send it. Wait until the file has
            // stopped growing.
            let mut last: Option<(String, u64)> = None;
            let mut whole = None;
            for _ in 0..120 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                let now = exported(self)?.into_iter().next();
                if now.is_some() && now == last {
                    whole = now;
                    break;
                }
                last = now;
            }
            let (file, _) = whole.context("LINE did not write the export of the chat")?;
            let quoted = format!("{EXPORTS}/{}", file.replace('\'', "'\\''"));
            let bytes = self.bytes(&way.replace("{}", &format!("cat \"{quoted}\"")))?;
            let target = folder.join(format!("{name}.txt"));
            std::fs::write(&target, bytes)?;
            Ok(Some(target))
        })();

        // Back to the chat, whatever happened: away from the question where to send the file,
        // out of the settings, out of the menu.
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(600));
            let root = self.read()?;
            if root
                .walk()
                .into_iter()
                .any(|n| n.id() == "chathistory_message_list")
            {
                break;
            }
            AndroidLine::back(self)?;
        }
        self.latest = None;
        self.pictured = None;
        let _ = run(self, &format!("rm -f {EXPORTS}/*.txt"));
        outcome
    }

    /// What LINE has loaded of the chats read so far fills its memory, and it does not let go
    /// of it by itself. Ended and started again it stands at its chat list; nothing is lost.
    fn start_anew(&mut self) -> Result<bool> {
        self.latest = None;
        self.pictured = None;
        self.shell(&format!("am force-stop {LINE_PACKAGE}"))?;
        std::thread::sleep(std::time::Duration::from_secs(1));
        Screen::begin(self)?;
        Ok(true)
    }

    /// Search in the chat, its calendar, back by months, the day, and the search closed again:
    /// taps alone, nothing is typed.
    fn go_to_day(&mut self, day: chrono::NaiveDate) -> Result<bool> {
        let there = self.day_in_calendar(day)?;
        let root = self.read()?;
        if let Some(close) = part(&root, "searchbar_back_button_bg") {
            self.press(close.handle)?;
            std::thread::sleep(CALENDAR_RESTS);
        }
        Ok(there)
    }

    fn back(&mut self) -> Result<bool> {
        self.latest = None;
        self.pictured = None;
        AndroidLine::back(self)?;
        Ok(true)
    }

    fn line_version(&self) -> Option<String> {
        let told = self
            .shell(&format!(
                "dumpsys package {LINE_PACKAGE} | grep -m1 versionName"
            ))
            .ok()?;
        crate::version_in(told.trim().strip_prefix("versionName=")?)
    }

    fn describe(&self) -> String {
        let model = self
            .shell("getprop ro.product.model")
            .map(|m| m.trim().to_string())
            .unwrap_or_default();
        format!("LINE for Android ({model})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LINE's viewer with a photo in it, by the places its elements were seen at.
    #[test]
    fn a_mark_of_unread_messages_is_seen_in_the_picture_of_a_row() {
        let (width, height) = (1008, 400);
        let mut picture = crate::vlm::Picture {
            width,
            height,
            pixels: vec![255; (width * height * 3) as usize],
        };
        let mut paint = |x: usize, y: usize, w: usize, h: usize, colour: [u8; 3]| {
            for at in (y..y + h).flat_map(|y| (x..x + w).map(move |x| (y * 1008 + x) * 3)) {
                picture.pixels[at..at + 3].copy_from_slice(&colour);
            }
            picture.pixels.clone()
        };
        let row = |y: f64| Frame {
            x: 0.0,
            y,
            width: 1008.0,
            height: 153.0,
        };
        // A time, a pin below it, the picture of the chat at the left, and a dot in the other row.
        paint(901, 35, 71, 33, [120, 120, 120]);
        paint(930, 90, 30, 30, [150, 155, 150]);
        paint(37, 24, 108, 108, [200, 40, 40]);
        let pixels = paint(928, 225, 33, 54, [6, 199, 85]);
        let picture = crate::vlm::Picture {
            width,
            height,
            pixels,
        };
        assert!(!draws_unread(&picture, row(0.0)));
        assert!(draws_unread(&picture, row(153.0)));
        // A row at the edge of the picture, or outside it, is no reason to fall over.
        assert!(!draws_unread(&picture, row(390.0)) && !draws_unread(&picture, row(900.0)));
    }

    #[test]
    fn a_photo_in_the_viewer_is_taken_where_no_button_lies_over_it() {
        let node = |id: &str, bounds: &str, inner: &str| {
            format!(
                r#"<node text="" resource-id="jp.naver.line.android:id/{id}" class="android.widget.ImageView" content-desc="" bounds="{bounds}">{inner}</node>"#
            )
        };
        let viewer = |tooltip: &str| {
            let xml = format!(
                "<hierarchy>{}</hierarchy>",
                node(
                    "chat_gallery_root",
                    "[0,0][1080,2400]",
                    &[
                        node("zoom_image_view", "[3,128][1077,2400]", ""),
                        node(
                            "chat_gallery_header",
                            "[0,128][1080,254]",
                            &node("chat_gallery_back", "[0,128][116,254]", ""),
                        ),
                        tooltip.to_string(),
                        node(
                            "chat_gallery_reaction_dim_background_view",
                            "[0,1838][1080,2203]",
                            ""
                        ),
                        node(
                            "chat_gallery_image_edit_button",
                            "[964,2095][1056,2187]",
                            ""
                        ),
                        node("chat_media_content_action_bar", "[0,2203][1080,2400]", ""),
                    ]
                    .concat(),
                )
            );
            room_in_viewer(&parse_dump(&xml, &mut Vec::new()))
        };
        let room = viewer("").expect("a photo");
        assert_eq!((room.frame.y, room.frame.bottom()), (254.0, 2095.0));
        // A photo of 3 by 4 is clear of them, one of 9 by 16 is not.
        assert!(room.high > 4.0 / 3.0 && room.high < 16.0 / 9.0);
        let tooltip = node("tooltip", "[85,236][781,455]", "");
        assert_eq!(viewer(&tooltip).unwrap().frame.y, 455.0);
        let nothing = parse_dump("<hierarchy></hierarchy>", &mut Vec::new());
        assert!(room_in_viewer(&nothing).is_none());
    }

    #[test]
    fn a_thumbnail_is_told_by_its_folder_and_number_and_by_no_other_name() {
        let list = "90000 ./c0ffee/messages/1234\n15023 ./c0ffee/messages/1234.thumb\n\
                    32 ./c0ffee/messages/77\n700000 ./c0ffee/messages/1234.original\n\
                    14000 ./c0ffee/messages/9.thumb\n500 ./beef/messages/9";
        let told = thumbnails_in(list);
        assert_eq!(told.len(), 2);
        assert_eq!(
            (told[0].folder.as_str(), told[0].number, told[0].size),
            ("c0ffee", 1234, 15023)
        );
        let whole = Whole {
            shown: Some(90000),
            sent: Some(700000),
        };
        assert_eq!(told[0].whole, whole);
        // What lies in another folder under the number is of another message.
        assert_eq!(told[1].whole, Whole::default());
        for other in [
            "15023 ./c0ffee/messages/1234",
            "15023 ./c0ffee/messages/a;b.thumb",
            "15023 ./c 0;rm/messages/1234.thumb",
            "15023 ./../messages/1234.thumb",
            "find: no such file",
        ] {
            assert!(thumbnails_in(other).is_empty(), "{other}");
        }
    }

    #[test]
    fn what_only_holds_other_elements_lies_over_nothing() {
        let node = |id: &str, bounds: &str, inner: &str| {
            format!(
                r#"<node text="" resource-id="a:id/{id}" class="View" content-desc="" bounds="{bounds}">{inner}</node>"#
            )
        };
        let photo = node("chat_ui_row_image", "[100,400][500,800]", "");
        let floats = node(
            "float",
            "[0,100][1000,700]",
            &node("pill", "[400,110][600,430]", ""),
        );
        let xml = format!(
            "<hierarchy>{}</hierarchy>",
            node(
                "all",
                "[0,0][1000,2000]",
                &(node("list", "[0,100][1000,2000]", &photo) + &floats)
            )
        );
        let root = parse_dump(&xml, &mut Vec::new());
        let list = part(&root, "list").unwrap();
        let place = part(&root, "chat_ui_row_image").unwrap().frame;
        let over = lies_over(&root, list, place);
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].y, over[0].bottom()), (110.0, 430.0));
        let lower = Frame { y: 500.0, ..place };
        assert!(lies_over(&root, list, lower).is_empty());
    }

    #[test]
    fn a_photo_is_cut_out_of_the_black_around_it() {
        let shown = Picture {
            width: 40,
            height: 60,
            pixels: (0..40 * 60)
                .flat_map(|dot| {
                    let (x, y) = (dot % 40, dot / 40);
                    let on = (2..38).contains(&x) && (10..45).contains(&y);
                    if on { [120, 7, 0] } else { [0; 3] }
                })
                .collect(),
        };
        let photo = on_black(&shown).unwrap();
        assert_eq!((photo.width, photo.height), (36, 35));
        assert!(
            photo
                .pixels
                .as_chunks::<3>()
                .0
                .iter()
                .all(|dot| dot[0] == 120)
        );
        let black = Picture {
            pixels: vec![0; 40 * 60 * 3],
            ..shown
        };
        assert!(on_black(&black).is_none());
    }

    #[test]
    fn the_finger_is_put_down_under_the_banners() {
        let list = Frame {
            x: 0.0,
            y: 271.0,
            width: 1008.0,
            height: 1798.0,
        };
        let banner = |y: f64, height: f64| Frame { y, height, ..list };
        // An advertisement and an announcement under it.
        let covers = [banner(271.0, 225.0), banner(496.0, 133.0)];
        let (from, to) = finger(list, &covers, 1169.0);
        assert!(from > 629.0 && to < list.bottom());
        assert_eq!((to - from).round(), 1169.0);
        // Higher banners: under them too, and as far as there is room.
        let (from, to) = finger(list, &[banner(271.0, 600.0)], 1169.0);
        assert!(from > 871.0 && to < list.bottom() && to - from > 1000.0);
        // A short way, and one back, go over the middle.
        assert_eq!(finger(list, &covers, 400.0), (970.0, 1370.0));
        assert_eq!(finger(list, &covers, -400.0), (1370.0, 970.0));
    }

    #[test]
    fn the_heap_in_use_is_that_of_the_fullest_process() {
        let told = "** MEMINFO in pid 10762 [x:web] **\n  Dalvik Heap     3000     2900      0       10     5000    12000     6500     5500\n\
                    ** MEMINFO in pid 9751 [x] **\n  Native Heap    90000    89000      0       10   95000   130000   110000    20000\n\
                    \x20 Dalvik Heap    49628    49000      4       10    71336   120000   101000    19000\n  Dalvik Other     9000     8000        0        0    12000\n";
        assert_eq!(heap_in_use(told), Some(101000));
        assert_eq!(heap_in_use("No process found for: x"), None);
        assert_eq!(kilobytes("512m\n"), Some(524288));
        assert_eq!(kilobytes(""), None);
    }

    #[test]
    fn the_screen_line_is_on_is_the_one_its_task_is_under() {
        let told = "RootTask id=1 bounds=[0,0][1008,2244] displayId=0 userId=0\n \
                    configuration={1.15}\n  taskId=9: com.example/com.example.Main visible=true\n\n\
                    RootTask id=7 bounds=[0,0][1008,2244] displayId=50 userId=0\n  \
                    taskId=7: jp.naver.line.android/jp.naver.line.android.a visible=true\n";
        assert_eq!(display_of_line(told), Some(50));
        assert_eq!(
            display_of_line(&told.replace("displayId=50", "displayId=0")),
            Some(0)
        );
        assert_eq!(
            display_of_line("RootTask id=1 displayId=0 userId=0\n"),
            None
        );
    }

    #[test]
    fn the_second_screen_is_as_large_as_the_first_and_lines_task_moves_there() {
        assert_eq!(last_size("Physical size: 1008x2244\n"), Some((1008, 2244)));
        assert_eq!(
            last_size("Physical size: 1344x2992\nOverride size: 1008x2244\n"),
            Some((1008, 2244))
        );
        assert_eq!(last_size("nothing"), None);
        let told = "RootTask id=3173 bounds=[0,0][1008,2244] displayId=0 userId=0\n  \
                    taskId=3173: some.app/some.app.Main bounds=[0,0][1008,2244]\n\
                    RootTask id=3181 bounds=[0,0][1008,2244] displayId=0 userId=0\n  \
                    taskId=3181: jp.naver.line.android/jp.naver.line.android.activity.Splash\n";
        assert_eq!(task_of_line(told), Some(3181));
        assert_eq!(task_of_line(""), None);
    }

    #[test]
    fn a_layout_dump_becomes_a_tree() {
        let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0">
<node index="0" text="" resource-id="" class="android.widget.FrameLayout" content-desc="" bounds="[0,0][1080,2400]">
<node index="0" text="" resource-id="app:id/chat_list" class="androidx.recyclerview.widget.RecyclerView" content-desc="" bounds="[0,200][1080,2300]">
<node index="0" text="" resource-id="app:id/row" class="android.view.ViewGroup" content-desc="" bounds="[0,200][1080,400]"><node index="0" text="A &amp; B" resource-id="app:id/name" class="android.widget.TextView" content-desc="" bounds="[200,220][800,280]" /></node>
<node index="1" text="" resource-id="app:id/row" class="android.view.ViewGroup" content-desc="second" bounds="[0,400][1080,600]" />
</node></node></hierarchy>"#;
        let mut frames = Vec::new();
        let root = parse_dump(xml, &mut frames);
        let all = root.walk();
        assert_eq!(all.len(), 6);
        assert_eq!(root.frame.height, 2400.0);
        let list = all.iter().find(|n| n.role == Role::List).unwrap();
        assert_eq!(list.native_role, "RecyclerView#chat_list");
        assert_eq!(list.children.len(), 2);
        assert_eq!(list.children[0].children[0].value, "A & B");
        assert_eq!(list.children[1].label, "second");
        assert_eq!(frames[list.children[1].handle].y, 400.0);
    }

    #[test]
    fn what_lies_over_a_list_is_told() {
        let xml = r#"<hierarchy rotation="0"><node class="android.widget.FrameLayout" bounds="[0,0][1080,2400]">
<node class="androidx.recyclerview.widget.RecyclerView" resource-id="x:id/chathistory_message_list" bounds="[0,270][1080,2203]">
<node class="android.view.ViewGroup" bounds="[0,300][1080,400]"><node class="android.widget.TextView" resource-id="x:id/chat_ui_message_text" text="under" bounds="[100,310][500,390]" /></node>
</node>
<node class="android.widget.FrameLayout" resource-id="x:id/suggestion_area" bounds="[0,270][1080,2203]">
<node class="android.widget.RelativeLayout" bounds="[0,270][1080,2203]" /></node>
<node class="android.view.ViewGroup" resource-id="x:id/top_floating" bounds="[0,270][1080,533]">
<node class="android.widget.TextView" resource-id="x:id/ad_title" text="buy" bounds="[273,320][985,374]" /></node>
<node class="android.view.ViewGroup" bounds="[0,1751][1080,2203]">
<node class="android.widget.RelativeLayout" resource-id="x:id/new_message" bounds="[0,2095][1080,2203]" /></node>
<node class="android.widget.EditText" resource-id="x:id/input" bounds="[0,2203][1080,2400]" />
</node></hierarchy>"#;
        let mut frames = Vec::new();
        let root = parse_dump(xml, &mut frames);
        let list = root
            .walk()
            .into_iter()
            .find(|n| n.role == Role::List)
            .unwrap();
        let covers = covers_of(&root, list);
        // The layer as large as the list, the nameless holder and the field under the list
        // are no covers; the advertisement, its title and the bar of a new message are.
        let tops: Vec<f64> = covers.iter().map(|f| f.y).collect();
        assert_eq!(tops, vec![270.0, 320.0, 2095.0]);
        assert_eq!(covers[0].height, 263.0);
    }
}
