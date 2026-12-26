//! Whole-history merge for TXT imports.
//!
//! A TXT export can start years before the first automatically collected message and can cover
//! periods during which the collector was logged out, so its messages may belong anywhere.

use crate::anchor::{detect_unsent_in_anchor, tail_window};
use crate::fingerprint::{OccurrenceMatch, minute_key};
use crate::{DedupOutcome, fingerprints, next_seq};
use chrono::{DateTime, FixedOffset};
use glb_model::MessageRecord;

const GAP_ANCHOR_WINDOW: usize = 15;

pub(crate) fn merge_txt(existing: &[MessageRecord], incoming: Vec<MessageRecord>) -> DedupOutcome {
    let newly_unsent_seqs = detect_unsent(existing, &incoming);
    let mut matches = OccurrenceMatch::new(existing, &incoming);

    let first_minute = existing.iter().map(minute_key).min().unwrap_or(i64::MAX);
    let last_minute = existing.iter().map(minute_key).max().unwrap_or(i64::MIN);
    let trusted = overlap_is_trusted(existing, &incoming, &matches);
    let last_matched = (0..incoming.len())
        .rev()
        .find(|&i| matches.existing_for(i).is_some());

    let mut out = DedupOutcome {
        newly_unsent_seqs,
        ..DedupOutcome::default()
    };
    let mut backfills: Vec<(usize, usize, MessageRecord)> = Vec::new();
    let mut seq = next_seq(existing);
    // Position right after the stored counterpart of the previous incoming message.
    let mut follow: Option<(i64, usize)> = None;

    for (idx, mut msg) in incoming.into_iter().enumerate() {
        let minute = minute_key(&msg);
        if let Some(pos) = matches.existing_for(idx) {
            follow = Some((minute, pos + 1));
            out.duplicate_count += 1;
            continue;
        }

        let outside_history = minute < first_minute || minute > last_minute;
        let is_new = outside_history
            || if last_matched.is_some_and(|last| idx > last) {
                // After the last common message: only skip evident re-recordings.
                !matches.take_equivalent(existing, &msg)
            } else {
                // Inside the common range a stored message of the same sender and minute
                // without a counterpart is most likely this one, formatted differently.
                trusted && !matches.take_any_in_minute(existing, &msg)
            };
        if !is_new {
            out.duplicate_count += 1;
            continue;
        }

        let position = match follow {
            Some((follow_minute, pos)) if follow_minute == minute => pos,
            _ => existing.partition_point(|m| minute_key(m) <= minute),
        };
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

/// If most stored messages inside the imported period have no counterpart, the two sources
/// disagree systematically (another time zone, renamed members, ...). Filling "holes" would then
/// duplicate the conversation, so only messages outside the stored period may be added.
fn overlap_is_trusted(
    existing: &[MessageRecord],
    incoming: &[MessageRecord],
    matches: &OccurrenceMatch,
) -> bool {
    let from = incoming.iter().map(minute_key).min().unwrap_or(i64::MAX);
    let to = incoming.iter().map(minute_key).max().unwrap_or(i64::MIN);
    let (mut in_range, mut matched) = (0usize, 0usize);
    for (idx, msg) in existing.iter().enumerate() {
        if (from..=to).contains(&minute_key(msg)) {
            in_range += 1;
            matched += usize::from(matches.is_existing_matched(idx));
        }
    }
    matched * 2 >= in_range
}

fn detect_unsent(existing: &[MessageRecord], incoming: &[MessageRecord]) -> Vec<u64> {
    let tail = tail_window(existing);
    let tail_start = tail.iter().map(minute_key).min().unwrap_or(i64::MAX);
    let from = incoming
        .iter()
        .position(|m| minute_key(m) >= tail_start)
        .unwrap_or(incoming.len());
    let recent = &incoming[from..];
    detect_unsent_in_anchor(tail, &fingerprints(tail), recent, &fingerprints(recent))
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

    let matches = OccurrenceMatch::new(existing, incoming);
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
