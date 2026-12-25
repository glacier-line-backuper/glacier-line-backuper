//! Whole-history merge for TXT imports.
//!
//! A TXT export can start years before the first automatically collected message and can cover
//! periods during which the collector was logged out, so its messages may belong anywhere.

use crate::anchor::{detect_unsent_in_anchor, tail_window};
use crate::fingerprint::{OccurrenceMatch, minute_key};
use crate::{DedupOutcome, fingerprints, next_seq};
use glb_model::MessageRecord;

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
                // Inside the common range a stored message of the same minute without a
                // counterpart is most likely this one, formatted differently.
                trusted && !matches.take_any_in_minute(&msg)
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
            out.to_backfill.push((position, msg));
        }
    }
    out.to_backfill.sort_by_key(|(position, _)| *position);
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
