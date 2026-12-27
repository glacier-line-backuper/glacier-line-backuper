//! LINE for Android, read over the Android Debug Bridge.
//!
//! The device is a phone or tablet with LINE signed in (as an additional device or as the main
//! one), connected by USB or over the network with "USB debugging" allowed. What is on its screen
//! is asked of Android's own layout dump; taps and swipes go through `adb shell input`. Nothing
//! is installed on the device.

use crate::ui::{Frame, Node, Role, Screen};
use anyhow::{Context, Result, bail};
use regex::Regex;
use std::process::Command;
use std::sync::LazyLock;

/// LINE on one Android device.
pub struct AndroidLine {
    adb: String,
    serial: Option<String>,
    /// Where the elements of the latest reading are, by handle.
    frames: Vec<Frame>,
    /// The latest reading, as long as nothing was done to the screen since. Asking Android
    /// takes two seconds, so a second look right after the first uses the same answer.
    latest: Option<(std::time::Instant, String)>,
}

impl AndroidLine {
    /// Find the device. `serial` is needed when more than one is connected.
    pub fn connect(serial: Option<String>) -> Result<Self> {
        let adb = std::env::var("GLB_ADB").unwrap_or_else(|_| "adb".to_string());
        let line = Self {
            adb,
            serial,
            frames: Vec::new(),
            latest: None,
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
        let out = command
            .args(arguments)
            .output()
            .with_context(|| format!("could not run {}", self.adb))?;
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
        self.bytes("screencap -p")
    }

    /// Touch the screen at one place.
    pub fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        self.latest = None;
        self.shell(&format!("input tap {x:.0} {y:.0}")).map(drop)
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

    /// Press the Back key.
    pub fn back(&self) -> Result<()> {
        self.shell("input keyevent 4").map(drop)
    }

    /// The layout of the screen as Android describes it.
    pub fn dump(&self) -> Result<String> {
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
    root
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

impl Screen for AndroidLine {
    /// Wake the device and bring LINE to the front, as tapping its icon would.
    fn begin(&mut self) -> Result<()> {
        self.shell("input keyevent KEYCODE_WAKEUP")?;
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
        let near = |frame: &Frame| (frame.x - list.x).abs() + (frame.y - list.y).abs();
        let found = root
            .walk()
            .into_iter()
            .filter(|n| n.role == Role::List)
            // Of lists in the same place the innermost holds the rows.
            .rev()
            .min_by(|a, b| near(&a.frame).total_cmp(&near(&b.frame)))
            .map(|n| n.children.clone())
            .unwrap_or_default();
        Ok(found)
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
        let x = list.x + list.width / 2.0;
        let room = list.height * 0.8;
        let distance = distance.clamp(-room, room);
        let from = list.y + list.height / 2.0 - distance / 2.0;
        let to = from + distance;
        self.latest = None;
        // A finger that rests before it lifts: lifted in motion, it would fling the list on by
        // an unknown amount.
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
        let _ = run(self, &format!("rm -f {EXPORTS}/*.txt"));
        outcome
    }

    fn back(&mut self) -> Result<bool> {
        self.latest = None;
        AndroidLine::back(self)?;
        Ok(true)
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
}
