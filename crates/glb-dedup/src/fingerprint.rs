//! Source-independent message identity used to align captures from different collectors.

use crate::uses_synthetic_id;
use glb_model::{
    MessageRecord, MessageType, UNKNOWN_SENDER_ID, is_own_placeholder, strip_file_size_suffix,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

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
    // A backup of version 0.2.0 has the quotation marks of the export around several lines.
    text.strip_prefix('"')
        .and_then(|bare| bare.strip_suffix('"'))
        .filter(|bare| bare.contains('\n'))
        .unwrap_or(text)
        .to_string()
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
                || matches!(
                    c,
                    ':' | 'A' | 'P' | 'M' | 'a' | 'p' | 'm' | '上' | '下' | '午' | '前' | '後'
                )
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
    matched_existing: Vec<bool>,
    names: SenderNames,
}

/// The sender names used on each side, to tell a person recorded under two names from two
/// different people.
#[derive(Default)]
struct SenderNames {
    existing: HashSet<String>,
    incoming: HashSet<String>,
    /// Pairs of names, one of them known on both sides, that so many messages have in common
    /// that they are one person: a contact renamed in the middle of the history.
    renamed: HashSet<(String, String)>,
}

impl SenderNames {
    fn new(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Self {
        let names = |messages: &[MessageRecord]| {
            messages
                .iter()
                .map(|m| m.sender.display_name.trim().to_string())
                .collect()
        };
        Self {
            existing: names(existing),
            incoming: names(incoming),
            renamed: HashSet::new(),
        }
    }

    /// Look among the messages without an exact counterpart for the same words in the same
    /// minute under another name.
    fn learn_renames(&mut self, stored: &[&MessageRecord], incoming: &[&MessageRecord]) {
        let mut said: HashMap<(i64, String), Vec<&str>> = HashMap::new();
        for msg in incoming {
            said.entry((minute_key(msg), content_key(msg)))
                .or_default()
                .push(msg.sender.display_name.trim());
        }
        let minutes: HashSet<i64> = incoming.iter().map(|msg| minute_key(msg)).collect();
        let mut open: HashMap<&str, usize> = HashMap::new();
        let mut together: HashMap<(&str, &str), usize> = HashMap::new();
        for msg in stored {
            let name = msg.sender.display_name.trim();
            // Only where the source has something open of that minute can the two be compared.
            if !minutes.contains(&minute_key(msg)) {
                continue;
            }
            if let Some(names) = said.get(&(minute_key(msg), content_key(msg))) {
                for other in names.iter().filter(|other| **other != name) {
                    *together.entry((name, other)).or_default() += 1;
                }
            }
            *open.entry(name).or_default() += 1;
        }
        self.renamed = together
            .into_iter()
            .filter(|((name, other), count)| {
                // The user without a name is one person in the source, whoever that is.
                let own = is_own_placeholder(name) || is_own_placeholder(other);
                let few = if own { 1 } else { 2 };
                *count >= few && count * 2 >= open[name]
            })
            .map(|((a, b), _)| (a.to_string(), b.to_string()))
            .collect();
    }

    /// Whether a stored message and an incoming one can be from the same person. Different
    /// names can be one person (`本人` and the profile name, or a renamed contact), but then
    /// each side knows that person under its own name only. If both sides use both names, they
    /// are two people, and one must never stand in for the other; if both sides use one of
    /// them, only many messages in common can tell.
    fn may_be_same_sender(&self, stored: &MessageRecord, incoming: &MessageRecord) -> bool {
        if stored.sender.id == UNKNOWN_SENDER_ID || incoming.sender.id == UNKNOWN_SENDER_ID {
            return true;
        }
        let (stored, incoming) = (
            stored.sender.display_name.trim(),
            incoming.sender.display_name.trim(),
        );
        stored == incoming
            || match (
                self.incoming.contains(stored),
                self.existing.contains(incoming),
            ) {
                (true, true) => false,
                (false, false) => true,
                _ => self
                    .renamed
                    .contains(&(stored.to_string(), incoming.to_string())),
            }
    }
}

impl OccurrenceMatch {
    /// Pair `incoming` messages 1-to-1 against `existing` in strict $O(N + M)$ time:
    /// 1. Authoritative IDs (`!uses_synthetic_id`, e.g. `line_<serverId>`), even if timestamp,
    ///    sender display name, or formatted text was upgraded between captures.
    /// 2. Exact `(minute_key, sender_name, content_key)` fingerprint.
    /// 3. Same-minute equal `content_key` fallback across sender display-name aliases (such as
    ///    GLB's `"本人"` placeholder vs the user's real LINE profile name in `.txt` exports).
    pub(crate) fn new(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Self {
        let mut matched_existing = vec![false; existing.len()];
        let mut existing_by_incoming = vec![None; incoming.len()];
        let mut names = SenderNames::new(existing, incoming);

        // Pass 1: Authoritative server message IDs (`line_*`).
        let mut auth_ids: HashMap<&str, usize> = HashMap::new();
        for (idx, msg) in existing.iter().enumerate() {
            if !uses_synthetic_id(msg) {
                auth_ids.entry(msg.id.as_str()).or_insert(idx);
            }
        }
        if !auth_ids.is_empty() {
            for (inc_idx, msg) in incoming.iter().enumerate() {
                if !uses_synthetic_id(msg)
                    && let Some(ex_idx) = auth_ids.remove(msg.id.as_str())
                {
                    matched_existing[ex_idx] = true;
                    existing_by_incoming[inc_idx] = Some(ex_idx);
                }
            }
        }

        // Pass 2: Exact `(minute_key, sender_name, content_key)` fingerprint.
        let mut positions: HashMap<Fingerprint, Vec<usize>> = HashMap::new();
        // A time that no source told is a guess and identifies nothing.
        for (idx, msg) in existing.iter().enumerate().rev() {
            if !matched_existing[idx] && msg.time_is_told() {
                positions.entry(fingerprint(msg)).or_default().push(idx);
            }
        }
        for (inc_idx, msg) in incoming.iter().enumerate() {
            if existing_by_incoming[inc_idx].is_none()
                && msg.time_is_told()
                && let Some(ex_idx) = positions.get_mut(&fingerprint(msg)).and_then(Vec::pop)
            {
                matched_existing[ex_idx] = true;
                existing_by_incoming[inc_idx] = Some(ex_idx);
            }
        }

        // Pass 3: Same-minute equal `content_key` when sender display name changed (e.g. `"本人"`
        // vs real profile name in `.txt`).
        let open = |messages: &'_ [MessageRecord], is_open: &dyn Fn(usize) -> bool| {
            (0..messages.len())
                .filter(|&i| is_open(i))
                .collect::<Vec<_>>()
        };
        let stored_open = open(existing, &|i| {
            !matched_existing[i] && existing[i].time_is_told()
        });
        let incoming_open = open(incoming, &|i| {
            existing_by_incoming[i].is_none() && incoming[i].time_is_told()
        });
        names.learn_renames(
            &stored_open
                .iter()
                .map(|&i| &existing[i])
                .collect::<Vec<_>>(),
            &incoming_open
                .iter()
                .map(|&i| &incoming[i])
                .collect::<Vec<_>>(),
        );
        let mut by_minute_content: HashMap<(i64, String), Vec<usize>> = HashMap::new();
        for (idx, msg) in existing.iter().enumerate().rev() {
            if !matched_existing[idx] && msg.time_is_told() {
                by_minute_content
                    .entry((minute_key(msg), content_key(msg)))
                    .or_default()
                    .push(idx);
            }
        }
        for (inc_idx, msg) in incoming.iter().enumerate() {
            if existing_by_incoming[inc_idx].is_none() && msg.time_is_told() {
                let key = (minute_key(msg), content_key(msg));
                let Some(candidates) = by_minute_content.get_mut(&key) else {
                    continue;
                };
                // Earliest first, but never a message of somebody else who said the same.
                let found = candidates
                    .iter()
                    .rposition(|&idx| names.may_be_same_sender(&existing[idx], msg));
                if let Some(pos) = found {
                    let ex_idx = candidates.remove(pos);
                    matched_existing[ex_idx] = true;
                    existing_by_incoming[inc_idx] = Some(ex_idx);
                }
            }
        }

        Self {
            existing_by_incoming,
            matched_existing,
            names,
        }
    }

    pub(crate) fn existing_for(&self, incoming_idx: usize) -> Option<usize> {
        self.existing_by_incoming[incoming_idx]
    }

    pub(crate) fn is_existing_matched(&self, existing_idx: usize) -> bool {
        self.matched_existing[existing_idx]
    }

    /// Note that an incoming message is this stored one.
    pub(crate) fn pair(&mut self, incoming_idx: usize, existing_idx: usize) {
        self.existing_by_incoming[incoming_idx] = Some(existing_idx);
        self.matched_existing[existing_idx] = true;
    }

    pub(crate) fn may_be_same_sender(
        &self,
        stored: &MessageRecord,
        incoming: &MessageRecord,
    ) -> bool {
        self.names.may_be_same_sender(stored, incoming)
    }
}
