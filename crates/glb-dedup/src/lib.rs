//! Alignment & deduplication engine (`glb-dedup`).
//!
//! Decides which freshly collected or imported messages are missing from the canonical
//! `messages.jsonl` history, and where they belong:
//!
//! - **Webhook** deliveries carry authoritative IDs, so they are deduplicated by ID only.
//! - **Live collectors** (Chrome extension) always see the newest end of a chat, so their capture is
//!   anchored to the tail of the history (`anchor`) and only messages after the anchor are added.
//! - **TXT imports** may cover any time range, so they are merged into the whole history
//!   (`txt_merge`): older messages and holes left by a logout are filled in place.
//!
//! Messages that LINE users unsent are never removed; they are reported in `newly_unsent_seqs`.

mod anchor;
mod fingerprint;
mod leftovers;
mod people;
mod purged;
mod txt_merge;

use anchor::{detect_unsent_in_anchor, find_anchor_cut, tail_window};
use chrono::{DateTime, FixedOffset};
use fingerprint::{Fingerprint, OccurrenceMatch, content_key, fingerprint, minute_key};
use glb_model::{MessageRecord, MessageSource, MessageType};
pub use people::People;
pub use purged::Purged;
use std::collections::HashSet;

/// What identifies a message whatever collector recorded it (its minute, sender and content),
/// as hexadecimal text. A store keeps it for a message that was deleted for good, to recognise
/// that message without keeping its content.
pub fn message_fingerprint_hex(msg: &MessageRecord) -> String {
    fingerprint(msg)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct DedupOutcome {
    /// Messages to add at the end of the history, with `seq` already assigned.
    pub to_append: Vec<MessageRecord>,
    /// For each entry of `to_append`, its index in the original `incoming` sequence.
    pub appended_from: Vec<usize>,
    /// Messages to insert before `existing[position]`, ordered by position. Inserting them
    /// requires renumbering `seq` for the whole chat.
    pub to_backfill: Vec<(usize, MessageRecord)>,
    /// For each entry of `to_backfill`, its index in the original `incoming` sequence.
    pub backfilled_from: Vec<usize>,
    pub duplicate_count: usize,
    /// `seq` numbers in `existing` that were previously backed up intact and later unsent in LINE.
    pub newly_unsent_seqs: Vec<u64>,
    /// Incoming messages that are stored already, each with its index in `existing`: another
    /// source may say something else of them.
    pub matched: Vec<(MessageRecord, usize)>,
    /// For each entry of `matched`, its index in the original `incoming` sequence.
    pub matched_from: Vec<usize>,
    /// Which names stand for one person.
    pub people: People,
    /// Incoming messages that were neither stored nor recognised, because the two sides do not
    /// fit together at all. The user has to be told.
    pub left_out: usize,
    /// How many minutes the clock of the source was ahead of the one the chat is kept by. The
    /// messages in here have the right time already.
    pub clock_off_minutes: i64,
}

impl DedupOutcome {
    fn append_only(
        existing: &[MessageRecord],
        incoming: Vec<MessageRecord>,
        keep: impl Fn(usize, &MessageRecord) -> bool,
    ) -> Self {
        let total = incoming.len();
        let mut seen_ids: HashSet<String> = existing
            .iter()
            .filter(|m| !uses_synthetic_id(m))
            .map(|m| m.id.clone())
            .collect();
        let mut next_seq = next_seq(existing);
        let mut out = Self::default();
        for (idx, mut msg) in incoming.into_iter().enumerate() {
            let has_auth_id = !uses_synthetic_id(&msg);
            if keep(idx, &msg) && (!has_auth_id || seen_ids.insert(msg.id.clone())) {
                msg.seq = next_seq;
                next_seq += 1;
                out.to_append.push(msg);
                out.appended_from.push(idx);
            }
        }
        out.duplicate_count = total - out.to_append.len();
        out
    }
}

fn next_seq(existing: &[MessageRecord]) -> u64 {
    existing.iter().map(|m| m.seq).max().unwrap_or(0) + 1
}

/// Return `true` if `msg` is a LINE system notice indicating a user unsent a message.
pub fn is_unsent_system_notice(msg: &MessageRecord) -> bool {
    if msg.msg_type != MessageType::System {
        return false;
    }
    let Some(text) = msg.text.as_deref() else {
        return false;
    };
    let lower = text.to_lowercase();
    text.contains("收回訊息")
        || lower.contains("unsent a message")
        || text.contains("送信を取り消しました")
        || text.contains("ยกเลิกการส่งข้อความ")
}

/// Check whether `incoming` contains a verified content or authoritative-ID anchor overlap with
/// the tail of `existing`. Used by Collector A to decide whether upward scrolling connected back
/// to stored history.
pub fn has_anchor_overlap(existing: &[MessageRecord], incoming: &[MessageRecord]) -> bool {
    if existing.is_empty() {
        return true;
    }
    if incoming.is_empty() {
        return false;
    }
    let tail = tail_window(existing);
    let tail_auth_ids: HashSet<&str> = tail
        .iter()
        .filter(|m| !uses_synthetic_id(m))
        .map(|m| m.id.as_str())
        .collect();
    if !tail_auth_ids.is_empty()
        && incoming
            .iter()
            .any(|m| !uses_synthetic_id(m) && tail_auth_ids.contains(m.id.as_str()))
    {
        return true;
    }
    let tail_fps = fingerprints(tail);
    let has_unsent_notice = incoming.iter().any(is_unsent_system_notice);
    find_anchor_cut(&tail_fps, &fingerprints(incoming), has_unsent_notice).is_some()
}

/// Whether what a source read is of the chat that is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// The two have messages in common, or most of their words though not at the same time (a
    /// clock of another time zone).
    Same,
    /// They cover different times, or too little to tell.
    Unknown,
    /// They cover the same time with other messages.
    Other,
}

/// How many of these messages are stored.
pub fn messages_in_common(existing: &[MessageRecord], incoming: &[MessageRecord]) -> usize {
    txt_merge::in_common(existing, incoming)
}

pub fn fit(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Fit {
    txt_merge::fit(existing, incoming)
}

/// Verify that `incoming` (from a `.txt` import or deep-scroll retry) genuinely bridges a
/// `HistoryGap` `(after_timestamp .. before_timestamp)` by matching stored message anchors on
/// both sides of the gap within a trusted overlap.
pub fn is_gap_bridged_by_slice(
    existing_before_merge: &[MessageRecord],
    incoming: &[MessageRecord],
    after_timestamp: DateTime<FixedOffset>,
    before_timestamp: DateTime<FixedOffset>,
) -> bool {
    txt_merge::is_gap_bridged(
        existing_before_merge,
        incoming,
        after_timestamp,
        before_timestamp,
    )
}

fn fingerprints(messages: &[MessageRecord]) -> Vec<Fingerprint> {
    messages.iter().map(fingerprint).collect()
}

/// IDs starting with `msg_` are generated locally (TXT import or DOM capture without a server ID)
/// and therefore say nothing about message identity across collections.
pub(crate) fn uses_synthetic_id(msg: &MessageRecord) -> bool {
    msg.source == MessageSource::TxtImport || msg.id.starts_with("msg_")
}

/// Merge a deep-scrolled historical capture across the entire stored conversation so unanchored
/// middle intervals (`HistoryGap`) are backfilled in place without duplicating newer messages.
pub fn merge_history_slice(
    existing: &[MessageRecord],
    incoming: Vec<MessageRecord>,
) -> DedupOutcome {
    if incoming.is_empty() || existing.is_empty() {
        return DedupOutcome::append_only(existing, incoming, |_, _| true);
    }
    txt_merge::merge_txt(existing, incoming)
}

/// Work out which `incoming` messages are missing from the canonical `existing` history.
pub fn align_and_dedup(existing: &[MessageRecord], incoming: Vec<MessageRecord>) -> DedupOutcome {
    if incoming.is_empty() || existing.is_empty() {
        return DedupOutcome::append_only(existing, incoming, |_, _| true);
    }

    if incoming
        .iter()
        .all(|m| m.source == MessageSource::TxtImport)
    {
        return txt_merge::merge_txt(existing, incoming);
    }

    let known_ids: HashSet<&str> = existing
        .iter()
        .filter(|m| !uses_synthetic_id(m))
        .map(|m| m.id.as_str())
        .collect();
    let is_known = |m: &MessageRecord| !uses_synthetic_id(m) && known_ids.contains(m.id.as_str());

    let incoming_is_bot = incoming
        .iter()
        .all(|m| m.source == MessageSource::Bot && !uses_synthetic_id(m));
    if incoming_is_bot {
        return DedupOutcome::append_only(existing, incoming, |_, m| !is_known(m));
    }

    let tail = tail_window(existing);
    let tail_fps = fingerprints(tail);
    let incoming_fps = fingerprints(&incoming);
    let has_unsent_notice = incoming.iter().any(is_unsent_system_notice);

    if let Some(resume_idx) = find_anchor_cut(&tail_fps, &incoming_fps, has_unsent_notice) {
        let newly_unsent_seqs = detect_unsent_in_anchor(tail, &tail_fps, &incoming, &incoming_fps);
        let mut out = DedupOutcome::append_only(existing, incoming, |idx, m| {
            idx >= resume_idx && !is_known(m)
        });
        out.newly_unsent_seqs = newly_unsent_seqs;
        return out;
    }

    // No overlap found: add everything newer than the history. Timestamps may only be precise to
    // the minute, so messages in the very last minute are compared by content instead of by time.
    let last_minute = existing.iter().map(minute_key).max().unwrap_or(i64::MIN);
    let matches = OccurrenceMatch::new(existing, &incoming);
    let mut unmatched: Vec<usize> = (0..existing.len())
        .filter(|&e| minute_key(&existing[e]) == last_minute && !matches.is_existing_matched(e))
        .collect();
    let keep: Vec<bool> = incoming
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let minute = minute_key(m);
            !is_known(m)
                && (minute > last_minute
                    || (minute == last_minute
                        && matches.existing_for(idx).is_none()
                        && !take_equivalent(&mut unmatched, &matches, existing, m)))
        })
        .collect();
    DedupOutcome::append_only(existing, incoming, |idx, _| keep[idx])
}

/// Consume an unmatched stored message from the same minute that is evidently the same message
/// recorded differently: equal content under another name of the same sender (e.g. a renamed
/// contact), or the same kind of non-text message.
fn take_equivalent(
    unmatched: &mut Vec<usize>,
    matches: &OccurrenceMatch,
    existing: &[MessageRecord],
    msg: &MessageRecord,
) -> bool {
    let found = unmatched.iter().position(|&idx| {
        let other = &existing[idx];
        matches.may_be_same_sender(other, msg)
            && (content_key(other) == content_key(msg)
                || (msg.msg_type != MessageType::Text && other.msg_type == msg.msg_type))
    });
    if let Some(pos) = found {
        unmatched.remove(pos);
    }
    found.is_some()
}

#[cfg(test)]
mod sources_tests;
#[cfg(test)]
mod tests;
