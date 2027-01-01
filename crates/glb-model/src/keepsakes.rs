//! Albums and notes of a chat: what LINE keeps beside the messages.

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

/// A photo or video of an album, or of a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptItem {
    /// Relative to the folder of the chat, as the files of messages are.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub size: u64,
    pub sha256: String,
    /// When the backup got it.
    pub since: DateTime<FixedOffset>,
    /// When LINE was first seen not to show it any more. It is kept all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone_since: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub name: String,
    /// The names it had before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_names: Vec<String>,
    pub items: Vec<KeptItem>,
    /// How many items LINE said it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<usize>,
    /// Whether the backup has as many as LINE said.
    pub whole: bool,
    pub read_at: DateTime<FixedOffset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone_since: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteComment {
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<FixedOffset>>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub author: String,
    pub at: DateTime<FixedOffset>,
    pub text: String,
    /// What it said before it was changed, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_texts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<KeptItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<NoteComment>,
    pub read_at: DateTime<FixedOffset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone_since: Option<DateTime<FixedOffset>>,
}

/// The albums and notes of one chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Keepsakes {
    #[serde(default)]
    pub albums: Vec<Album>,
    #[serde(default)]
    pub notes: Vec<Note>,
    /// The sums of the thumbnails LINE kept as files whose message is known: they are not among
    /// those without one, also where the message has a better picture.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thumbnails_of_messages: Vec<String>,
}

/// How many albums and notes all chats have together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptCounts {
    pub albums: u64,
    /// The photos and videos in the albums.
    pub album_items: u64,
    pub notes: u64,
}

/// A note that was found by a search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteHit {
    pub chat_id: String,
    pub chat_title: String,
    pub note_id: String,
    pub author: String,
    pub at: DateTime<FixedOffset>,
    /// What was found: the note, or else what it said before or a comment on it.
    pub text: String,
}
