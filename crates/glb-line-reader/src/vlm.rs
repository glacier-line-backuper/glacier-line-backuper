//! Text recognition by a vision model that runs on a machine of the user's own.
//!
//! The model is not part of the reader: it is served by a program that speaks the chat
//! protocol many of them share (`POST /v1/chat/completions` with a picture in the message),
//! llama.cpp's server for one, and the reader is told its address. Nothing is sent anywhere
//! else, and only plain `http://` is spoken: the server is meant to be on this machine or
//! reached through a tunnel.
//!
//! Such a model tells what a picture says, not where on it. And it reads a small picture far
//! better than a whole screen, which it sees shrunk. So where the places are known from
//! elsewhere (`--method hybrid`: the app tells them), each element of text is cut out of the
//! picture and read for itself. A whole picture is read in bands, and the places of its lines
//! are then only rough.

use crate::ocr::{Recognizer, TextLine, join};
use crate::ui::Frame;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// What a model made for reading text is asked. Others can be told what to do with the
/// environment variable `GLB_VLM_PROMPT`.
const PROMPT: &str = "OCR:";
/// Room left around an element when it is cut out, in pixels.
const MARGIN: u32 = 6;
/// How many questions are put to the server at a time.
const AT_ONCE: usize = 4;

pub struct VisionModel {
    /// `host:port`, and the path the requests go to.
    server: String,
    path: String,
    prompt: String,
    /// What was read before, by what the picture looked like: lists show the same rows look
    /// after look.
    read: HashMap<u64, String>,
}

/// How long it is waited before a question that was not answered is asked again.
const AGAIN_AFTER: [Duration; 3] = [
    Duration::from_millis(300),
    Duration::from_secs(2),
    Duration::from_secs(5),
];

/// A question that took longer than this to fail is not asked again.
const PATIENCE: Duration = Duration::from_secs(60);

/// The server does not want the question: asked again it would say the same.
#[derive(Debug)]
struct Refused(u16);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the vision model answered with an error ({})", self.0)
    }
}

impl std::error::Error for Refused {}

impl VisionModel {
    /// `address` as `http://host:port`, with a path if the server wants another one.
    pub fn new(address: &str) -> Result<Self> {
        let rest = address
            .strip_prefix("http://")
            .context("the address of a vision model begins with http://")?;
        let (server, path) = match rest.split_once('/') {
            Some((server, path)) if !path.is_empty() => (server, format!("/{path}")),
            Some((server, _)) => (server, "/v1/chat/completions".to_string()),
            None => (rest, "/v1/chat/completions".to_string()),
        };
        if server.is_empty() {
            bail!("no server in the address of the vision model");
        }
        let server = if server.contains(':') {
            server.to_string()
        } else {
            format!("{server}:80")
        };
        Ok(Self {
            server,
            path,
            prompt: std::env::var("GLB_VLM_PROMPT").unwrap_or_else(|_| PROMPT.to_string()),
            read: HashMap::new(),
        })
    }

    /// What the model reads in one PNG picture. A chat is thousands of questions long: one that
    /// is not answered, for the server is busy or was started again, is asked again.
    fn ask(&self, png: &[u8]) -> Result<String> {
        let mut waits = AGAIN_AFTER.iter();
        loop {
            let began = std::time::Instant::now();
            let error = match self.ask_once(png) {
                Err(error) if !error.is::<Refused>() && began.elapsed() < PATIENCE => error,
                said => return said,
            };
            let Some(wait) = waits.next() else {
                return Err(error);
            };
            std::thread::sleep(*wait);
        }
    }

    fn ask_once(&self, png: &[u8]) -> Result<String> {
        let body = serde_json::json!({
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": self.prompt},
                {"type": "image_url",
                 "image_url": {"url": format!("data:image/png;base64,{}", base64(png))}},
            ]}],
            "temperature": 0,
            "max_tokens": 2000,
        })
        .to_string();
        let mut stream = TcpStream::connect(&self.server)
            .with_context(|| format!("no vision model answers at {}", self.server))?;
        stream.set_read_timeout(Some(Duration::from_secs(180)))?;
        write!(
            stream,
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.path,
            self.server,
            body.len()
        )?;
        stream.write_all(body.as_bytes())?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer)?;
        let (status, body) = answer_of(&answer)?;
        if (400..500).contains(&status) {
            return Err(Refused(status).into());
        }
        if status != 200 {
            bail!("the vision model answered with an error ({status})");
        }
        let answer: serde_json::Value =
            serde_json::from_slice(&body).context("the vision model did not answer in JSON")?;
        Ok(answer["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    /// What the model reads in each of the parts (left, top, width, height) of a picture.
    /// Parts that look like one read before are not asked for again, and the others are
    /// asked for several at a time: such servers answer more than one question at once.
    fn read_parts(
        &mut self,
        picture: &Picture,
        parts: &[(u32, u32, u32, u32)],
    ) -> Result<Vec<String>> {
        let mut keys = Vec::with_capacity(parts.len());
        let mut wanted: Vec<(u64, Vec<u8>)> = Vec::new();
        for part in parts {
            let (pixels, width, height) = picture.cut(*part);
            if width < 4 || height < 4 {
                keys.push(None);
                continue;
            }
            let key = mark(&pixels, width);
            if !self.read.contains_key(&key) && !wanted.iter().any(|(other, _)| *other == key) {
                wanted.push((key, encode(&pixels, width, height)?));
            }
            keys.push(Some(key));
        }
        // More at once where each question is slow to arrive (a service far away).
        let at_once = std::env::var("GLB_READER_OCR_AT_ONCE")
            .ok()
            .and_then(|number| number.trim().parse::<usize>().ok())
            .map_or(AT_ONCE, |number| number.clamp(1, 32));
        for group in wanted.chunks(at_once) {
            let this = &*self;
            let said: Vec<Result<String>> = std::thread::scope(|scope| {
                let asked: Vec<_> = group
                    .iter()
                    .map(|(_, png)| scope.spawn(move || this.ask(png)))
                    .collect();
                asked
                    .into_iter()
                    .map(|one| {
                        one.join()
                            .unwrap_or_else(|_| bail!("a question to the vision model broke off"))
                    })
                    .collect()
            });
            for ((key, _), said) in group.iter().zip(said) {
                self.read.insert(*key, one_text(&said?));
            }
        }
        Ok(keys
            .into_iter()
            .map(|key| {
                key.and_then(|key| self.read.get(&key).cloned())
                    .unwrap_or_default()
            })
            .collect())
    }

    /// What the model reads at each place of a picture, with `room` pixels left around it.
    fn texts_with_room(&mut self, png: &[u8], frames: &[Frame], room: u32) -> Result<Vec<String>> {
        if frames.is_empty() {
            return Ok(Vec::new());
        }
        self.texts_on(&Picture::decode(png)?, frames, room)
    }

    fn texts_on(&mut self, picture: &Picture, frames: &[Frame], room: u32) -> Result<Vec<String>> {
        if frames.is_empty() {
            return Ok(Vec::new());
        }
        let mut parts = Vec::with_capacity(frames.len());
        for frame in frames {
            let left = (frame.x.max(0.0) as u32).saturating_sub(room);
            let top = (frame.y.max(0.0) as u32).saturating_sub(room);
            let right = ((frame.x + frame.width).max(0.0) as u32 + room).min(picture.width);
            let bottom = (frame.bottom().max(0.0) as u32 + room).min(picture.height);
            if right <= left || bottom <= top || frame.width < 2.0 || frame.height < 2.0 {
                parts.push((0, 0, 0, 0));
                continue;
            }
            parts.push((left, top, right - left, bottom - top));
        }
        self.read_parts(picture, &parts)
    }
}

impl Recognizer for VisionModel {
    fn lines(&mut self, png: &[u8]) -> Result<Vec<TextLine>> {
        let picture = Picture::decode(png)?;
        // Three bands that overlap by a fifth: what the model reads best, as measured.
        const BANDS: u32 = 3;
        let high = (f64::from(picture.height) / (f64::from(BANDS) * 0.8 + 0.2)).ceil() as u32;
        let mut lines: Vec<TextLine> = Vec::new();
        for band in 0..BANDS {
            let top = (f64::from(band * high) * 0.8) as u32;
            let part = (0, top, picture.width, high.min(picture.height - top));
            let (pixels, width, height) = picture.cut(part);
            let said = self.ask(&encode(&pixels, width, height)?)?;
            let said: Vec<&str> = said
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            let each = f64::from(height) / said.len().max(1) as f64;
            for (at, text) in said.into_iter().enumerate() {
                // A line the band before has read already, in the part they share.
                if lines.iter().rev().take(12).any(|known| known.text == text) {
                    continue;
                }
                lines.push(TextLine {
                    text: text.to_string(),
                    frame: Frame {
                        x: 0.0,
                        y: f64::from(top) + each * at as f64,
                        width: f64::from(width),
                        height: each,
                    },
                });
            }
        }
        Ok(lines)
    }

    fn texts_at(&mut self, png: &[u8], frames: &[Frame]) -> Result<Option<Vec<String>>> {
        self.texts_with_room(png, frames, MARGIN).map(Some)
    }

    fn texts_in(&mut self, png: &[u8], frames: &[Frame]) -> Result<Option<Vec<String>>> {
        self.texts_with_room(png, frames, 0).map(Some)
    }

    fn texts_of(
        &mut self,
        picture: &Picture,
        frames: &[Frame],
        room: u32,
    ) -> Result<Option<Vec<String>>> {
        self.texts_on(picture, frames, room).map(Some)
    }

    fn describe(&self) -> String {
        format!("a vision model at {}", self.server)
    }
}

/// What the model said of one element, as one text: the lines it saw are the lines of the
/// screen, not those of the writer.
fn one_text(said: &str) -> String {
    let mut text = String::new();
    for line in said.lines().map(str::trim).filter(|line| !line.is_empty()) {
        join(&mut text, line);
    }
    text
}

/// The status and the body of an answer in HTTP.
fn answer_of(answer: &[u8]) -> Result<(u16, Vec<u8>)> {
    let end = answer
        .windows(4)
        .position(|at| at == b"\r\n\r\n")
        .context("the vision model's answer was cut off")?;
    let head = String::from_utf8_lossy(&answer[..end]).to_lowercase();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .context("the vision model's answer has no status")?;
    let body = &answer[end + 4..];
    if !head.contains("transfer-encoding: chunked") {
        return Ok((status, body.to_vec()));
    }
    // In pieces, each after a line with its length in hexadecimal.
    let mut whole = Vec::new();
    let mut rest = body;
    while let Some(line) = rest.windows(2).position(|at| at == b"\r\n") {
        let size = usize::from_str_radix(
            String::from_utf8_lossy(&rest[..line])
                .split(';')
                .next()
                .unwrap_or("")
                .trim(),
            16,
        )
        .unwrap_or(0);
        let from = line + 2;
        if size == 0 || rest.len() < from + size {
            break;
        }
        whole.extend_from_slice(&rest[from..from + size]);
        rest = rest.get(from + size + 2..).unwrap_or(&[]);
    }
    Ok((status, whole))
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let n = u32::from(group[0]) << 16
            | u32::from(*group.get(1).unwrap_or(&0)) << 8
            | u32::from(*group.get(2).unwrap_or(&0));
        for (at, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if at <= group.len() {
                text.push(LETTERS[(n >> shift & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// A picture as rows of red, green and blue.
#[derive(Clone)]
pub struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u8>,
}

impl Picture {
    /// Red, green and blue of one dot, which has to be in the picture.
    #[cfg(target_os = "macos")]
    pub(crate) fn dot(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y as usize * self.width as usize + x as usize) * 3;
        [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2]]
    }

    pub fn decode(png: &[u8]) -> Result<Self> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().context("that is no PNG picture")?;
        let size = reader
            .output_buffer_size()
            .context("the picture is too large")?;
        let mut raw = vec![0; size];
        let info = reader.next_frame(&mut raw)?;
        let channels = info.color_type.samples();
        let mut pixels = Vec::with_capacity((info.width * info.height * 3) as usize);
        for pixel in raw[..info.buffer_size()].chunks_exact(channels) {
            match channels {
                1 | 2 => pixels.extend_from_slice(&[pixel[0]; 3]),
                _ => pixels.extend_from_slice(&pixel[..3]),
            }
        }
        Ok(Self {
            width: info.width,
            height: info.height,
            pixels,
        })
    }

    /// A part of the picture (left, top, width, height), kept inside it.
    pub(crate) fn cut(
        &self,
        (left, top, width, height): (u32, u32, u32, u32),
    ) -> (Vec<u8>, u32, u32) {
        let left = left.min(self.width);
        let top = top.min(self.height);
        let width = width.min(self.width - left);
        let height = height.min(self.height - top);
        let mut part = Vec::with_capacity((width * height * 3) as usize);
        for row in top..top + height {
            let from = ((row * self.width + left) * 3) as usize;
            part.extend_from_slice(&self.pixels[from..from + (width * 3) as usize]);
        }
        (part, width, height)
    }
}

pub(crate) fn encode(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(png)
}

/// A number that pictures which look the same share.
fn mark(pixels: &[u8], width: u32) -> u64 {
    let mut mark = 0xcbf2_9ce4_8422_2325u64 ^ u64::from(width);
    for byte in pixels {
        mark = (mark ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    }
    mark
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_become_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// A server that gives the answers one after another, one to a connection.
    fn server(answers: Vec<&'static str>) -> (VisionModel, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let serving = std::thread::spawn(move || {
            let count = answers.len();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = Vec::new();
                let mut some = [0; 4096];
                while !asked.ends_with(b"}") {
                    match stream.read(&mut some).unwrap() {
                        0 => break,
                        n => asked.extend_from_slice(&some[..n]),
                    }
                }
                stream.write_all(answer.as_bytes()).unwrap();
            }
            count
        });
        (VisionModel::new(&address).unwrap(), serving)
    }

    #[test]
    fn a_question_that_was_not_answered_is_asked_again() {
        let right = "HTTP/1.1 200 OK\r\n\r\n{\"choices\":[{\"message\":{\"content\":\"hi\"}}]}";
        let (model, serving) = server(vec!["", "HTTP/1.1 502 Bad Gateway\r\n\r\nno", right]);
        assert_eq!(model.ask(b"a picture").unwrap(), "hi");
        serving.join().unwrap();
        // What the server does not want is not asked twice.
        let (model, serving) = server(vec!["HTTP/1.1 400 Bad Request\r\n\r\nno"]);
        assert!(
            model
                .ask(b"a picture")
                .unwrap_err()
                .to_string()
                .contains("400")
        );
        serving.join().unwrap();
    }

    #[test]
    fn an_answer_is_taken_apart_whole_or_in_pieces() {
        let whole = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(answer_of(whole).unwrap(), (200, b"{}".to_vec()));
        let pieces =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n{\r\n1\r\n}\r\n0\r\n\r\n";
        assert_eq!(answer_of(pieces).unwrap(), (200, b"{}".to_vec()));
        let refused = b"HTTP/1.1 500 Internal Server Error\r\n\r\nno";
        assert_eq!(answer_of(refused).unwrap().0, 500);
    }

    #[test]
    fn a_part_is_cut_out_of_a_picture_and_written_again() {
        // Four by two, each pixel its own number.
        let pixels: Vec<u8> = (0..8u8).flat_map(|n| [n, n, n]).collect();
        let picture = Picture {
            width: 4,
            height: 2,
            pixels,
        };
        let (part, width, height) = picture.cut((1, 0, 2, 2));
        assert_eq!((width, height), (2, 2));
        assert_eq!(part, [1, 1, 1, 2, 2, 2, 5, 5, 5, 6, 6, 6]);
        // Asked for more than there is: what is there.
        assert_eq!(picture.cut((3, 1, 9, 9)).1, 1);
        let again = Picture::decode(&encode(&part, 2, 2).unwrap()).unwrap();
        assert_eq!(again.pixels, part);
    }

    #[test]
    fn the_lines_of_the_screen_become_one_text() {
        assert_eq!(one_text("今天\n下雨\n"), "今天下雨");
        assert_eq!(one_text("see you\ntomorrow"), "see you tomorrow");
    }

    #[test]
    fn an_address_names_the_server_and_the_path() {
        let model = VisionModel::new("http://127.0.0.1:8095").unwrap();
        assert_eq!(
            (model.server.as_str(), model.path.as_str()),
            ("127.0.0.1:8095", "/v1/chat/completions")
        );
        assert_eq!(VisionModel::new("http://box/api").unwrap().path, "/api");
        assert!(VisionModel::new("https://elsewhere").is_err());
    }
}
