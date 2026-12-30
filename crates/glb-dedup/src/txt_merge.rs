//! Whole-history merge for TXT imports and for chats read from the screen.
//!
//! A TXT export can start years before the first automatically collected message and can cover
//! periods during which the collector was logged out, so its messages may belong anywhere.

use crate::anchor::{detect_unsent_in_anchor, tail_window};
use crate::fingerprint::{OccurrenceMatch, minute_key};
use crate::leftovers::pair_leftovers;
use crate::people::People;
use crate::{DedupOutcome, Fit, fingerprints, is_unsent_system_notice, next_seq};
use chrono::{DateTime, FixedOffset};
use glb_model::{MessageRecord, ReadingMethod};
use std::collections::HashSet;

const GAP_ANCHOR_WINDOW: usize = 15;

/// Pair what the two sides have in common, first exactly, then on evidence.
fn match_all(existing: &[MessageRecord], incoming: &[MessageRecord]) -> OccurrenceMatch {
    let mut matches = OccurrenceMatch::new(existing, incoming);
    pair_leftovers(existing, incoming, &mut matches);
    matches
}

pub(crate) fn merge_txt(existing: &[MessageRecord], incoming: Vec<MessageRecord>) -> DedupOutcome {
    let newly_unsent_seqs = detect_unsent(existing, &incoming);
    let matches = match_all(existing, &incoming);
    let first_minute = existing.iter().map(minute_key).min().unwrap_or(i64::MAX);
    let last_minute = existing.iter().map(minute_key).max().unwrap_or(i64::MIN);
    let trusted = overlap_is_trusted(existing, &incoming, &matches);
    let both = (0..incoming.len()).filter_map(|i| {
        let stored = &existing[matches.existing_for(i)?];
        Some((&stored.sender, &incoming[i].sender))
    });
    let people = People::learn(both, is_recognized(&incoming));

    // For each incoming message, the place of the next one of the same minute that is stored.
    let mut next_in_minute: Vec<Option<usize>> = vec![None; incoming.len()];
    let mut next: Option<(i64, usize)> = None;
    for idx in (0..incoming.len()).rev() {
        let minute = minute_key(&incoming[idx]);
        next_in_minute[idx] = next.filter(|(m, _)| *m == minute).map(|(_, pos)| pos);
        if let Some(pos) = matches.existing_for(idx) {
            next = Some((minute, pos));
        }
    }

    let mut out = DedupOutcome {
        newly_unsent_seqs,
        people,
        ..DedupOutcome::default()
    };
    let mut backfills: Vec<(usize, usize, MessageRecord)> = Vec::new();
    let mut seq = next_seq(existing);
    // Where the previous incoming message stands, for the next to stand behind it, with its time.
    let mut follow: Option<(i64, usize)> = None;
    let mut follow_time: Option<DateTime<FixedOffset>> = None;

    for (idx, mut msg) in incoming.into_iter().enumerate() {
        let minute = minute_key(&msg);
        if let Some(pos) = matches.existing_for(idx) {
            follow = Some((minute, pos + 1));
            follow_time = Some(existing[pos].timestamp);
            out.duplicate_count += 1;
            out.matched.push((msg, pos));
            out.matched_from.push(idx);
            continue;
        }
        let outside_history = minute < first_minute || minute > last_minute;
        if !outside_history && !trusted {
            out.left_out += 1;
            continue;
        }

        let position = match follow {
            Some((follow_minute, pos)) if follow_minute == minute => pos,
            // What has no time of its own stands where the source had it.
            Some((_, pos)) if !msg.time_is_told() => pos,
            _ => next_in_minute[idx]
                .unwrap_or_else(|| existing.partition_point(|m| minute_key(m) <= minute)),
        };
        if !msg.time_is_told() {
            // Its time is a guess: one that fits where it stands, or the next time the chat is
            // put in order it would go somewhere else.
            let behind = follow_time
                .into_iter()
                .chain(
                    position
                        .checked_sub(1)
                        .map(|before| existing[before].timestamp),
                )
                .max();
            if let Some(before) = behind.filter(|before| msg.timestamp < *before) {
                msg.timestamp = before;
            }
            if let Some(next) = existing.get(position)
                && next.timestamp < msg.timestamp
            {
                msg.timestamp = next.timestamp;
            }
        }
        follow = Some((minute_key(&msg), position));
        follow_time = Some(msg.timestamp);
        if position >= existing.len() {
            msg.seq = seq;
            seq += 1;
            out.to_append.push(msg);
            out.appended_from.push(idx);
        } else {
            backfills.push((position, idx, msg));
        }
    }
    backfills.sort_by_key(|(position, _, _)| *position);
    for (position, from_idx, msg) in backfills {
        out.to_backfill.push((position, msg));
        out.backfilled_from.push(from_idx);
    }
    out
}

pub(crate) fn in_common(existing: &[MessageRecord], incoming: &[MessageRecord]) -> usize {
    let matches = match_all(existing, incoming);
    (0..incoming.len())
        .filter(|&i| matches.existing_for(i).is_some())
        .count()
}

pub(crate) fn fit(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Fit {
    let matches = match_all(existing, incoming);
    let matched = (0..incoming.len())
        .filter(|&i| matches.existing_for(i).is_some())
        .count();
    if overlap_is_trusted(existing, incoming, &matches) {
        return if matched > 0 { Fit::Same } else { Fit::Unknown };
    }
    let words = |messages: &[MessageRecord]| -> HashSet<String> {
        messages
            .iter()
            .filter_map(|m| m.text.as_deref())
            .map(glb_model::comparable_text)
            .filter(|text| text.chars().count() >= 4)
            .collect()
    };
    let (stored, read) = (words(existing), words(incoming));
    let common = stored.intersection(&read).count();
    if common * 2 >= stored.len().min(read.len()).max(1) {
        Fit::Same
    } else {
        Fit::Other
    }
}

/// If most messages both sources should have, by their time, are not the same, the two disagree
/// systematically: another time zone, or another chat of the same name. Filling "holes" would
/// then mix up or duplicate the conversation, so only messages outside the stored period may be
/// added, and the user is told. A few messages prove nothing and are kept.
fn overlap_is_trusted(
    existing: &[MessageRecord],
    incoming: &[MessageRecord],
    matches: &OccurrenceMatch,
) -> bool {
    const FEW: usize = 5;
    let range = |messages: &[MessageRecord]| {
        let from = messages.iter().map(minute_key).min().unwrap_or(i64::MAX);
        let to = messages.iter().map(minute_key).max().unwrap_or(i64::MIN);
        from..=to
    };
    let (stored_range, incoming_range) = (range(existing), range(incoming));
    let stored = existing
        .iter()
        .filter(|m| incoming_range.contains(&minute_key(m)))
        .count();
    let read = incoming
        .iter()
        .filter(|m| stored_range.contains(&minute_key(m)))
        .count();
    let matched = (0..incoming.len())
        .filter(|&i| matches.existing_for(i).is_some())
        .count();
    let common = stored.min(read);
    common < FEW || matched * 2 >= common
}

fn is_recognized(messages: &[MessageRecord]) -> bool {
    messages.iter().any(|m| {
        m.readings
            .iter()
            .any(|r| r.source.method == ReadingMethod::Recognition)
    })
}

fn detect_unsent(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Vec<u64> {
    // What is read from the screen can have holes. A message is only taken for unsent there if
    // LINE says that one was, and never from pictures, which are misread.
    let from_screen = incoming.iter().any(|m| !m.readings.is_empty());
    let recognized = is_recognized(incoming);
    let notices = incoming
        .iter()
        .filter(|m| is_unsent_system_notice(m))
        .count();
    if recognized || (from_screen && notices == 0) {
        return Vec::new();
    }
    let tail = tail_window(existing);
    let tail_start = tail.iter().map(minute_key).min().unwrap_or(i64::MAX);
    let from = incoming
        .iter()
        .position(|m| minute_key(m) >= tail_start)
        .unwrap_or(incoming.len());
    let recent = &incoming[from..];
    let unsent = detect_unsent_in_anchor(tail, &fingerprints(tail), recent, &fingerprints(recent));
    if from_screen && unsent.len() > notices {
        return Vec::new();
    }
    unsent
}

/// Check whether `incoming` genuinely bridges a `HistoryGap` `(after_ts .. before_ts)` against
/// `existing_before_merge` in strict $O(N + M)$ time, using the **exact same** `OccurrenceMatch`
/// and `overlap_is_trusted` criterion as [`merge_txt`] so a gap is never marked resolved when
/// [`merge_txt`] declined to backfill its messages.
pub(crate) fn is_gap_bridged(
    existing: &[MessageRecord],
    incoming: &[MessageRecord],
    after_ts: DateTime<FixedOffset>,
    before_ts: DateTime<FixedOffset>,
) -> bool {
    if existing.is_empty() || incoming.is_empty() {
        return false;
    }

    let matches = match_all(existing, incoming);
    if !overlap_is_trusted(existing, incoming, &matches) {
        return false;
    }

    let after_min = after_ts.timestamp().div_euclid(60);
    let before_min = before_ts.timestamp().div_euclid(60);

    let pre_end = existing
        .iter()
        .rposition(|m| m.timestamp <= after_ts)
        .or_else(|| existing.iter().rposition(|m| minute_key(m) <= after_min));
    let Some(last_pre_idx) = pre_end else {
        return false;
    };
    let pre_start = (last_pre_idx + 1).saturating_sub(GAP_ANCHOR_WINDOW);
    let pre_range = pre_start..=last_pre_idx;

    let Some(in_left) = (0..incoming.len()).find(|&inc_idx| {
        matches
            .existing_for(inc_idx)
            .is_some_and(|ex_idx| pre_range.contains(&ex_idx))
    }) else {
        return false;
    };

    let post_all = &existing[last_pre_idx + 1..];
    if post_all.is_empty() {
        return incoming[in_left..]
            .iter()
            .any(|m| minute_key(m) >= before_min);
    }

    let post_offset = if before_min > after_min {
        post_all
            .iter()
            .position(|m| minute_key(m) >= before_min)
            .unwrap_or(0)
    } else {
        0
    };
    let post_start_idx = last_pre_idx + 1 + post_offset;
    let post_end_idx = (post_start_idx + GAP_ANCHOR_WINDOW).min(existing.len());
    let post_range = post_start_idx..post_end_idx;

    (0..incoming.len())
        .rev()
        .find(|&inc_idx| {
            matches
                .existing_for(inc_idx)
                .is_some_and(|ex_idx| post_range.contains(&ex_idx))
        })
        .is_some_and(|in_right| in_left < in_right)
}
