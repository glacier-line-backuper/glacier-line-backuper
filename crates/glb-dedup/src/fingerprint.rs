//! Source-independent message identity used to align captures from different collectors.

use glb_model::{MessageRecord, MessageType, strip_file_size_suffix};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub(crate) type Fingerprint = [u8; 32];

/// Minutes since the Unix epoch. TXT exports are only precise to the minute, and the same instant
/// may be recorded with different UTC offsets, so both are normalised away here.
pub(crate) fn minute_key(msg: &MessageRecord) -> i64 {
    msg.timestamp.timestamp().div_euclid(60)
}

/// Content of a message with per-source formatting removed (`圖片` = `[Photo]`,
/// `a.pdf (12 KB)` = `a.pdf`). The message type itself is ignored for ordinary text, because
/// attaching a file may upgrade a `Text` message to `Image` or `File`.
pub(crate) fn content_key(msg: &MessageRecord) -> String {
    let text = msg.text.as_deref().unwrap_or("").replace("\r\n", "\n");
    let text = text.trim();
    if msg.msg_type == MessageType::System {
        let normalized = strip_system_time_prefix(text);
        return format!("\u{1}system\u{1}{normalized}");
    }
    if text.is_empty() {
        return format!("\u{1}{}", msg.msg_type.as_str());
    }
    if let Some(kind) = MessageType::from_placeholder(text) {
        return format!("\u{1}{}", kind.as_str());
    }
    if msg.msg_type == MessageType::File {
        return strip_file_size_suffix(text).to_string();
    }
    text.to_string()
}

fn strip_system_time_prefix(text: &str) -> &str {
    let Some((first, rest)) = text.split_once('\n') else {
        return text;
    };
    let line = first.trim();
    let body = rest.trim();
    let is_time = !body.is_empty()
        && line.contains(':')
        && line.chars().all(|c| {
            c.is_ascii_digit()
                || c.is_whitespace()
                || matches!(c, ':' | 'A' | 'P' | 'M' | 'a' | 'p' | 'm' | '上' | '下' | '午' | '前' | '後')
        });
    if is_time { body } else { text }
}

pub(crate) fn fingerprint(msg: &MessageRecord) -> Fingerprint {
    let mut hasher = Sha256::new();
    hasher.update(minute_key(msg).to_le_bytes());
    hasher.update(msg.sender.display_name.trim().as_bytes());
    hasher.update(b"\0");
    hasher.update(content_key(msg).as_bytes());
    hasher.finalize().into()
}

/// Pairs the n-th occurrence of a fingerprint in `incoming` with its n-th occurrence in
/// `existing`, so repeated identical messages stay distinct.
pub(crate) struct OccurrenceMatch {
    existing_by_incoming: Vec<Option<usize>>,
    unmatched_by_minute: HashMap<i64, Vec<usize>>,
    matched_existing: Vec<bool>,
}

impl OccurrenceMatch {
    pub(crate) fn new(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Self {
        let mut positions: HashMap<Fingerprint, Vec<usize>> = HashMap::new();
        for (idx, msg) in existing.iter().enumerate().rev() {
            positions.entry(fingerprint(msg)).or_default().push(idx);
        }
        let mut matched_existing = vec![false; existing.len()];
        let existing_by_incoming = incoming
            .iter()
            .map(|msg| {
                let idx = positions.get_mut(&fingerprint(msg))?.pop()?;
                matched_existing[idx] = true;
                Some(idx)
            })
            .collect();
        let mut unmatched_by_minute: HashMap<i64, Vec<usize>> = HashMap::new();
        for (idx, msg) in existing.iter().enumerate() {
            if !matched_existing[idx] {
                unmatched_by_minute
                    .entry(minute_key(msg))
                    .or_default()
                    .push(idx);
            }
        }
        Self {
            existing_by_incoming,
            unmatched_by_minute,
            matched_existing,
        }
    }

    pub(crate) fn existing_for(&self, incoming_idx: usize) -> Option<usize> {
        self.existing_by_incoming[incoming_idx]
    }

    pub(crate) fn is_existing_matched(&self, existing_idx: usize) -> bool {
        self.matched_existing[existing_idx]
    }

    /// Consume an unmatched stored message from the same minute, whatever its content.
    pub(crate) fn take_any_in_minute(&mut self, msg: &MessageRecord) -> bool {
        self.unmatched_by_minute
            .get_mut(&minute_key(msg))
            .is_some_and(|candidates| candidates.pop().is_some())
    }

    /// Consume an unmatched stored message from the same minute that is evidently the same
    /// message recorded differently: equal content under another sender name (e.g. a renamed
    /// contact), or the same kind of non-text message.
    pub(crate) fn take_equivalent(
        &mut self,
        existing: &[MessageRecord],
        msg: &MessageRecord,
    ) -> bool {
        let Some(candidates) = self.unmatched_by_minute.get_mut(&minute_key(msg)) else {
            return false;
        };
        let found = candidates.iter().position(|&idx| {
            let other = &existing[idx];
            content_key(other) == content_key(msg)
                || (msg.msg_type != MessageType::Text && other.msg_type == msg.msg_type)
        });
        if let Some(pos) = found {
            candidates.remove(pos);
        }
        found.is_some()
    }
}
