//! Tail anchoring: locate where a fresh capture continues the existing history.

use crate::fingerprint::{Fingerprint, content_key, minute_key};
use crate::{is_unsent_system_notice, uses_synthetic_id};
use glb_model::{MessageRecord, MessageType};
use std::collections::HashSet;

const DEFAULT_ANCHOR_WINDOW: usize = 30;

/// The most recent messages, which are enough to anchor a capture of the newest end of a chat.
pub(crate) fn tail_window(existing: &[MessageRecord]) -> &[MessageRecord] {
    &existing[existing.len().saturating_sub(DEFAULT_ANCHOR_WINDOW)..]
}

/// Detect messages in the history tail that disappeared from `incoming` due to LINE's Unsend
/// feature, without false positives across TXT/DOM format differences.
pub(crate) fn detect_unsent_in_anchor(
    anchor_msgs: &[MessageRecord],
    anchor_fps: &[Fingerprint],
    incoming: &[MessageRecord],
    incoming_fps: &[Fingerprint],
) -> Vec<u64> {
    let pairs = lcs_matched_pairs(anchor_fps, incoming_fps);
    if pairs.is_empty() {
        return Vec::new();
    }

    let (first_a, first_b) = pairs[0];
    let (last_a, last_b) = pairs[pairs.len() - 1];
    let matched_a: HashSet<usize> = pairs.iter().map(|(a, _)| *a).collect();
    let incoming_source = incoming.first().map(|m| m.source);
    let has_tail_unsent_notice = incoming
        .iter()
        .skip(last_b + 1)
        .any(is_unsent_system_notice);

    let mut unsent_seqs = Vec::new();

    for (a_idx, msg) in anchor_msgs.iter().enumerate() {
        if matched_a.contains(&a_idx) || msg.unsent || msg.msg_type == MessageType::System {
            continue;
        }

        let same_source = incoming_source == Some(msg.source);

        // Case 1: Bracketed missing message strictly between two matched anchor neighbors
        let is_bracketed_gap = a_idx > first_a && a_idx < last_a;
        // Case 2: Tail message(s) after `last_a` disappeared AND LINE rendered an unsent system notice
        let is_tail_unsent = a_idx > last_a && has_tail_unsent_notice;

        if !is_bracketed_gap && !is_tail_unsent {
            continue;
        }

        // Tight bounding LCS neighbors around `a_idx`: when a message is still sitting at this
        // exact conversational slot between `prev_b` and `next_b` (with an upgraded Fiber
        // timestamp or updated sender display name such as `"本人"` -> actual profile name),
        // it was NOT unsent.
        let prev_b = pairs
            .iter()
            .rfind(|(pa, _)| *pa < a_idx)
            .map(|(_, pb)| pb + 1)
            .unwrap_or(first_b);
        let next_b = pairs
            .iter()
            .find(|(na, _)| *na > a_idx)
            .map(|(_, nb)| *nb)
            .unwrap_or(incoming.len());
        let local_gap = &incoming[prev_b.min(next_b)..next_b];
        let msg_content = content_key(msg);
        let still_present_in_slot = local_gap.iter().any(|inc| {
            (!uses_synthetic_id(msg) && !uses_synthetic_id(inc) && inc.id == msg.id)
                || content_key(inc) == msg_content
                || (msg.msg_type != MessageType::Text && inc.msg_type == msg.msg_type)
        });
        if still_present_in_slot {
            continue;
        }
        // Only flag if both came from the same collector source OR an explicit unsent notice exists,
        // and no non-matched message of the same (minute, sender, msg_type) sits in that incoming span.
        let msg_minute = minute_key(msg);
        let search_end = if is_bracketed_gap {
            (last_b + 1).min(incoming.len())
        } else {
            incoming.len()
        };
        let has_formatting_twin = incoming[first_b..search_end].iter().any(|inc| {
            inc.msg_type == msg.msg_type
                && inc.sender.display_name.trim() == msg.sender.display_name.trim()
                && minute_key(inc) == msg_minute
        });

        let has_any_unsent_notice_in_span = incoming[first_b..search_end]
            .iter()
            .any(is_unsent_system_notice);

        if !has_formatting_twin && (same_source || has_any_unsent_notice_in_span) {
            unsent_seqs.push(msg.seq);
        }
    }

    unsent_seqs
}

/// Locate the index in `incoming_fps` immediately AFTER the matched tail of `existing_fps`.
pub(crate) fn find_anchor_cut(
    existing_fps: &[Fingerprint],
    incoming_fps: &[Fingerprint],
    has_unsent_notice: bool,
) -> Option<usize> {
    let anchor_len = existing_fps.len().min(DEFAULT_ANCHOR_WINDOW);
    let anchor = &existing_fps[existing_fps.len() - anchor_len..];

    // 1. Try exact suffix-of-existing matching inside incoming (searching from right to left so
    //    repeated phrases match the latest occurrence, preserving consecutive duplicates after cut).
    for win in (1..=anchor.len()).rev() {
        let suffix = &anchor[anchor.len() - win..];
        if win < 3 && win < existing_fps.len() {
            break;
        }
        if incoming_fps.len() >= win {
            for start in (0..=incoming_fps.len() - win).rev() {
                if &incoming_fps[start..start + win] == suffix {
                    return Some(start + win);
                }
            }
        }
    }

    // 2. Exact suffix-to-prefix overlap for small 1-2 message overlaps at the very start of incoming
    let max_small = anchor.len().min(incoming_fps.len()).min(2);
    for win in (1..=max_small).rev() {
        if anchor[anchor.len() - win..] == incoming_fps[..win] {
            return Some(win);
        }
    }

    // 3. Fault-tolerant LCS alignment: handles unsent messages removed from middle OR very tail
    //    of recent history (including 2-3 message chats).
    let min_anchor = if has_unsent_notice { 2 } else { 3 };
    if anchor.len() >= min_anchor && incoming_fps.len() >= 2 {
        let win = anchor.len().min(incoming_fps.len());
        let min_score = if has_unsent_notice && win <= 3 {
            (win - 1).max(1)
        } else if win == 3 {
            2
        } else {
            ((win * 3).div_ceil(4)).max(2)
        };
        let mut best: Option<(usize, usize)> = None; // (score, end_idx)

        for start in 0..=incoming_fps.len() - win {
            let slice = &incoming_fps[start..start + win];
            let (score, last_matched_offset) =
                lcs_score_and_end(&anchor[anchor.len() - win..], slice);
            if score >= min_score {
                let cut = start + last_matched_offset;
                if best.is_none_or(|(b_score, _)| score >= b_score) {
                    best = Some((score, cut));
                }
            }
        }
        if let Some((_, cut)) = best {
            return Some(cut);
        }
    }

    None
}

/// Returns `(lcs_length, 1_based_end_index_in_b_of_last_match)`.
fn lcs_score_and_end(a: &[Fingerprint], b: &[Fingerprint]) -> (usize, usize) {
    let pairs = lcs_matched_pairs(a, b);
    let score = pairs.len();
    let max_j = pairs.last().map(|(_, b_idx)| b_idx + 1).unwrap_or(0);
    (score, max_j)
}

/// Compute ordered `(a_idx, b_idx)` index pairs forming an optimal Longest Common Subsequence.
fn lcs_matched_pairs(a: &[Fingerprint], b: &[Fingerprint]) -> Vec<(usize, usize)> {
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in 1..=n {
        for j in 1..=m {
            if a[i - 1] == b[j - 1] {
                dp[i][j] = dp[i - 1][j - 1] + 1;
            } else {
                dp[i][j] = dp[i - 1][j].max(dp[i][j - 1]);
            }
        }
    }
    let mut pairs = Vec::with_capacity(dp[n][m]);
    let mut i = n;
    let mut j = m;
    while i > 0 && j > 0 {
        if a[i - 1] == b[j - 1] {
            pairs.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    pairs.reverse();
    pairs
}
