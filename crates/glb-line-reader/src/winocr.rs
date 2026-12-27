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
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, HALFTONE, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode,
    StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// Also what the window draws with the graphics card, which the plain way leaves black.
const WHOLE_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// The picture of a window: where it is on the screen, how large, and its points as blue,
/// green, red and one byte to spare, row by row from the top.
struct Picture {
    place: RECT,
    width: i32,
    height: i32,
    /// How many points of the picture one point of the window became: the writing of a window
    /// is small, and enlarged it is recognized far better.
    scale: i32,
    points: Vec<u8>,
}

/// How much the picture is enlarged before it is read; `GLB_OCR_SCALE` sets another (1 to 4).
fn scale() -> i32 {
    std::env::var("GLB_OCR_SCALE")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(2)
        .clamp(1, 4)
}

fn picture_of(window: HWND) -> Result<Picture> {
    let scale = scale();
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
