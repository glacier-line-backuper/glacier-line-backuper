//! Several readings of one message.
//!
//! A message can reach a backup more than one way: LINE's own text export, what LINE tells of
//! its window, the text recognized in pictures of the screen, LINE's own files. Each way is a
//! *reading*. The message itself holds what the readings together make of it; each reading
//! keeps only what it says differently, so that nothing a source said is lost and a message
//! all sources agree on costs next to nothing.

use crate::{MessageRecord, MessageSource, MessageType, Sender, strip_file_size_suffix};
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

/// The `id` of the sender of a message whose source did not tell who wrote it.
pub const UNKNOWN_SENDER_ID: &str = "unknown";
/// Names a source uses for the signed-in user where it does not know the name.
pub const OWN_PLACEHOLDERS: [&str; 2] = ["本人", "我"];

/// How a message was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadingMethod {
    /// The text file LINE itself writes of a chat.
    TxtExport,
    /// What LINE tells of its window, as a screen reader hears it.
    UiTree,
    /// Text recognized in pictures of the screen.
    Recognition,
    /// LINE's own files on the device.
    LineFiles,
    /// LINE's extension for Chrome.
    ChromeExt,
    /// The webhook of an official account.
    Bot,
    /// A way a later version of this program knows.
    #[serde(other)]
    Other,
}

impl ReadingMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TxtExport => "txt-export",
            Self::UiTree => "ui-tree",
            Self::Recognition => "recognition",
            Self::LineFiles => "line-files",
            Self::ChromeExt => "chrome-ext",
            Self::Bot => "bot",
            Self::Other => "other",
        }
    }

    /// Which source is believed where two say different things. LINE's own export is the
    /// yardstick for text; recognition misreads.
    fn trust(self) -> u8 {
        match self {
            Self::TxtExport => 6,
            Self::LineFiles => 5,
            Self::ChromeExt | Self::Bot => 4,
            Self::UiTree => 3,
            Self::Other => 2,
            Self::Recognition => 1,
        }
    }
}

/// The kind of device LINE ran on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadingPlatform {
    Windows,
    Macos,
    Android,
    Ios,
    #[serde(other)]
    Other,
}

impl ReadingPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Android => "android",
            Self::Ios => "ios",
            Self::Other => "other",
        }
    }

    /// The computer this program runs on.
    pub fn this_computer() -> Option<Self> {
        match std::env::consts::OS {
            "windows" => Some(Self::Windows),
            "macos" => Some(Self::Macos),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReadingSource {
    pub method: ReadingMethod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<ReadingPlatform>,
}

impl From<ReadingMethod> for ReadingSource {
    fn from(method: ReadingMethod) -> Self {
        Self {
            method,
            platform: None,
        }
    }
}

impl ReadingSource {
    /// Of two devices read the same way, the one that tells more: LINE on a phone names the
    /// small pictures in a text, LINE for Windows says that there are some, LINE on a Mac
    /// shows a mark.
    fn certainty_of_device(self) -> u8 {
        match self.platform {
            Some(ReadingPlatform::Android) => 4,
            Some(ReadingPlatform::Ios) => 3,
            Some(ReadingPlatform::Windows) => 2,
            Some(ReadingPlatform::Macos) => 1,
            _ => 0,
        }
    }
}

/// What a source did not tell. The message then holds a guess in its place, or what another
/// source told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Untold {
    Time,
    Sender,
    /// The kind of something that is not text: a photo, a sticker or a file.
    Kind,
    #[serde(other)]
    Other,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One reading of a message. A field that is missing says the same as the message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub source: ReadingSource,
    /// `None` for what a backup held before readings were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<DateTime<FixedOffset>>,
    /// How sure the source is of the text, 0 to 100, where it can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certainty: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untold: Vec<Untold>,
    /// LINE showed only the beginning of the message.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cut: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<FixedOffset>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<Sender>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub msg_type: Option<MessageType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Pictures of the screen this message is on, relative to the chat's folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<String>,
}

impl Reading {
    pub fn new(source: ReadingSource, read_at: Option<DateTime<FixedOffset>>) -> Self {
        Self {
            source,
            read_at,
            certainty: None,
            untold: Vec::new(),
            cut: false,
            timestamp: None,
            sender: None,
            msg_type: None,
            text: None,
            screens: Vec::new(),
        }
    }

    pub fn tells(&self, what: Untold) -> bool {
        !self.untold.contains(&what)
    }

    /// Whether the source says something else than the message holds.
    pub fn differs(&self) -> bool {
        self.timestamp.is_some()
            || self.sender.is_some()
            || self.msg_type.is_some()
            || self.text.is_some()
    }
}

/// Text as it is compared between sources: without what only the way of writing makes
/// different (spaces, line breaks, full- and half-width forms, capital letters).
pub fn comparable_text(text: &str) -> String {
    // LINE's export puts a message of several lines in quotation marks.
    let bare = text
        .trim()
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|rest| rest.contains('\n'));
    bare.unwrap_or(text)
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '\u{200b}'..='\u{200f}' | '\u{fe0e}' | '\u{fe0f}' | '\u{feff}'
                )
        })
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// What stands in a text for a small picture the source could not name: the object mark of a
/// screen reader and the word LINE for Windows has for all of them.
const NAMELESS_PICTURES: [&str; 2] = ["\u{fffc}", "(emoji)"];

/// The same text with one sign for each small picture in it, named or not, where at least one
/// of the two texts does not name them; `None` where both do. LINE's export writes `(happy)`,
/// other sources only that there is something.
pub fn without_picture_names(a: &str, b: &str) -> Option<(String, String)> {
    let nameless = |text: &str| NAMELESS_PICTURES.iter().any(|mark| text.contains(mark));
    (nameless(a) || nameless(b)).then(|| (one_sign_each(a), one_sign_each(b)))
}

/// A text with one sign for each small picture, and whether one in it has no name.
pub fn with_one_sign_each(text: &str) -> (String, bool) {
    let nameless = NAMELESS_PICTURES.iter().any(|mark| text.contains(mark));
    (one_sign_each(text), nameless)
}

fn one_sign_each(text: &str) -> String {
    /// No name of a small picture is longer.
    const LONGEST: usize = 40;
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '(' {
            let name = chars[at + 1..]
                .iter()
                .take(LONGEST)
                .position(|c| matches!(c, '(' | ')'))
                .filter(|&len| len > 0 && chars[at + 1 + len] == ')');
            if let Some(len) = name {
                out.push('\u{fffc}');
                at += len + 2;
                continue;
            }
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

/// Whether two contents (of [`comparable_content`]) say the same.
fn same_words(a: &str, b: &str) -> bool {
    a == b || without_picture_names(a, b).is_some_and(|(a, b)| a == b)
}

/// What a message says, for comparing: its kind where it is not text, otherwise its text.
pub fn comparable_content(msg_type: MessageType, text: Option<&str>) -> String {
    let text = text.unwrap_or("").trim();
    if msg_type == MessageType::System {
        return format!("\u{1}system\u{1}{}", comparable_text(text));
    }
    if let Some(kind) = MessageType::from_placeholder(text) {
        return format!("\u{1}{}", kind.as_str());
    }
    // Something whose kind is not known has at most a word in place of it, no text.
    let stand_in = msg_type == MessageType::Unknown && text.starts_with('[') && text.ends_with(']');
    if text.is_empty() || stand_in || msg_type == MessageType::Sticker {
        return format!("\u{1}{}", msg_type.as_str());
    }
    comparable_text(strip_file_size_suffix(text))
}

/// Everything one source said of a message, without gaps.
#[derive(Debug, Clone)]
pub struct Said {
    pub timestamp: DateTime<FixedOffset>,
    pub sender: Sender,
    pub msg_type: MessageType,
    pub text: Option<String>,
}

impl Said {
    fn content(&self) -> String {
        comparable_content(self.msg_type, self.text.as_deref())
    }
}

/// Whether two readings say the same, as far as each of them can tell.
fn same_content(a: &Reading, a_said: &Said, b: &Reading, b_said: &Said) -> bool {
    let (a_content, b_content) = (a_said.content(), b_said.content());
    same_words(&a_content, &b_content)
        || (a.cut && !a_content.is_empty() && b_content.starts_with(&a_content))
        || (b.cut && !b_content.is_empty() && a_content.starts_with(&b_content))
        // Who saw something without being able to tell what agrees with everybody.
        || !a.tells(Untold::Kind)
        || !b.tells(Untold::Kind)
}

impl MessageRecord {
    /// The way this message came, for one that was stored before readings were kept.
    fn implied_source(&self) -> ReadingSource {
        match self.source {
            MessageSource::ChromeExt => ReadingMethod::ChromeExt.into(),
            MessageSource::Bot => ReadingMethod::Bot.into(),
            MessageSource::TxtImport => ReadingMethod::TxtExport.into(),
            MessageSource::LinePc | MessageSource::Wine => ReadingSource {
                method: ReadingMethod::UiTree,
                platform: Some(ReadingPlatform::Windows),
            },
        }
    }

    /// The readings of this message, with the one that is implied where none was written down.
    pub fn all_readings(&self) -> Vec<Reading> {
        if self.readings.is_empty() {
            vec![Reading::new(self.implied_source(), None)]
        } else {
            self.readings.clone()
        }
    }

    /// What each source said of this message, in full.
    pub fn said_by_all(&self) -> Vec<(Reading, Said)> {
        self.all_readings()
            .into_iter()
            .map(|reading| {
                let said = self.said_by(&reading);
                (reading, said)
            })
            .collect()
    }

    /// Whether the sources of this message disagree on what it is.
    pub fn readings_differ(&self) -> bool {
        self.readings.iter().any(Reading::differs)
    }

    /// Whether any source told when this message was sent.
    pub fn time_is_told(&self) -> bool {
        self.readings.is_empty() || self.readings.iter().any(|r| r.tells(Untold::Time))
    }

    pub fn sender_is_told(&self) -> bool {
        self.sender.id != UNKNOWN_SENDER_ID
    }

    fn said_by(&self, reading: &Reading) -> Said {
        Said {
            timestamp: reading.timestamp.unwrap_or(self.timestamp),
            sender: reading
                .sender
                .clone()
                .unwrap_or_else(|| self.sender.clone()),
            msg_type: reading.msg_type.unwrap_or(self.msg_type),
            text: reading.text.clone().or_else(|| self.text.clone()),
        }
    }

    /// Add what another source says of this message. `same_person` tells whether two different
    /// names are known to be one person. Returns whether anything changed.
    pub fn add_readings_of(
        &mut self,
        other: &MessageRecord,
        same_person: impl Fn(&Sender, &Sender) -> bool,
    ) -> bool {
        let before = self.clone();
        let mut held = self.said_by_all();
        for reading in other.all_readings() {
            let said = other.said_by(&reading);
            let twin = held.iter_mut().find(|(have, have_said)| {
                have.source == reading.source
                    && (have.source.method == ReadingMethod::Recognition
                        || same_content(have, have_said, &reading, &said))
            });
            let Some((have, have_said)) = twin else {
                held.push((reading, said));
                continue;
            };
            // The same source again. It is kept once: the fuller reading of the two, and of
            // two as full the one that is there, so that a daily backup changes nothing.
            let fuller = (have.cut && !reading.cut)
                || reading.untold.len() < have.untold.len()
                || (have.source.method == ReadingMethod::Recognition
                    && reading.untold.len() <= have.untold.len()
                    && have.cut == reading.cut
                    && reading.certainty > have.certainty);
            // Versions up to 0.2.0 kept the quotation marks LINE's export puts around a text of
            // several lines.
            let quoted = have_said.text.as_deref().zip(said.text.as_deref());
            if quoted.is_some_and(|(have, new)| {
                have.contains('\n')
                    && have.strip_prefix('"').and_then(|t| t.strip_suffix('"')) == Some(new)
            }) {
                have_said.text = said.text.clone();
            }
            if fuller {
                let mut screens = std::mem::take(&mut have.screens);
                screens.extend(reading.screens.iter().cloned());
                screens.dedup();
                *have = Reading { screens, ..reading };
                *have_said = said;
            } else if have.screens.is_empty() && !reading.screens.is_empty() {
                have.screens = reading.screens;
            }
        }
        self.settle(held, &same_person);
        self.unsent |= other.unsent;
        if self.media.is_none() {
            self.media = other.media.clone();
        }
        if self.reply_to.is_none() {
            self.reply_to = other.reply_to.clone();
        }
        // A single reading that says nothing beyond the message was not there before and
        // need not be written now.
        if before.readings.is_empty()
            && self.readings.len() == 1
            && self.readings[0] == before.all_readings()[0]
        {
            self.readings.clear();
        }
        serde_json::to_string(&before).ok() != serde_json::to_string(self).ok()
    }

    /// Decide what the message is from all its readings, and note in each what it says
    /// differently.
    fn settle(
        &mut self,
        held: Vec<(Reading, Said)>,
        same_person: &impl Fn(&Sender, &Sender) -> bool,
    ) {
        let specific = |said: &Said, reading: &Reading| {
            reading.tells(Untold::Kind) && said.msg_type != MessageType::Unknown
        };
        // The text and the kind go together: a photo of one source and the words of another
        // are not one message's content.
        // What is shown must not depend on which source came first: of equals, always the same.
        let best = |rank: &dyn Fn(&Reading, &Said) -> (u8, u8), last: &dyn Fn(&Said) -> String| {
            let order = |(reading, said): &(Reading, Said)| {
                let source = reading.source;
                (
                    rank(reading, said),
                    source.certainty_of_device(),
                    last(said),
                )
            };
            (0..held.len())
                .rev()
                .max_by_key(|&index| order(&held[index]))
                .unwrap_or(0)
        };
        let content = best(
            &|reading, said| {
                (
                    u8::from(!reading.cut) + u8::from(specific(said, reading)),
                    reading.source.method.trust(),
                )
            },
            &|said| {
                let text = said.text.as_deref().unwrap_or("");
                format!("{:08}{text}", text.chars().count())
            },
        );
        let sender = best(
            &|reading, said| {
                (
                    u8::from(reading.tells(Untold::Sender) && said.sender.id != UNKNOWN_SENDER_ID),
                    reading.source.method.trust(),
                )
            },
            &|said| said.sender.display_name.clone(),
        );
        let time = best(
            &|reading, _| {
                (
                    u8::from(reading.tells(Untold::Time)),
                    reading.source.method.trust(),
                )
            },
            &|said| format!("{:020}", minute(said.timestamp)),
        );

        let said_now = |m: &Self| comparable_content(m.msg_type, m.text.as_deref());
        let chosen = &held[content].1;
        // A file that is attached decides the kind, whatever a text says of it.
        if self.media.is_none() {
            self.msg_type = chosen.msg_type;
        }
        self.text = chosen.text.clone();
        // A placeholder for the user wins over the user's name: it says that the message is
        // the user's own.
        let chosen = &held[sender].1.sender;
        let own = held
            .iter()
            .map(|(_, said)| &said.sender)
            .find(|name| is_own_placeholder(&name.display_name) && same_person(name, chosen));
        self.sender = own.unwrap_or(chosen).clone();
        if minute(held[time].1.timestamp) != minute(self.timestamp) {
            self.timestamp = held[time].1.timestamp;
        }

        let now = said_now(self);
        self.readings = held
            .into_iter()
            .map(|(mut reading, said)| {
                let content = said.content();
                let same_content = same_words(&content, &now)
                    // A source that saw something and could not tell what contradicts nobody.
                    || !specific(&said, &reading)
                    || (reading.cut && !content.is_empty() && now.starts_with(&content));
                reading.text = (!same_content).then(|| said.text.unwrap_or_default());
                reading.msg_type =
                    (!same_content && said.msg_type != self.msg_type).then_some(said.msg_type);
                reading.sender = (reading.tells(Untold::Sender)
                    && !same_person(&said.sender, &self.sender))
                .then_some(said.sender);
                reading.timestamp = (reading.tells(Untold::Time)
                    && minute(said.timestamp) != minute(self.timestamp))
                .then_some(said.timestamp);
                reading
            })
            .collect();
    }
}

/// Whether a name stands for the signed-in user without being the user's name.
pub fn is_own_placeholder(name: &str) -> bool {
    OWN_PLACEHOLDERS.contains(&name.trim())
}

fn minute(at: DateTime<FixedOffset>) -> i64 {
    at.timestamp().div_euclid(60)
}

/// A place in a chat where a reading could not be joined: messages may be missing there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingGap {
    pub after: DateTime<FixedOffset>,
    pub before: DateTime<FixedOffset>,
}

/// One time a chat was read by one source, and how much of the chat that was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingRun {
    pub source: ReadingSource,
    pub read_at: DateTime<FixedOffset>,
    /// The first and last message read.
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
    pub messages: usize,
    /// Whether the reading came to the beginning of the chat; `None` where the source does not
    /// say, as LINE's export does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reached_start: Option<bool>,
    /// Why the reading stopped (`beginning`, `time`, `stopped`, `memory`, `lines`, `left`,
    /// `stuck`, `failed`, `since`), in the words of the reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// Places where messages may be missing and that no other reading has closed since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<ReadingGap>,
    /// Gaps the reader counted without saying where they are.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gaps_elsewhere: usize,
    /// Only the name of the chat says that this was read of it: no message was in the backup
    /// before, and two chats can have one name.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_name_only: bool,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// What is known of how whole a chat is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatCoverage {
    /// Whether some reading came to the beginning of the chat, or LINE itself wrote all it has.
    pub whole: bool,
    /// The beginning was only found on a computer, on this kind. LINE on a computer that was
    /// signed in lately holds a part of the chat, so this is the beginning of what it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beginning_of: Option<ReadingPlatform>,
    /// Nothing older than this was read; `None` where the beginning of the chat was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_back_to: Option<DateTime<FixedOffset>>,
    /// Why the reading that went back furthest stopped there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    pub gaps: Vec<ReadingGap>,
    pub gaps_elsewhere: usize,
    /// Something in here was only put here because of the name of the chat, see
    /// [`ReadingRun::by_name_only`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_name_only: bool,
}

impl ChatCoverage {
    /// `None` where nothing is known: chats of the Chrome extension have gaps of their own,
    /// and older backups wrote none of this down.
    pub fn of(runs: &[ReadingRun]) -> Option<Self> {
        let furthest = runs.iter().min_by_key(|run| run.from)?;
        let on_computer = |run: &ReadingRun| {
            matches!(
                run.source.platform,
                Some(ReadingPlatform::Windows | ReadingPlatform::Macos)
            )
        };
        // An export is whole, but one a computer wrote holds only what LINE has there. Where it
        // does not say so, it shows by beginning where that computer's window does.
        let is_export = |run: &ReadingRun| {
            run.source.method == ReadingMethod::TxtExport && run.reached_start.is_none()
        };
        // Found where the list of LINE on a computer ends.
        let at_its_end = |run: &ReadingRun| {
            on_computer(run)
                && (run.reached_start == Some(true)
                    || run.ended.as_deref() == Some("this_computer")
                    || is_export(run))
        };
        let begins_like_a_computer = |run: &ReadingRun| {
            runs.iter()
                .any(|other| at_its_end(other) && minute(other.from) == minute(run.from))
        };
        let certain = runs.iter().any(|run| {
            !on_computer(run)
                && (run.reached_start == Some(true)
                    || (is_export(run) && !begins_like_a_computer(run)))
        });
        // The beginning a computer has is none where any other reading went back further.
        let beginning_of = runs
            .iter()
            .find(|run| !certain && at_its_end(run) && minute(run.from) <= minute(furthest.from))
            .and_then(|run| run.source.platform);
        let whole = certain || beginning_of.is_some();
        let mut gaps: Vec<ReadingGap> = runs.iter().flat_map(|run| run.gaps.clone()).collect();
        // What a gapless reading of any source covers is no gap.
        gaps.retain(|gap| {
            !runs.iter().any(|run| {
                run.from <= gap.after
                    && run.to >= gap.before
                    && run.gaps_elsewhere == 0
                    && !run
                        .gaps
                        .iter()
                        .any(|own| own.after < gap.before && gap.after < own.before)
            })
        });
        // Nor did anybody read what lies between two readings that do not meet.
        let mut in_order: Vec<&ReadingRun> = runs.iter().collect();
        in_order.sort_by_key(|run| run.from);
        let mut read_to = in_order[0].to;
        for run in in_order {
            if minute(run.from) > minute(read_to) {
                gaps.push(ReadingGap {
                    after: read_to,
                    before: run.from,
                });
            }
            read_to = read_to.max(run.to);
        }
        gaps.sort_by_key(|gap| gap.after);
        gaps.dedup();
        // Gaps nobody can place are closed by a source that has none over the same time.
        let gaps_elsewhere = runs
            .iter()
            .filter(|run| {
                !runs.iter().any(|other| {
                    other.gaps_elsewhere == 0
                        && other.gaps.is_empty()
                        && other.from <= run.from
                        && other.to >= run.to
                })
            })
            .map(|run| run.gaps_elsewhere)
            .max()
            .unwrap_or(0);
        Some(Self {
            whole,
            beginning_of,
            read_back_to: (!certain).then_some(furthest.from),
            ended: (!whole).then(|| furthest.ended.clone()).flatten(),
            gaps,
            gaps_elsewhere,
            by_name_only: runs.iter().any(|run| run.by_name_only),
        })
    }

    pub fn is_complete(&self) -> bool {
        self.whole && self.gaps.is_empty() && self.gaps_elsewhere == 0
    }
}

/// What is shown where the sources of a message disagree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingsMode {
    /// One version, made of the most trustworthy source for each part.
    #[default]
    Merge,
    /// The same, with a mark on messages that differ and a switch between their versions.
    SideBySide,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_without_a_name_is_the_same_as_one_with() {
        assert!(same_words("好(happy)(sad)嗎", "好\u{fffc}(emoji)嗎"));
        assert!(!same_words("好(happy)嗎", "好\u{fffc}啊"));
        assert!(!same_words("好嗎", "好\u{fffc}嗎"));
        // Where both sources name them, or it is no picture at all, words are words.
        assert!(!same_words("好(happy)", "好(sad)"));
        assert_eq!(one_sign_each("a(b(c)d"), "a(b\u{fffc}d");
        assert_eq!(one_sign_each("()("), "()(");
    }
}
