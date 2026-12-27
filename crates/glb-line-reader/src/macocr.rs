//! The text recognition macOS brings along (the Vision framework), as a recognizer: nothing
//! has to be installed for it, and it reads Chinese, Japanese and Latin writing.
//!
//! Vision is spoken to through the Objective-C runtime directly, as the accessibility
//! interface is in `macos.rs`: a handful of messages, and no further code to depend on.

use crate::ocr::{Recognizer, TextLine};
use crate::ui::Frame;
use anyhow::{Result, bail};
use std::ffi::{CStr, CString, c_char, c_void};

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// A part of a string of Objective-C: where it starts and how long it is, in the units of
/// UTF-16.
#[repr(C)]
#[derive(Clone, Copy)]
struct Range {
    start: usize,
    length: usize,
}

/// The parts of a text between its spaces, each with its range in the units of UTF-16.
fn parts(text: &str) -> Vec<(String, Range)> {
    let mut parts: Vec<(String, Range)> = Vec::new();
    let mut at = 0;
    let mut open = false;
    for letter in text.chars() {
        let width = letter.len_utf16();
        if letter.is_whitespace() {
            open = false;
        } else if open {
            let last = parts.last_mut().expect("opened");
            last.0.push(letter);
            last.1.length += width;
        } else {
            parts.push((
                letter.to_string(),
                Range {
                    start: at,
                    length: width,
                },
            ));
            open = true;
        }
        at += width;
    }
    parts
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

/// A message with these arguments and this answer. Objective-C has one entry for all
/// messages, which has to be called as the function the message is.
macro_rules! send {
    ($answer:ty; $to:expr, $name:expr $(, $argument:expr => $kind:ty)*) => {{
        let message: unsafe extern "C" fn(Id, Sel $(, $kind)*) -> $answer =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        message($to, sel_registerName($name.as_ptr()) $(, $argument)*)
    }};
}

/// # Safety
/// `text` is a string of Objective-C or null.
unsafe fn text_of(text: Id) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the bytes belong to the string, which lives until the pool is let go.
    unsafe {
        let bytes = send!(*const c_char; text, c"UTF8String");
        if bytes.is_null() {
            String::new()
        } else {
            CStr::from_ptr(bytes).to_string_lossy().into_owned()
        }
    }
}

/// # Safety
/// `observation` is an observation of text of Vision.
unsafe fn place_of(observation: Id) -> Rect {
    // SAFETY: the message answers with four numbers; on Intel such an answer is written to
    // where the caller says, by an entry of its own.
    unsafe {
        #[cfg(target_arch = "x86_64")]
        {
            let mut place = Rect::default();
            let message: unsafe extern "C" fn(*mut Rect, Id, Sel) =
                std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
            message(
                &mut place,
                observation,
                sel_registerName(c"boundingBox".as_ptr()),
            );
            place
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            send!(Rect; observation, c"boundingBox")
        }
    }
}

/// How wide and high a PNG picture is, from its first lines.
fn size_of(png: &[u8]) -> Option<(f64, f64)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let number = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Some((f64::from(number(16)), f64::from(number(20))))
}

/// What Vision calls a language that is named the way Tesseract names it; other names are
/// taken as Vision's own (`zh-Hant`, `en-US`).
fn language(name: &str) -> &str {
    match name {
        "chi_tra" => "zh-Hant",
        "chi_sim" => "zh-Hans",
        "eng" => "en-US",
        "jpn" => "ja-JP",
        "kor" => "ko-KR",
        "tha" => "th-TH",
        "deu" => "de-DE",
        "fra" => "fr-FR",
        "spa" => "es-ES",
        other => other,
    }
}

/// The recognizer of macOS.
pub struct Vision {
    languages: Vec<CString>,
    /// The languages as they were named, to hand on.
    named: String,
    /// Whether macOS stopped reading pictures in this program.
    stuck: bool,
}

/// Lines as JSON, for one program to hand them to another.
pub fn to_json(lines: &[TextLine]) -> String {
    let lines: Vec<_> = lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "text": line.text,
                "x": line.frame.x,
                "y": line.frame.y,
                "width": line.frame.width,
                "height": line.frame.height,
            })
        })
        .collect();
    serde_json::Value::Array(lines).to_string()
}

/// What [`to_json`] wrote.
fn from_json(json: &str) -> Result<Vec<TextLine>> {
    let lines: Vec<serde_json::Value> = serde_json::from_str(json.trim())?;
    Ok(lines
        .iter()
        .map(|line| {
            let number = |name: &str| line[name].as_f64().unwrap_or(0.0);
            TextLine {
                text: line["text"].as_str().unwrap_or_default().to_string(),
                frame: Frame {
                    x: number("x"),
                    y: number("y"),
                    width: number("width"),
                    height: number("height"),
                },
            }
        })
        .collect())
}

impl Vision {
    /// `languages` joined by `+` or `,`, the ones the chats are mostly in first.
    pub fn new(languages: &str) -> Result<Self> {
        let named = languages.to_string();
        let languages = languages
            .split(['+', ','])
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| CString::new(language(name)).map_err(Into::into))
            .collect::<Result<Vec<_>>>()?;
        // SAFETY: a plain question to the runtime.
        if unsafe { objc_getClass(c"VNRecognizeTextRequest".as_ptr()) }.is_null() {
            bail!("this macOS has no text recognition of its own (it came with macOS 10.15)");
        }
        Ok(Self {
            languages,
            named,
            stuck: false,
        })
    }

    /// The lines or the parts of a picture, read here or by a program of its own.
    fn either(&mut self, png: &[u8], apart: bool) -> Result<Vec<TextLine>> {
        // At times macOS reads the first picture a program gives it and refuses every other
        // one, for a minute or for good; what it refuses here it reads for a program that was
        // just started. So once it has refused, each picture is read by a program of its own.
        if !self.stuck {
            match self.here(png, apart) {
                Ok(lines) => return Ok(lines),
                Err(error) => {
                    if std::env::var_os("GLB_READER_TRACE").is_some() {
                        eprintln!("{error:#}: each picture is read by a program of its own now");
                    }
                    self.stuck = true;
                }
            }
        }
        let mut tries = 0;
        loop {
            let lines = self.aside(png, apart);
            tries += 1;
            if lines.is_ok() || tries == 4 {
                return lines;
            }
            std::thread::sleep(std::time::Duration::from_millis(700 * tries));
        }
    }

    /// The lines of a picture, read in this program; `apart`: what is between spaces each
    /// for itself.
    pub fn here(&self, png: &[u8], apart: bool) -> Result<Vec<TextLine>> {
        let Some((width, height)) = size_of(png) else {
            bail!("the picture of the screen is not a PNG picture");
        };
        // SAFETY: the pool is let go on every way out, after the texts were copied.
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let lines = self.read(png, width, height, apart);
            objc_autoreleasePoolPop(pool);
            lines
        }
    }

    /// The lines of a picture, read by this program started once more for nothing else.
    fn aside(&self, png: &[u8], apart: bool) -> Result<Vec<TextLine>> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new(std::env::current_exe()?)
            .args(["recognize", "--languages", &self.named])
            .args(apart.then_some("--apart"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().expect("asked for");
        let picture = png.to_vec();
        let writer = std::thread::spawn(move || input.write_all(&picture));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        from_json(&String::from_utf8_lossy(&out.stdout))
    }

    /// # Safety
    /// Called inside a pool for what Objective-C hands out.
    unsafe fn read(
        &self,
        png: &[u8],
        width: f64,
        height: f64,
        apart: bool,
    ) -> Result<Vec<TextLine>> {
        // SAFETY: every object is one the runtime handed out just before, and each message is
        // called as Apple declares it. What was made with `alloc` is let go again.
        unsafe {
            let class = |name: &CStr| objc_getClass(name.as_ptr());
            let data = send!(Id; class(c"NSData"), c"dataWithBytes:length:",
                png.as_ptr() => *const u8, png.len() => usize);
            let options = send!(Id; class(c"NSDictionary"), c"dictionary");
            let handler = send!(Id; class(c"VNImageRequestHandler"), c"alloc");
            let handler = send!(Id; handler, c"initWithData:options:", data => Id, options => Id);
            let request = send!(Id; class(c"VNRecognizeTextRequest"), c"alloc");
            let request = send!(Id; request, c"init");
            if handler.is_null() || request.is_null() {
                bail!("macOS would not set up its text recognition");
            }
            // 0: as exact as it can, which is what reads Chinese at all.
            send!((); request, c"setRecognitionLevel:", 0isize => isize);
            send!((); request, c"setUsesLanguageCorrection:", 1i8 => i8);
            if !self.languages.is_empty() {
                let names = send!(Id; class(c"NSMutableArray"), c"array");
                for name in &self.languages {
                    let name = send!(Id; class(c"NSString"), c"stringWithUTF8String:",
                        name.as_ptr() => *const c_char);
                    send!((); names, c"addObject:", name => Id);
                }
                send!((); request, c"setRecognitionLanguages:", names => Id);
            }
            let requests = send!(Id; class(c"NSArray"), c"arrayWithObject:", request => Id);
            let mut error: Id = std::ptr::null_mut();
            let done = send!(i8; handler, c"performRequests:error:",
                requests => Id, &mut error => *mut Id);
            let mut lines = Vec::new();
            let outcome = if done == 0 {
                let said = if error.is_null() {
                    String::new()
                } else {
                    text_of(send!(Id; error, c"localizedDescription"))
                };
                Err(anyhow::anyhow!(
                    "macOS could not read the picture ({width:.0} by {height:.0}): {said}"
                ))
            } else {
                let found = send!(Id; request, c"results");
                let count = if found.is_null() {
                    0
                } else {
                    send!(usize; found, c"count")
                };
                for index in 0..count {
                    let observation = send!(Id; found, c"objectAtIndex:", index => usize);
                    let best = send!(Id; observation, c"topCandidates:", 1usize => usize);
                    if best.is_null() || send!(usize; best, c"count") == 0 {
                        continue;
                    }
                    let first = send!(Id; best, c"objectAtIndex:", 0usize => usize);
                    let text = text_of(send!(Id; first, c"string"));
                    if text.trim().is_empty() {
                        continue;
                    }
                    // Vision measures in parts of the picture, from its lower left corner.
                    let framed = |place: Rect| Frame {
                        x: place.x * width,
                        y: (1.0 - place.y - place.height) * height,
                        width: place.width * width,
                        height: place.height * height,
                    };
                    let whole = framed(place_of(observation));
                    let pieces = if apart { parts(&text) } else { Vec::new() };
                    if pieces.len() < 2 {
                        lines.push(TextLine { text, frame: whole });
                        continue;
                    }
                    // What stands side by side in a line may belong to different things: a
                    // message and the time next to it. Each part gets its own place.
                    for (piece, range) in pieces {
                        let mut error: Id = std::ptr::null_mut();
                        let found = send!(Id; first, c"boundingBoxForRange:error:",
                            range => Range, &mut error => *mut Id);
                        let frame = if found.is_null() {
                            whole
                        } else {
                            framed(place_of(found))
                        };
                        lines.push(TextLine { text: piece, frame });
                    }
                }
                Ok(())
            };
            send!((); request, c"release");
            send!((); handler, c"release");
            outcome?;
            // From the top down, as a reader of the screen expects them.
            lines.sort_by(|a, b| a.frame.y.total_cmp(&b.frame.y));
            Ok(lines)
        }
    }
}

impl Recognizer for Vision {
    fn lines(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        self.either(png, false)
    }

    fn words(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        self.either(png, true)
    }

    fn describe(&self) -> String {
        let languages: Vec<_> = self
            .languages
            .iter()
            .map(|name| name.to_string_lossy())
            .collect();
        format!("macOS ({})", languages.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_a_picture_is_read_from_its_head() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(1080u32.to_be_bytes());
        png.extend(2400u32.to_be_bytes());
        assert_eq!(size_of(&png), Some((1080.0, 2400.0)));
        assert_eq!(size_of(b"GIF89a"), None);
    }

    #[test]
    fn lines_come_back_as_they_were_handed_on() {
        let lines = vec![TextLine {
            text: "早安 \"你好\"".to_string(),
            frame: Frame {
                x: 1.5,
                y: 2.0,
                width: 30.0,
                height: 4.25,
            },
        }];
        let back = from_json(&to_json(&lines)).unwrap();
        assert_eq!(back[0].text, lines[0].text);
        assert_eq!(back[0].frame, lines[0].frame);
    }

    #[test]
    fn a_line_falls_apart_at_its_spaces() {
        let found = parts("早安😀 10:32  AM");
        let told: Vec<_> = found
            .iter()
            .map(|(text, range)| (text.as_str(), range.start, range.length))
            .collect();
        assert_eq!(told, [("早安😀", 0, 4), ("10:32", 5, 5), ("AM", 12, 2)]);
    }

    #[test]
    fn languages_named_as_for_tesseract_are_understood() {
        let vision = Vision::new("chi_tra+eng, ja-JP").unwrap();
        assert_eq!(vision.describe(), "macOS (zh-Hant, en-US, ja-JP)");
    }
}
