//! The words in the picture of a window, found by the text recognition Windows itself brings.
//!
//! Nothing is installed for it: Windows 10 and later recognize text in the languages the user
//! has set up. The picture is asked of the window itself, so it is the same whether the window
//! is in front, behind others or under the reader's cover.

use crate::ocr::TextLine;
use crate::ui::Frame;
use anyhow::{Context, Result, bail};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, ReleaseDC, SRCCOPY, SelectObject,
    SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// Also what the window draws with the graphics card, which the plain way leaves black.
const WHOLE_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// The picture of a window: where it is on the screen, how large, and its points as blue,
/// green, red and one byte to spare, row by row from the top.
pub(crate) struct Picture {
    pub(crate) place: RECT,
    pub(crate) width: i32,
    pub(crate) height: i32,
    /// How many points of the picture one point of the window became: the writing of a window
    /// is small, and enlarged it is recognized far better.
    pub(crate) scale: i32,
    pub(crate) points: Vec<u8>,
}

/// How much the picture is enlarged before it is read; `GLB_OCR_SCALE` sets another (1 to 4).
fn scale() -> i32 {
    std::env::var("GLB_OCR_SCALE")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(2)
        .clamp(1, 4)
}

pub(crate) fn picture_of(window: HWND) -> Result<Picture> {
    picture_at(window, scale())
}

/// The picture of a window, each of its points made `scale` points wide and high.
pub(crate) fn picture_at(window: HWND, scale: i32) -> Result<Picture> {
    let mut place = RECT::default();
    // SAFETY: plain calls of the window system with values that live through them; what is
    // made here is given back before leaving.
    unsafe {
        GetWindowRect(window, &mut place).context("the window does not tell where it is")?;
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        if width <= 0 || height <= 0 {
            bail!("the window has no size: is it put away?");
        }
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first row is the top one.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(screen), &layout, DIB_RGB_COLORS, &mut bits, None, 0);
        let taken = match &bitmap {
            Ok(bitmap) if !bits.is_null() => {
                let before = SelectObject(memory, (*bitmap).into());
                let drawn = PrintWindow(window, memory, WHOLE_CONTENT).as_bool();
                let points = if scale == 1 {
                    Some(
                        std::slice::from_raw_parts(
                            bits.cast::<u8>(),
                            width as usize * height as usize * 4,
                        )
                        .to_vec(),
                    )
                } else {
                    // The same picture again, larger and smoothed.
                    let mut large = layout;
                    large.bmiHeader.biWidth = width * scale;
                    large.bmiHeader.biHeight = -height * scale;
                    let mut large_bits = std::ptr::null_mut();
                    let target = CreateCompatibleDC(Some(screen));
                    let large_bitmap = CreateDIBSection(
                        Some(screen),
                        &large,
                        DIB_RGB_COLORS,
                        &mut large_bits,
                        None,
                        0,
                    );
                    let points = match &large_bitmap {
                        Ok(large_bitmap) if !large_bits.is_null() => {
                            let held = SelectObject(target, (*large_bitmap).into());
                            SetStretchBltMode(target, HALFTONE);
                            let done = StretchBlt(
                                target,
                                0,
                                0,
                                width * scale,
                                height * scale,
                                Some(memory),
                                0,
                                0,
                                width,
                                height,
                                SRCCOPY,
                            )
                            .as_bool();
                            let points = std::slice::from_raw_parts(
                                large_bits.cast::<u8>(),
                                (width * scale) as usize * (height * scale) as usize * 4,
                            )
                            .to_vec();
                            SelectObject(target, held);
                            done.then_some(points)
                        }
                        _ => None,
                    };
                    if let Ok(large_bitmap) = large_bitmap {
                        let _ = DeleteObject(large_bitmap.into());
                    }
                    let _ = DeleteDC(target);
                    points
                };
                SelectObject(memory, before);
                points.filter(|_| drawn)
            }
            _ => None,
        };
        if let Ok(bitmap) = bitmap {
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        Ok(Picture {
            place,
            width: width * scale,
            height: height * scale,
            scale,
            points: taken.context("the window gave no picture of itself")?,
        })
    }
}

/// A part of the screen as it is shown right now, with whatever lies in front there: for
/// a window that gives no picture of itself (a menu).
pub(crate) fn screen_at(place: RECT) -> Result<Picture> {
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    if width <= 0 || height <= 0 {
        bail!("that part of the screen has no size");
    }
    // SAFETY: as in `picture_at`.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(screen), &layout, DIB_RGB_COLORS, &mut bits, None, 0);
        let taken = match &bitmap {
            Ok(bitmap) if !bits.is_null() => {
                let before = SelectObject(memory, (*bitmap).into());
                let copied = BitBlt(
                    memory,
                    0,
                    0,
                    width,
                    height,
                    Some(screen),
                    place.left,
                    place.top,
                    SRCCOPY,
                )
                .is_ok();
                let points = std::slice::from_raw_parts(
                    bits.cast::<u8>(),
                    width as usize * height as usize * 4,
                )
                .to_vec();
                SelectObject(memory, before);
                copied.then_some(points)
            }
            _ => None,
        };
        if let Ok(bitmap) = bitmap {
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        Ok(Picture {
            place,
            width,
            height,
            scale: 1,
            points: taken.context("the screen gave no picture of itself")?,
        })
    }
}

impl Picture {
    /// The picture as red, green and blue, dot by dot.
    pub(crate) fn dots(&self) -> crate::vlm::Picture {
        let mut pixels = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for point in self.points.as_chunks::<4>().0 {
            pixels.extend([point[2], point[1], point[0]]);
        }
        crate::vlm::Picture {
            width: self.width as u32,
            height: self.height as u32,
            pixels,
        }
    }

    /// A part of the picture as a PNG file, with where it is on the screen.
    pub(crate) fn part(&self, part: Frame) -> Result<crate::ui::Picture> {
        let by = self.scale as f64;
        let (width, height) = (self.width as usize, self.height as usize);
        let within = |value: f64, most: usize| (value.max(0.0) as usize).min(most);
        let x0 = within((part.x - f64::from(self.place.left)) * by, width);
        let y0 = within((part.y - f64::from(self.place.top)) * by, height);
        let x1 = within(
            (part.x + part.width - f64::from(self.place.left)) * by,
            width,
        );
        let y1 = within(
            (part.y + part.height - f64::from(self.place.top)) * by,
            height,
        );
        if x1 <= x0 || y1 <= y0 {
            bail!("that part of the screen is not in LINE's window");
        }
        let mut plain = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
        for y in y0..y1 {
            let row = &self.points[(y * width + x0) * 4..(y * width + x1) * 4];
            for point in row.as_chunks::<4>().0 {
                plain.extend([point[2], point[1], point[0]]);
            }
        }
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, (x1 - x0) as u32, (y1 - y0) as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&plain)?;
        }
        Ok(crate::ui::Picture {
            png,
            left: f64::from(self.place.left) + x0 as f64 / by,
            top: f64::from(self.place.top) + y0 as f64 / by,
            scale: by,
        })
    }

    /// Write a part of the picture as a PNG file: `top` rows left out above, `bottom` below,
    /// and around what is left the margin of one colour the app puts around a photo. `None`
    /// where nothing but that margin is there.
    pub(crate) fn save_inside(
        &self,
        top: usize,
        bottom: usize,
        path: &std::path::Path,
    ) -> Result<Option<(usize, usize)>> {
        let (width, height) = (self.width as usize, self.height as usize);
        if height <= top + bottom + 8 || width < 16 {
            return Ok(None);
        }
        let point = |x: usize, y: usize| {
            let at = (y * width + x) * 4;
            [self.points[at], self.points[at + 1], self.points[at + 2]]
        };
        let (first, last) = (top, height - bottom);
        let ground = point(3, first + 3);
        let like = |a: [u8; 3]| (0..3).all(|c| a[c].abs_diff(ground[c]) <= 10);
        // The photo is the block that is not of that colour. Around it the viewer writes
        // and draws a little (a name, arrows), so a row or column belongs to the photo only if
        // a good part of it is something else than the margin; and of several such blocks the
        // widest one is taken. Rows and columns are found by turns, each within the other.
        fn widest(
            from: usize,
            to: usize,
            belongs: impl Fn(usize) -> bool,
        ) -> Option<(usize, usize)> {
            let mut best: Option<(usize, usize)> = None;
            let mut start = None;
            for at in from..=to {
                let inside = at < to && belongs(at);
                match (inside, start) {
                    (true, None) => start = Some(at),
                    (false, Some(begun)) => {
                        if best.is_none_or(|(a, b)| at - begun > b - a) {
                            best = Some((begun, at));
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
            best
        }
        let share = |others: usize, of: usize| others * 5 >= of;
        let (mut x0, mut x1, mut y0, mut y1) = (0, width, first, last);
        for _ in 0..3 {
            let Some(columns) = widest(0, width, |x| {
                share((y0..y1).filter(|y| !like(point(x, *y))).count(), y1 - y0)
            }) else {
                return Ok(None);
            };
            (x0, x1) = columns;
            let Some(rows) = widest(first, last, |y| {
                share((x0..x1).filter(|x| !like(point(*x, y))).count(), x1 - x0)
            }) else {
                return Ok(None);
            };
            (y0, y1) = rows;
        }
        if x1 - x0 < 24 || y1 - y0 < 24 {
            return Ok(None);
        }
        let mut plain = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
        for y in y0..y1 {
            for x in x0..x1 {
                let [blue, green, red] = point(x, y);
                plain.extend([red, green, blue]);
            }
        }
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut encoder = png::Encoder::new(file, (x1 - x0) as u32, (y1 - y0) as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&plain)?;
        Ok(Some((x1 - x0, y1 - y0)))
    }

    /// A number that is the same for the same picture, to tell whether it still changes.
    pub(crate) fn mark(&self) -> u64 {
        self.points.as_chunks::<4>().0.iter().step_by(61).fold(
            14_695_981_039_346_656_037u64,
            |mark, point| {
                (mark ^ u64::from(point[1]) ^ (u64::from(point[2]) << 8))
                    .wrapping_mul(1_099_511_628_211)
            },
        )
    }
}

/// The recognizer to use. Windows tries the user's languages in the order they are set up, and
/// with English first it reads Chinese or Japanese as nonsense; a recognizer for those reads
/// Latin letters as well. So: the language named in `GLB_OCR_LANGUAGE` (as Windows names it,
/// `zh-Hant-TW`), else the first one installed that is not English, else whatever there is.
fn engine() -> Result<OcrEngine> {
    let wanted = std::env::var("GLB_OCR_LANGUAGE")
        .ok()
        .filter(|tag| !tag.trim().is_empty());
    for language in OcrEngine::AvailableRecognizerLanguages()? {
        let tag = language.LanguageTag()?.to_string();
        let fits = match &wanted {
            Some(wanted) => tag.eq_ignore_ascii_case(wanted.trim()),
            None => !tag.to_ascii_lowercase().starts_with("en"),
        };
        if fits {
            return Ok(OcrEngine::TryCreateFromLanguage(&language)?);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .context("Windows has no text recognition for the languages set up on this computer")
}

/// The words Windows recognizes in a window, each with where it is on the screen, and the
/// language they were recognized in, as Windows names it.
pub fn words_in(window: HWND) -> Result<(Vec<TextLine>, String)> {
    let picture = picture_of(window)?;
    let engine = engine()?;
    let language = engine
        .RecognizerLanguage()
        .and_then(|language| language.LanguageTag())
        .map(|tag| tag.to_string())
        .unwrap_or_default();
    let writer = DataWriter::new()?;
    writer.WriteBytes(&picture.points)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        picture.width,
        picture.height,
        BitmapAlphaMode::Ignore,
    )?;
    let found = engine.RecognizeAsync(&bitmap)?.join()?;
    let by = f64::from(picture.scale);
    let mut words = Vec::new();
    for line in found.Lines()? {
        for word in line.Words()? {
            let at = word.BoundingRect()?;
            words.push(TextLine {
                text: word.Text()?.to_string(),
                frame: Frame {
                    x: f64::from(picture.place.left) + f64::from(at.X) / by,
                    y: f64::from(picture.place.top) + f64::from(at.Y) / by,
                    width: f64::from(at.Width) / by,
                    height: f64::from(at.Height) / by,
                },
            });
        }
    }
    if std::env::var_os("GLB_READER_TRACE").is_some() {
        eprintln!(
            "picture {}x{} at {},{}: {} words in {language}",
            picture.width,
            picture.height,
            picture.place.left,
            picture.place.top,
            words.len()
        );
    }
    Ok((words, language))
}

/// The text recognition of Windows, as a recognizer of pictures.
pub struct System {
    engine: OcrEngine,
    language: String,
}

impl System {
    /// The languages are those set up in Windows; see [`engine`] for which one is taken.
    pub fn new(_languages: &str) -> Result<Self> {
        let engine = engine()?;
        let language = engine
            .RecognizerLanguage()
            .and_then(|language| language.LanguageTag())
            .map(|tag| tag.to_string())
            .unwrap_or_default();
        Ok(Self { engine, language })
    }

    /// The words (`apart`) or the lines of a PNG picture, with their places in its points.
    fn read(&self, png: &[u8], apart: bool) -> Result<Vec<TextLine>> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info()?;
        let mut plain = vec![
            0;
            reader
                .output_buffer_size()
                .context("the picture is too large")?
        ];
        let info = reader.next_frame(&mut plain)?;
        let step = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => bail!("a picture of this kind is not read"),
        };
        let mut points = Vec::with_capacity(info.width as usize * info.height as usize * 4);
        for point in plain[..info.buffer_size()].chunks_exact(step) {
            points.extend([point[2], point[1], point[0], 255]);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&points)?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            info.width as i32,
            info.height as i32,
            BitmapAlphaMode::Ignore,
        )?;
        let found = self.engine.RecognizeAsync(&bitmap)?.join()?;
        let mut texts = Vec::new();
        for line in found.Lines()? {
            let mut whole: Option<TextLine> = None;
            for word in line.Words()? {
                let at = word.BoundingRect()?;
                let word = TextLine {
                    text: word.Text()?.to_string(),
                    frame: Frame {
                        x: f64::from(at.X),
                        y: f64::from(at.Y),
                        width: f64::from(at.Width),
                        height: f64::from(at.Height),
                    },
                };
                if apart {
                    texts.push(word);
                    continue;
                }
                match &mut whole {
                    None => whole = Some(word),
                    Some(whole) => {
                        crate::ocr::join(&mut whole.text, &word.text);
                        let right = (whole.frame.x + whole.frame.width)
                            .max(word.frame.x + word.frame.width);
                        let bottom = whole.frame.bottom().max(word.frame.bottom());
                        whole.frame.x = whole.frame.x.min(word.frame.x);
                        whole.frame.y = whole.frame.y.min(word.frame.y);
                        whole.frame.width = right - whole.frame.x;
                        whole.frame.height = bottom - whole.frame.y;
                    }
                }
            }
            texts.extend(whole);
        }
        Ok(texts)
    }
}

impl crate::ocr::Recognizer for System {
    fn lines(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        self.read(png, false)
    }

    fn words(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        self.read(png, true)
    }

    fn describe(&self) -> String {
        format!("Windows ({})", self.language)
    }
}
