//! What the reader shows over LINE's window while it reads: one and the same on Windows and on a
//! Mac. Here are its words, its colours and where each part of it goes; `cover.rs` and
//! `macpanel.rs` only draw it.
//!
//! It is a cover over the whole window, which takes the clicks, or, where the user wants to
//! watch, a small bar at the window's top right edge. The reading goes on under both.

use crate::control::Control;

/// The words, in the language the system is shown in.
pub struct Words {
    pub running: &'static str,
    pub hint: &'static str,
    pub pause: &'static str,
    /// A pause is wanted; the chat being read is finished first.
    pub pausing: &'static str,
    /// The run was told to end.
    pub stopping: &'static str,
    pub hide: &'static str,
    pub show: &'static str,
    /// On the bar, where nothing keeps clicks off LINE.
    pub careful: &'static str,
    pub paused: &'static str,
    pub resume: &'static str,
    /// Before the first message is read.
    ready: &'static str,
    read: fn(&str) -> String,
    chats: fn(&str) -> String,
    back_to: fn(&str) -> String,
    time: &'static str,
}

const ZH: Words = Words {
    running: "備份進行中",
    hint: "Glacier Line Backuper 正在備份聊天記錄，這段時間請不要操作 LINE。\n按「暫停」後就可以照常使用。",
    pause: "暫停",
    pausing: "正在暫停，等這個聊天備份完…",
    stopping: "正在停止，已讀到的內容會保留…",
    hide: "隱藏遮罩",
    show: "顯示遮罩",
    careful: "備份進行中，請不要操作 LINE",
    paused: "備份已暫停",
    resume: "繼續",
    ready: "正在準備…",
    read: |n| format!("已讀 {n} 則訊息"),
    chats: |n| format!("已讀 {n} 個聊天"),
    back_to: |day| format!("讀到 {day}"),
    time: "經過時間",
};
const EN: Words = Words {
    running: "Backup in progress",
    hint: "Glacier Line Backuper is backing up your chats. Please leave LINE alone meanwhile.\nPress Pause to use LINE as usual.",
    pause: "Pause",
    pausing: "Pausing after this chat…",
    stopping: "Stopping. What was read will be kept…",
    hide: "Hide cover",
    show: "Show cover",
    careful: "Backing up. Please do not use LINE",
    paused: "Backup paused",
    resume: "Continue",
    ready: "Getting ready…",
    read: |n| format!("{n} messages read"),
    chats: |n| format!("{n} chats read"),
    back_to: |day| format!("Back to {day}"),
    time: "Time",
};
const JA: Words = Words {
    running: "バックアップ中",
    hint: "Glacier Line Backuper がトーク履歴をバックアップしています。その間 LINE を操作しないでください。\n「一時停止」を押すと通常どおり使えます。",
    pause: "一時停止",
    pausing: "このトークの後で一時停止します…",
    stopping: "停止しています。読み取った分は保存されます…",
    hide: "カバーを隠す",
    show: "カバーを表示",
    careful: "バックアップ中です。LINE を操作しないでください",
    paused: "バックアップを一時停止中",
    resume: "再開",
    ready: "準備しています…",
    read: |n| format!("メッセージ {n} 件"),
    chats: |n| format!("トーク {n} 件"),
    back_to: |day| format!("{day} まで"),
    time: "経過時間",
};
const TH: Words = Words {
    running: "กำลังสำรองข้อมูล",
    hint: "Glacier Line Backuper กำลังสำรองแชท โปรดอย่าใช้งาน LINE ในระหว่างนี้\nกด “หยุดชั่วคราว” เพื่อใช้งานตามปกติ",
    pause: "หยุดชั่วคราว",
    pausing: "จะหยุดหลังแชทนี้…",
    stopping: "กำลังหยุด ส่วนที่อ่านแล้วจะถูกเก็บไว้…",
    hide: "ซ่อนหน้าบัง",
    show: "แสดงหน้าบัง",
    careful: "กำลังสำรองข้อมูล โปรดอย่าใช้งาน LINE",
    paused: "หยุดสำรองข้อมูลชั่วคราว",
    resume: "ทำต่อ",
    ready: "กำลังเตรียม…",
    read: |n| format!("อ่านแล้ว {n} ข้อความ"),
    chats: |n| format!("อ่านแล้ว {n} แชท"),
    back_to: |day| format!("ถึงวันที่ {day}"),
    time: "เวลา",
};

/// The words for a language as systems name it: `zh-Hant-TW`, `ja`, `en-US`.
pub fn words(language: &str) -> &'static Words {
    match language.split(['-', '_']).next().unwrap_or_default() {
        "zh" => &ZH,
        "ja" => &JA,
        "th" => &TH,
        _ => &EN,
    }
}

// The colours of the logo and the site, as 0xRRGGBB.
pub const CREAM: u32 = 0x00f7_f2ee;
pub const TERRA: u32 = 0x00b8_6248;
pub const INK: u32 = 0x002a_211d;
pub const SOFT: u32 = 0x006f_625b;
pub const LINE: u32 = 0x00e6_dbd3;
pub const PAPER: u32 = 0x00ff_fdfb;

/// What there is to show; drawn again when it changes.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Shown {
    pub hidden: bool,
    pub parked: bool,
    pub pausing: bool,
    pub stopping: bool,
    done: usize,
    total: usize,
    messages: usize,
    oldest: Option<chrono::NaiveDate>,
    seconds: u64,
}

impl Shown {
    pub fn of(control: &Control) -> Self {
        let (done, total) = control.progress();
        let (messages, oldest) = control.read();
        Self {
            hidden: control.cover_hidden(),
            parked: control.parked(),
            pausing: control.pause_wanted(),
            stopping: control.stopping(),
            done,
            total,
            messages,
            oldest,
            seconds: control.elapsed().as_secs(),
        }
    }

    /// Whether it is the small bar, not the cover.
    pub fn is_bar(&self) -> bool {
        self.hidden || self.parked
    }

    fn count(&self, words: &Words) -> String {
        if self.total > 0 {
            (words.chats)(&format!("{} / {}", grouped(self.done), grouped(self.total)))
        } else if self.messages == 0 {
            words.ready.to_string()
        } else {
            (words.read)(&grouped(self.messages))
        }
    }

    /// What was asked for and is waited for.
    fn waiting(&self, words: &Words) -> Option<&'static str> {
        if self.stopping {
            Some(words.stopping)
        } else {
            self.pausing.then_some(words.pausing)
        }
    }

    fn day(&self, words: &Words) -> Option<String> {
        self.oldest
            .map(|day| (words.back_to)(&day.format("%Y-%m-%d").to_string()))
    }
}

pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    }
}

/// A place inside the cover, from its top left corner, in units of a screen at 100 %.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn holds(&self, x: f64, y: f64) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Pause,
    Hide,
    Show,
    Resume,
}

/// One part of the picture; they are drawn in their order.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// A field with round corners, and a thin edge of another colour where there is one.
    Field {
        area: Area,
        radius: f64,
        colour: u32,
        edge: Option<u32>,
    },
    Text {
        area: Area,
        text: String,
        size: f64,
        bold: bool,
        colour: u32,
        /// In the middle, not at the left.
        middle: bool,
    },
}

/// The cover as it is to be drawn, and where its buttons are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub parts: Vec<Part>,
    pub buttons: Vec<(Button, Area)>,
}

pub const BAR_HEIGHT: f64 = 56.0;
const BAR_WIDTH: f64 = 560.0;
const EDGE: f64 = 8.0;

/// Where the cover or the bar is, in a window of this size whose uppermost part, `top` high,
/// is left free.
pub fn area(shown: &Shown, width: f64, height: f64, top: f64) -> Area {
    if shown.is_bar() {
        let wide = BAR_WIDTH.min((width - 2.0 * EDGE).max(0.0));
        Area::new(width - wide - EDGE, top + EDGE, wide, BAR_HEIGHT)
    } else {
        Area::new(0.0, top, width, (height - top).max(0.0))
    }
}

impl Picture {
    fn text(&mut self, area: Area, text: &str, (size, bold, colour): (f64, bool, u32), mid: bool) {
        if !text.is_empty() {
            self.parts.push(Part::Text {
                area,
                text: text.to_string(),
                size,
                bold,
                colour,
                middle: mid,
            });
        }
    }

    fn button(&mut self, button: Button, area: Area, label: &str, size: f64) {
        let main = matches!(button, Button::Pause | Button::Resume);
        self.parts.push(Part::Field {
            area,
            radius: area.height / 2.0,
            colour: if main { TERRA } else { PAPER },
            edge: (!main).then_some(LINE),
        });
        let line = size * 1.5;
        let inner = Area::new(
            area.x,
            area.y + (area.height - line) / 2.0,
            area.width,
            line,
        );
        self.text(
            inner,
            label,
            (size, true, if main { PAPER } else { INK }),
            true,
        );
        self.buttons.push((button, area));
    }

    /// Lay the cover out in a space of this size.
    pub fn of(shown: &Shown, words: &Words, width: f64, height: f64) -> Self {
        if shown.is_bar() {
            Self::bar(shown, words, width, height)
        } else {
            Self::cover(shown, words, width, height)
        }
    }

    fn cover(shown: &Shown, words: &Words, width: f64, height: f64) -> Self {
        let mut out = Self::default();
        let middle = height / 2.0;
        let row =
            |from: f64, high: f64| Area::new(16.0, middle + from, (width - 32.0).max(0.0), high);
        out.parts.push(Part::Field {
            area: Area::new(width / 2.0 - 24.0, middle - 148.0, 48.0, 5.0),
            radius: 2.5,
            colour: TERRA,
            edge: None,
        });
        out.text(row(-130.0, 44.0), words.running, (29.0, true, INK), true);
        out.text(
            row(-76.0, 30.0),
            &shown.count(words),
            (19.0, true, TERRA),
            true,
        );
        let time = format!("{} {}", words.time, clock(shown.seconds));
        let second = match shown.day(words) {
            Some(day) => format!("{day}　{time}"),
            None => time,
        };
        out.text(row(-42.0, 24.0), &second, (15.0, false, INK), true);
        out.text(row(2.0, 46.0), words.hint, (14.0, false, SOFT), true);
        if let Some(waiting) = shown.waiting(words) {
            out.text(row(78.0, 26.0), waiting, (16.0, true, INK), true);
        } else {
            let (wide, high, gap) = (136.0, 42.0, 14.0);
            let left = width / 2.0 - wide - gap / 2.0;
            let y = middle + 70.0;
            out.button(
                Button::Pause,
                Area::new(left, y, wide, high),
                words.pause,
                16.0,
            );
            let right = Area::new(left + wide + gap, y, wide, high);
            out.button(Button::Hide, right, words.hide, 16.0);
        }
        out
    }

    fn bar(shown: &Shown, words: &Words, width: f64, height: f64) -> Self {
        let mut out = Self::default();
        out.parts.push(Part::Field {
            area: Area::new(0.0, 0.0, width, height),
            radius: 0.0,
            colour: CREAM,
            edge: Some(TERRA),
        });
        let mut right = width - 10.0;
        let mut button = |out: &mut Self, which: Button, wide: f64, label: &str| {
            right -= wide;
            let area = Area::new(right, (height - 32.0) / 2.0, wide, 32.0);
            out.button(which, area, label, 13.0);
            right -= 8.0;
        };
        if shown.parked {
            button(&mut out, Button::Resume, 92.0, words.resume);
        } else {
            button(&mut out, Button::Show, 104.0, words.show);
            if shown.waiting(words).is_none() {
                button(&mut out, Button::Pause, 92.0, words.pause);
            }
        }
        let row = |y: f64, high: f64| Area::new(14.0, y, (right - 14.0).max(0.0), high);
        let (first, second) = if shown.parked {
            (words.paused.to_string(), shown.count(words))
        } else {
            let mut first = shown.count(words);
            if let Some(day) = shown.day(words) {
                first = format!("{first} · {day}");
            }
            (
                format!("{first} · {}", clock(shown.seconds)),
                shown.waiting(words).unwrap_or(words.careful).to_string(),
            )
        };
        out.text(row(8.0, 20.0), &first, (13.0, true, INK), false);
        out.text(row(29.0, 19.0), &second, (12.0, false, TERRA), false);
        out
    }

    pub fn at(&self, x: f64, y: f64) -> Option<Button> {
        let found = self.buttons.iter().find(|(_, area)| area.holds(x, y));
        found.map(|(button, _)| *button)
    }
}

/// Do what a button of the cover is for.
pub fn press(button: Button, control: &Control) {
    match button {
        Button::Pause => control.want_pause(true),
        Button::Hide => control.hide_cover(true),
        Button::Show => control.hide_cover(false),
        Button::Resume => control.want_pause(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(picture: &Picture) -> String {
        let texts = picture.parts.iter().filter_map(|part| match part {
            Part::Text { text, .. } => Some(text.as_str()),
            Part::Field { .. } => None,
        });
        texts.collect::<Vec<_>>().join("|")
    }

    fn middle(picture: &Picture, wanted: Button) -> (f64, f64) {
        let (_, area) = picture.buttons.iter().find(|b| b.0 == wanted).unwrap();
        (area.x + area.width / 2.0, area.y + area.height / 2.0)
    }

    #[test]
    fn the_cover_tells_how_far_the_reading_is() {
        let control = Control::default();
        let text = all(&Picture::of(&Shown::of(&control), &ZH, 800.0, 600.0));
        assert!(text.contains("正在準備") && !text.contains("0 則"));
        control.set_read(1234, chrono::NaiveDate::from_ymd_opt(2026, 1, 31));
        let shown = Shown::of(&control);
        let text = all(&Picture::of(&shown, words("zh-Hant-TW"), 800.0, 600.0));
        for part in [
            "備份進行中",
            "已讀 1,234 則訊息",
            "讀到 2026-01-31",
            "0:00",
            "暫停",
            "隱藏遮罩",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert_eq!(clock(3 * 3600 + 62), "3:01:02");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn hiding_leaves_a_bar_at_the_right_and_the_reading_goes_on() {
        let control = Control::default();
        let shown = Shown::of(&control);
        assert_eq!(
            area(&shown, 800.0, 600.0, 30.0),
            Area::new(0.0, 30.0, 800.0, 570.0)
        );
        let cover = Picture::of(&shown, &ZH, 800.0, 570.0);
        let (x, y) = middle(&cover, Button::Hide);
        press(cover.at(x, y).unwrap(), &control);
        assert!(control.cover_hidden() && !control.pause_wanted() && !control.stopping());

        let shown = Shown::of(&control);
        let place = area(&shown, 800.0, 600.0, 30.0);
        assert_eq!((place.x + place.width, place.y), (792.0, 38.0));
        let bar = Picture::of(&shown, &ZH, place.width, place.height);
        assert!(all(&bar).contains("請不要操作 LINE"));
        let (x, y) = middle(&bar, Button::Show);
        press(bar.at(x, y).unwrap(), &control);
        assert!(!control.cover_hidden());
        let (x, y) = middle(&bar, Button::Pause);
        press(bar.at(x, y).unwrap(), &control);
        assert!(control.pause_wanted() && !control.stopping());
        // Asked for once is enough: there is no button for it any more.
        let bar = Picture::of(&Shown::of(&control), &ZH, place.width, place.height);
        assert!(
            bar.buttons
                .iter()
                .all(|(button, _)| *button != Button::Pause)
        );
    }

    #[test]
    fn a_press_beside_the_buttons_does_nothing() {
        let cover = Picture::of(&Shown::default(), &EN, 800.0, 570.0);
        assert_eq!(cover.at(3.0, 3.0), None);
    }
}
