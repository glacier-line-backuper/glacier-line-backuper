use chrono::{DateTime, Duration, FixedOffset, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod keepsakes;
mod media;
mod readings;

pub use keepsakes::{Album, Keepsakes, KeptCounts, KeptItem, Note, NoteComment, NoteHit};
pub use media::{
    ext_for_mime, guess_mime_from_filename, sniff_mime_from_bytes, strip_file_size_suffix,
};

pub use readings::{
    ChatCoverage, OWN_PLACEHOLDERS, Reading, ReadingGap, ReadingMethod, ReadingPlatform,
    ReadingRun, ReadingSource, ReadingsMode, Said, UNKNOWN_SENDER_ID, Untold, comparable_content,
    comparable_text, is_own_placeholder, with_one_sign_each, without_picture_names,
};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub edition: Edition,
    pub account_name: Option<String>,
    pub exported_at: DateTime<FixedOffset>,
    /// Whatever else stands there, as a newer version or another program wrote it: it is kept
    /// when this is written again.
    #[serde(flatten)]
    pub more: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Desktop,
    Server,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatInfo {
    pub chat_id: String,
    pub title: String,
    pub is_group: bool,
    pub members: Vec<Sender>,
    /// Permanent LINE room MID (`c...` / `u...` / `r...`) when known, preserving continuity when a
    /// group or contact changes display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_room_mid: Option<String>,
    /// Historical chat titles recorded before a group or contact rename.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_titles: Vec<String>,
    /// Whatever else stands there, as a newer version or another program wrote it: it is kept
    /// when this is written again.
    #[serde(flatten)]
    pub more: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sender {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimestampPrecision {
    Millisecond,
    Second,
    Minute,
}

impl TimestampPrecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Millisecond => "millisecond",
            Self::Second => "second",
            Self::Minute => "minute",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "millisecond" => Self::Millisecond,
            "second" => Self::Second,
            _ => Self::Minute,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageType {
    Text,
    Image,
    Video,
    Gif,
    Sticker,
    File,
    Audio,
    Location,
    System,
    Unknown,
}

impl MessageType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Video => "video",
            Self::Gif => "gif",
            Self::Sticker => "sticker",
            Self::File => "file",
            Self::Audio => "audio",
            Self::Location => "location",
            Self::System => "system",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "text" => Self::Text,
            "image" => Self::Image,
            "video" => Self::Video,
            "gif" => Self::Gif,
            "sticker" => Self::Sticker,
            "file" => Self::File,
            "audio" => Self::Audio,
            "location" => Self::Location,
            "system" => Self::System,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MessageSource {
    ChromeExt,
    LinePc,
    Bot,
    TxtImport,
    Wine,
}

impl MessageSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChromeExt => "chrome-ext",
            Self::LinePc => "line-pc",
            Self::Bot => "bot",
            Self::TxtImport => "txt-import",
            Self::Wine => "wine",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "chrome-ext" => Self::ChromeExt,
            "line-pc" => Self::LinePc,
            "bot" => Self::Bot,
            "wine" => Self::Wine,
            _ => Self::TxtImport,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaAttachment {
    pub path: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// Whatever else stands there, as a newer version or another program wrote it: it is kept
    /// when this is written again.
    #[serde(flatten)]
    pub more: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRecord {
    pub format_version: u32,
    pub id: String,
    pub chat_id: String,
    pub seq: u64,
    pub timestamp: DateTime<FixedOffset>,
    pub timestamp_precision: TimestampPrecision,
    pub sender: Sender,
    #[serde(rename = "type")]
    pub msg_type: MessageType,
    pub text: Option<String>,
    pub media: Option<MediaAttachment>,
    pub reply_to: Option<String>,
    pub unsent: bool,
    pub edited: bool,
    pub reactions: Vec<String>,
    pub source: MessageSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
    /// When the user moved this message to the trash. It stays in `messages.jsonl` until the
    /// trash is emptied, so that a later import or sync still recognises it and does not add it
    /// again; everything that shows or exports messages leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<DateTime<FixedOffset>>,
    /// What each source said of this message. Empty for a message only one source has given
    /// and that needs no more said than `source` says, as in backups of before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readings: Vec<Reading>,
    /// Whatever else stands there, as a newer version or another program wrote it: it is kept
    /// when this is written again.
    #[serde(flatten)]
    pub more: serde_json::Map<String, Value>,
}

/// Capabilities reported by `/api/capabilities` so the shared React frontend automatically
/// adapts to Desktop vs Server editions without code forks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub app_name: String,
    pub version: String,
    pub edition: Edition,
    pub collectors: Vec<String>,
    pub multi_account: bool,
    pub ai_enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageBreakdown {
    pub total_bytes: u64,
    pub backup_bytes: u64,
    pub jsonl_bytes: u64,
    pub media_bytes: u64,
    pub sticker_bytes: u64,
    pub avatar_bytes: u64,
    pub index_db_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStatus {
    pub backup_dir: String,
    #[serde(default)]
    pub is_cloud_synced: bool,
    #[serde(default)]
    pub free_disk_bytes: Option<u64>,
    pub chat_count: usize,
    pub message_count: usize,
    pub line_pc_installed: bool,
    #[serde(default)]
    pub process_memory_bytes: u64,
    #[serde(default)]
    pub image_count: u64,
    #[serde(default)]
    pub video_count: u64,
    #[serde(default)]
    pub file_count: u64,
    #[serde(default)]
    pub sticker_count: u64,
    #[serde(default)]
    pub kept: KeptCounts,
    #[serde(default)]
    pub storage: StorageBreakdown,
    #[serde(default)]
    pub avatar_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountProfile {
    pub id: String,
    pub label: String,
    pub account_name: Option<String>,
    pub backup_dir: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptionStatus {
    pub encrypted: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSummary {
    pub chat_id: String,
    pub title: String,
    pub is_group: bool,
    pub member_count: usize,
    pub message_count: u64,
    pub last_message_at: Option<DateTime<FixedOffset>>,
    pub last_message_preview: Option<String>,
    /// Messages whose sources disagree.
    #[serde(default)]
    pub differing_count: u64,
    /// How whole the chat is, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ChatCoverage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub message: MessageRecord,
    pub chat_title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub chat_id: String,
    pub chat_title: String,
    pub seq: u64,
    pub message_id: String,
    pub timestamp: DateTime<FixedOffset>,
    pub sender: Sender,
    #[serde(rename = "type")]
    pub msg_type: MessageType,
    pub text: Option<String>,
    pub media: MediaAttachment,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportResult {
    pub chat_id: String,
    pub chat_title: String,
    pub parsed_count: usize,
    /// All newly stored messages, including `backfilled_count`.
    pub appended_count: usize,
    /// Newly stored messages that were inserted before or between existing ones (older history).
    #[serde(default)]
    pub backfilled_count: usize,
    pub duplicate_count: usize,
    #[serde(default)]
    pub unsent_count: usize,
    /// Messages that were there already and that this source says differently.
    #[serde(default)]
    pub differing_count: usize,
    /// Messages of the backup, in the time this source covers, that it does not have.
    #[serde(default)]
    pub not_in_source_count: usize,
    /// Messages that were not added because the source agrees with the backup on so little: it
    /// is of another chat of the same name, or its times are wrong and the messages are there.
    #[serde(default)]
    pub left_out_count: usize,
    /// How many minutes the clock of this source was ahead of the backup's; the messages were
    /// taken with the time put right.
    #[serde(default)]
    pub clock_off_minutes: i64,
    /// How whole the chat is now, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ChatCoverage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatLinkItem {
    pub chat_id: String,
    pub seq: u64,
    pub timestamp: DateTime<FixedOffset>,
    pub sender: Sender,
    pub url: String,
    pub context_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrityReport {
    pub chats_checked: usize,
    pub messages_checked: usize,
    pub media_files_verified: usize,
    /// Files that exist but were stored without a checksum, so their content cannot be checked.
    #[serde(default)]
    pub media_without_checksum: usize,
    pub media_missing: Vec<String>,
    pub media_hash_mismatch: Vec<String>,
    pub malformed_lines: Vec<String>,
    pub healthy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectorPhase {
    Stopped,
    Provisioning,
    WaitingForQr,
    WaitingForPin,
    LoggedIn,
    Syncing,
    SessionExpired,
    Error,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectorConfig {
    pub agreed_terms: bool,
    pub schedule_enabled: bool,
    pub interval_minutes: u32,
    pub select_all_chats: bool,
    pub selected_chat_titles: Vec<String>,
    pub excluded_chat_titles: Vec<String>,
    pub self_display_name: Option<String>,
    #[serde(default = "default_true")]
    pub save_stickers: bool,
    #[serde(default = "default_true")]
    pub auto_download_media: bool,
    #[serde(default = "default_true")]
    pub auto_download_thumbnails: bool,
    #[serde(default = "default_true")]
    pub auto_download_images: bool,
    #[serde(default = "default_true")]
    pub auto_download_videos: bool,
    #[serde(default = "default_true")]
    pub auto_download_files: bool,
    #[serde(default)]
    pub auto_download_stickers: bool,
    #[serde(default)]
    pub preserve_unread_badge: bool,
    /// Keep the background browser running between backups instead of closing it when idle.
    /// Costs a few hundred megabytes; for machines where the closed browser does not find its
    /// LINE login again.
    #[serde(default = "default_keep_browser_running")]
    pub keep_browser_running: bool,
    #[serde(default)]
    pub paused_until: Option<DateTime<FixedOffset>>,
    /// Where automatic backups take the chats from.
    #[serde(default)]
    pub source: BackupSource,
    /// Which LINE app the reader reads, when the source is the LINE app.
    #[serde(default)]
    pub line_app_device: LineAppDevice,
    /// The serial number of the Android device, if several are connected.
    #[serde(default)]
    pub line_app_android_serial: Option<String>,
    /// How the reader reads the LINE app.
    #[serde(default)]
    pub line_app_method: LineAppMethod,
    /// Every source automatic backups take chats from, where there is more than one. Empty
    /// means `source` alone, which is how settings of before were written.
    #[serde(default)]
    pub sources: Vec<BackupSource>,
    /// Every LINE app the reader reads, where there is more than one: the one on this computer
    /// and the one on an Android device, one after the other. Empty means `line_app_device`
    /// alone.
    #[serde(default)]
    pub line_app_devices: Vec<LineAppDevice>,
    /// Where notices are sent when automatic backups need the user: the address of an ntfy
    /// topic, such as `https://ntfy.sh/a-name-of-one's-own`. None are sent without one.
    #[serde(default)]
    pub ntfy_url: Option<String>,
    /// Whether a report of the week's backups is sent there once a week.
    #[serde(default)]
    pub weekly_report: bool,
    /// What is shown where the sources of a message disagree.
    #[serde(default)]
    pub readings_mode: ReadingsMode,
    /// The ways of reading LINE on this computer, each a reading of its own; empty for the one
    /// in `line_app_method`.
    #[serde(default)]
    pub line_app_methods: Vec<LineAppMethod>,
    /// The same for an Android device; empty for the ways of this computer.
    #[serde(default)]
    pub line_app_android_methods: Vec<LineAppMethod>,
    /// Where the program that recognizes text in pictures listens (`http://host:port`).
    #[serde(default)]
    pub line_app_recognizer: Option<String>,
    /// Keep the pictures of the screen beside the messages that were read from it.
    #[serde(default)]
    pub line_app_keep_screens: bool,
    /// Leave LINE for Mac behind the other windows while it is read.
    #[serde(default)]
    pub line_app_background: bool,
    /// Read the albums and the notes of the chats in LINE for Mac too.
    #[serde(default)]
    pub line_app_keepsakes: bool,
    /// How long one chat may be read, in minutes.
    #[serde(default)]
    pub line_app_chat_minutes: Option<u32>,
}

impl CollectorConfig {
    /// Whether automatic backups take chats from this source.
    pub fn uses(&self, source: BackupSource) -> bool {
        if self.sources.is_empty() {
            self.source == source
        } else {
            self.sources.contains(&source)
        }
    }

    /// Whether the user wants the chat of this title backed up.
    pub fn includes_chat(&self, title: &str) -> bool {
        let listed = |titles: &[String]| titles.iter().any(|one| one.trim() == title.trim());
        if self.select_all_chats {
            !listed(&self.excluded_chat_titles)
        } else {
            listed(&self.selected_chat_titles)
        }
    }

    /// Whether only chosen chats are to be backed up and none is chosen.
    pub fn includes_no_chat(&self) -> bool {
        !self.select_all_chats && self.selected_chat_titles.is_empty()
    }

    /// The LINE apps the reader reads, in the order they are read.
    pub fn line_app_devices_in_use(&self) -> Vec<LineAppDevice> {
        let mut devices = Vec::new();
        for device in &self.line_app_devices {
            if !devices.contains(device) {
                devices.push(*device);
            }
        }
        if devices.is_empty() {
            devices.push(self.line_app_device);
        }
        devices
    }
}

/// How the reader gets at the chats of the LINE app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineAppMethod {
    /// The best that works on the device.
    #[default]
    Auto,
    /// Have LINE write each chat into a text file itself.
    Export,
    /// Read what LINE tells of its window, as a screen reader does.
    Screen,
    /// Read LINE's own databases (Android, where the device allows it).
    Files,
    /// Recognize the text in pictures of the screen (Android).
    Ocr,
    /// Recognize the lines in pictures of LINE's window, on any device. Experimental.
    Picture,
}

impl LineAppMethod {
    /// The name the reader program knows it by.
    pub fn as_argument(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Export => "export",
            Self::Screen => "screen",
            Self::Files => "files",
            Self::Ocr => "ocr",
            Self::Picture => "picture",
        }
    }
}

/// Which LINE app the reader reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineAppDevice {
    /// LINE for macOS or Windows on the computer this program runs on.
    #[default]
    Computer,
    /// LINE on an Android phone, tablet, emulator or container, reached through `adb`.
    Android,
}

/// Where automatic backups take the chats from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupSource {
    /// LINE's Chrome extension in a browser of its own, signed in with a QR code.
    #[default]
    ChromeExtension,
    /// The LINE app that is signed in on this device, read by the separate reader program.
    LineApp,
}

/// Closing the idle browser saves memory, but the LINE login has to survive it. That is proven
/// on macOS only so far, so everywhere else the browser stays unless the user says otherwise.
fn default_keep_browser_running() -> bool {
    !cfg!(target_os = "macos")
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            agreed_terms: false,
            schedule_enabled: true,
            interval_minutes: 30,
            select_all_chats: true,
            selected_chat_titles: Vec::new(),
            excluded_chat_titles: Vec::new(),
            self_display_name: None,
            save_stickers: true,
            auto_download_media: true,
            auto_download_thumbnails: true,
            auto_download_images: true,
            auto_download_videos: true,
            auto_download_files: true,
            auto_download_stickers: false,
            preserve_unread_badge: true,
            keep_browser_running: default_keep_browser_running(),
            paused_until: None,
            source: BackupSource::default(),
            line_app_device: LineAppDevice::default(),
            line_app_android_serial: None,
            line_app_method: LineAppMethod::default(),
            sources: Vec::new(),
            line_app_devices: Vec::new(),
            ntfy_url: None,
            weekly_report: false,
            readings_mode: ReadingsMode::default(),
            line_app_methods: Vec::new(),
            line_app_android_methods: Vec::new(),
            line_app_recognizer: None,
            line_app_keep_screens: false,
            line_app_background: false,
            line_app_keepsakes: false,
            line_app_chat_minutes: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupGap {
    pub detected_at: DateTime<FixedOffset>,
    pub resumed_at: Option<DateTime<FixedOffset>>,
}

/// Unanchored or unverified history interval inside a specific chat when a live DOM capture
/// could not confirm a content-anchor overlap with previously stored messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryGap {
    pub chat_id: String,
    pub chat_title: String,
    pub detected_at: DateTime<FixedOffset>,
    /// Timestamp of the newest message stored *before* the unanchored gap.
    pub after_timestamp: DateTime<FixedOffset>,
    /// Timestamp of the earliest message captured *after* the unanchored gap.
    pub before_timestamp: DateTime<FixedOffset>,
    /// `true` when the capture's timestamps reached `<= after_timestamp`, yet no content/ID anchor
    /// matched stored history (kept in pending-confirmation state until verified or dismissed).
    #[serde(default)]
    pub unverified_overlap: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteChatEntry {
    pub title: String,
    pub preview: String,
    pub date_label: String,
    pub unread_count: u32,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSummary {
    pub finished_at: DateTime<FixedOffset>,
    pub chats_synced: usize,
    #[serde(default)]
    pub chats_skipped_unchanged: usize,
    #[serde(default)]
    pub chats_deferred_unread: usize,
    #[serde(default)]
    pub chats_failed: usize,
    pub messages_appended: usize,
    pub images_saved: usize,
    #[serde(default)]
    pub unsent_detected: usize,
    #[serde(default)]
    pub history_gaps_detected: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectorStatus {
    pub phase: CollectorPhase,
    pub qr_data_url: Option<String>,
    pub pin_code: Option<String>,
    pub account_name: Option<String>,
    pub current_sync_chat: Option<String>,
    pub last_sync: Option<SyncSummary>,
    pub error_message: Option<String>,
    #[serde(default)]
    pub gaps: Vec<BackupGap>,
    #[serde(default)]
    pub history_gaps: Vec<HistoryGap>,
    pub config: CollectorConfig,
}
/// How long the user wants to pause automatic backups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseMode {
    #[serde(rename = "1h")]
    OneHour,
    /// Until 9:00 the next morning.
    #[serde(rename = "tomorrow")]
    Tomorrow,
    #[serde(rename = "indefinite")]
    Indefinite,
    #[serde(rename = "resume")]
    Resume,
}

impl PauseMode {
    /// Time until which backups are paused; `None` means not at all.
    pub fn until<Tz: TimeZone>(self, now: DateTime<Tz>) -> Option<DateTime<FixedOffset>> {
        let until = match self {
            Self::Resume => return None,
            Self::OneHour => now + Duration::hours(1),
            Self::Indefinite => now + Duration::days(3650),
            Self::Tomorrow => {
                let nine = (now.date_naive() + Duration::days(1)).and_hms_opt(9, 0, 0)?;
                now.timezone()
                    .from_local_datetime(&nine)
                    .earliest()
                    .unwrap_or_else(|| now + Duration::hours(16))
            }
        };
        Some(until.fixed_offset())
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn settings_of_before_name_one_source_and_one_device() {
        let mut config = CollectorConfig::default();
        assert!(config.uses(BackupSource::ChromeExtension));
        assert!(!config.uses(BackupSource::LineApp));
        assert_eq!(config.line_app_devices_in_use(), [LineAppDevice::Computer]);

        config.source = BackupSource::LineApp;
        config.line_app_device = LineAppDevice::Android;
        assert!(config.uses(BackupSource::LineApp));
        assert!(!config.uses(BackupSource::ChromeExtension));
        assert_eq!(config.line_app_devices_in_use(), [LineAppDevice::Android]);

        // Several at once, each read once, in the order given.
        config.sources = vec![BackupSource::LineApp, BackupSource::ChromeExtension];
        config.line_app_devices = vec![
            LineAppDevice::Computer,
            LineAppDevice::Android,
            LineAppDevice::Computer,
        ];
        assert!(config.uses(BackupSource::LineApp) && config.uses(BackupSource::ChromeExtension));
        assert_eq!(
            config.line_app_devices_in_use(),
            [LineAppDevice::Computer, LineAppDevice::Android]
        );
    }
}
