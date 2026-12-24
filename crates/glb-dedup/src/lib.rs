//! Anchor Alignment & Fault-Tolerant Incremental Deduplication Engine (`glb-dedup`).
//!
//! Aligns newly collected or imported message sequences against the tail of canonical
//! `messages.jsonl` history, supporting:
//! - Exact ID deduplication when authoritative server message IDs exist.
//! - Minute-precision fingerprint alignment across TXT imports and DOM captures.
//! - Preservation of consecutive identical messages (e.g. two `"好"` in the same minute).
//! - Fault-tolerant LCS overlap matching when an intermediate message was unsent.

use glb_model::{MessageRecord, MessageSource};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const DEFAULT_ANCHOR_WINDOW: usize = 30;

#[derive(Debug, Clone)]
pub struct DedupOutcome {
    pub to_append: Vec<MessageRecord>,
    pub duplicate_count: usize,
}

/// Compute a minute-truncated content fingerprint for cross-source alignment.
pub fn message_fingerprint(msg: &MessageRecord, cross_source_txt: bool) -> [u8; 32] {
    let minute_str = msg.timestamp.format("%Y-%m-%dT%H:%M%:z").to_string();
    let sender_key = if cross_source_txt || msg.source == MessageSource::TxtImport {
        msg.sender.display_name.trim()
    } else {
        msg.sender.id.trim()
    };
    let norm_text = normalize_text(msg.text.as_deref().unwrap_or(""));

    let mut hasher = Sha256::new();
    hasher.update(minute_str.as_bytes());
    hasher.update(b"|");
    hasher.update(sender_key.as_bytes());
    hasher.update(b"|");
    hasher.update(msg.msg_type.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update(norm_text.as_bytes());
    hasher.finalize().into()
}

fn normalize_text(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_string()
}

/// Check whether `incoming` contains a valid anchor overlap with the tail of `existing`.
/// Used by Collector A to decide whether to scroll upward inside a chat room to load older history.
pub fn has_anchor_overlap(existing: &[MessageRecord], incoming: &[MessageRecord]) -> bool {
    if existing.is_empty() || incoming.is_empty() {
        return true;
    }
    let existing_fps: Vec<[u8; 32]> = existing
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();
    let incoming_fps: Vec<[u8; 32]> = incoming
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();
    find_anchor_cut(&existing_fps, &incoming_fps).is_some()
}

fn uses_synthetic_id(msg: &MessageRecord) -> bool {
    msg.source == MessageSource::TxtImport
        || msg.id.starts_with("msg_txt_")
        || msg.id.starts_with("msg_dom_")
}

/// Align `incoming` messages against `existing` canonical history and return only new messages
/// with monotonically assigned `seq` numbers.
pub fn align_and_dedup(existing: &[MessageRecord], incoming: Vec<MessageRecord>) -> DedupOutcome {
    if incoming.is_empty() {
        return DedupOutcome {
            to_append: Vec::new(),
            duplicate_count: 0,
        };
    }

    if existing.is_empty() {
        let mut out = incoming;
        for (idx, msg) in out.iter_mut().enumerate() {
            msg.seq = (idx as u64) + 1;
        }
        return DedupOutcome {
            to_append: out,
            duplicate_count: 0,
        };
    }

    let last_seq = existing.last().map(|m| m.seq).unwrap_or(0);
    let has_synthetic_ids = existing.iter().any(uses_synthetic_id)
        || incoming.iter().any(uses_synthetic_id);

    // Fast path 1: Only when every message carries an authoritative server ID (e.g. Bot API).
    if !has_synthetic_ids {
        let known_ids: HashSet<&str> = existing.iter().map(|m| m.id.as_str()).collect();
        let total = incoming.len();
        let mut to_append = Vec::new();
        let mut next_seq = last_seq + 1;
        for mut msg in incoming {
            if !known_ids.contains(msg.id.as_str()) {
                msg.seq = next_seq;
                next_seq += 1;
                to_append.push(msg);
            }
        }
        let duplicate_count = total - to_append.len();
        return DedupOutcome {
            to_append,
            duplicate_count,
        };
    }

    // Path 2: Anchor Alignment for TXT / cross-source sequences.
    // Check if incoming is a superset re-export (e.g. full TXT re-export starting from message 1)
    // or an incremental tail window.
    let existing_fps: Vec<[u8; 32]> = existing
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();
    let incoming_fps: Vec<[u8; 32]> = incoming
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();

    // Find where the tail anchor of `existing` finishes inside `incoming`.
    if let Some(resume_idx) = find_anchor_cut(&existing_fps, &incoming_fps) {
        let duplicate_count = resume_idx;
        let mut to_append: Vec<MessageRecord> = incoming.into_iter().skip(resume_idx).collect();
        for (i, msg) in to_append.iter_mut().enumerate() {
            msg.seq = last_seq + (i as u64) + 1;
        }
        return DedupOutcome {
            to_append,
            duplicate_count,
        };
    }

    // Fallback: if `incoming` is completely newer than the last existing timestamp, append all.
    let last_ts = existing.last().unwrap().timestamp;
    let first_in_ts = incoming.first().unwrap().timestamp;
    if first_in_ts > last_ts {
        let mut to_append = incoming;
        for (i, msg) in to_append.iter_mut().enumerate() {
            msg.seq = last_seq + (i as u64) + 1;
        }
        return DedupOutcome {
            to_append,
            duplicate_count: 0,
        };
    }

    // If `incoming` is strictly older or already contained inside `existing`, filter out only
    // messages after `last_ts` to prevent duplicate corruption.
    let total = incoming.len();
    let mut to_append: Vec<MessageRecord> = incoming
        .into_iter()
        .filter(|m| m.timestamp > last_ts)
        .collect();
    for (i, msg) in to_append.iter_mut().enumerate() {
        msg.seq = last_seq + (i as u64) + 1;
    }
    let duplicate_count = total - to_append.len();
    DedupOutcome {
        to_append,
        duplicate_count,
    }
}

/// Locate the index in `incoming_fps` immediately AFTER the matched tail of `existing_fps`.
fn find_anchor_cut(existing_fps: &[[u8; 32]], incoming_fps: &[[u8; 32]]) -> Option<usize> {
    let anchor_len = existing_fps.len().min(DEFAULT_ANCHOR_WINDOW);
    let anchor = &existing_fps[existing_fps.len() - anchor_len..];

    // 1. Try exact suffix-of-existing matching inside incoming (searching from right to left so
    //    repeated phrases match the latest occurrence, preserving consecutive duplicates after cut).
    for win in (1..=anchor.len()).rev() {
        let suffix = &anchor[anchor.len() - win..];
        // Require either win >= 3, or win == existing_fps.len() (for tiny 1-2 message chats),
        // or exact prefix match at index 0 of incoming.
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
        if &anchor[anchor.len() - win..] == &incoming_fps[..win] {
            return Some(win);
        }
    }

    // 3. Fault-tolerant LCS alignment: handles unsent messages removed from later exports.
    //    Slide a window of size `w` (approx `anchor.len()`) across `incoming_fps` and accept
    //    the rightmost alignment with >= 75% LCS similarity (minimum 3 matched messages).
    if anchor.len() >= 4 && incoming_fps.len() >= 3 {
        let win = anchor.len().min(incoming_fps.len());
        let min_score = ((win * 3).div_ceil(4)).max(3);
        let mut best: Option<(usize, usize)> = None; // (score, end_idx)

        for start in 0..=incoming_fps.len() - win {
            let slice = &incoming_fps[start..start + win];
            let (score, last_matched_offset) = lcs_score_and_end(&anchor[anchor.len() - win..], slice);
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
fn lcs_score_and_end(a: &[[u8; 32]], b: &[[u8; 32]]) -> (usize, usize) {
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
    let score = dp[n][m];
    if score == 0 {
        return (0, 0);
    }
    // Backtrack to find the highest index in `b` participating in the optimal LCS
    let mut i = n;
    let mut j = m;
    let mut max_j = 0;
    while i > 0 && j > 0 {
        if a[i - 1] == b[j - 1] {
            if max_j == 0 {
                max_j = j;
            }
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    (score, max_j)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use glb_model::{FORMAT_VERSION, MessageType, Sender, TimestampPrecision};

    fn mk_txt_msg(seq: u64, time: &str, sender: &str, text: &str) -> MessageRecord {
        MessageRecord {
            format_version: FORMAT_VERSION,
            id: format!("msg_{seq}"),
            chat_id: "chat_1".into(),
            seq,
            timestamp: DateTime::parse_from_rfc3339(time).unwrap(),
            timestamp_precision: TimestampPrecision::Minute,
            sender: Sender {
                id: format!("txt:{sender}"),
                display_name: sender.into(),
            },
            msg_type: MessageType::Text,
            text: Some(text.into()),
            media: None,
            reply_to: None,
            unsent: false,
            edited: false,
            reactions: vec![],
            source: MessageSource::TxtImport,
            raw: None,
        }
    }

    #[test]
    fn preserves_consecutive_identical_messages_after_anchor() {
        let existing = vec![
            mk_txt_msg(1, "2026-12-14T13:01:00+08:00", "Alice", "請問在嗎"),
            mk_txt_msg(2, "2026-12-14T13:02:00+08:00", "Bob", "在"),
            mk_txt_msg(3, "2026-12-14T13:03:00+08:00", "Alice", "好"),
        ];

        // Later export: Alice sent a SECOND "好" in the very same minute 13:03, plus "謝謝"!
        let incoming = vec![
            mk_txt_msg(1, "2026-12-14T13:01:00+08:00", "Alice", "請問在嗎"),
            mk_txt_msg(2, "2026-12-14T13:02:00+08:00", "Bob", "在"),
            mk_txt_msg(3, "2026-12-14T13:03:00+08:00", "Alice", "好"),
            mk_txt_msg(4, "2026-12-14T13:03:00+08:00", "Alice", "好"),
            mk_txt_msg(5, "2026-12-14T13:04:00+08:00", "Alice", "謝謝"),
        ];

        let res = align_and_dedup(&existing, incoming);
        assert_eq!(res.duplicate_count, 3);
        assert_eq!(res.to_append.len(), 2);
        assert_eq!(res.to_append[0].text.as_deref(), Some("好"));
        assert_eq!(res.to_append[0].seq, 4);
        assert_eq!(res.to_append[1].text.as_deref(), Some("謝謝"));
        assert_eq!(res.to_append[1].seq, 5);
    }

    #[test]
    fn tolerates_unsent_message_gap_in_anchor() {
        let existing = vec![
            mk_txt_msg(1, "2026-12-14T10:00:00+08:00", "Alice", "m1"),
            mk_txt_msg(2, "2026-12-14T10:01:00+08:00", "Bob", "m2_later_unsent"),
            mk_txt_msg(3, "2026-12-14T10:02:00+08:00", "Alice", "m3"),
            mk_txt_msg(4, "2026-12-14T10:03:00+08:00", "Bob", "m4"),
        ];

        // Re-exported after Bob unsent m2, with m5 added at the end
        let incoming = vec![
            mk_txt_msg(1, "2026-12-14T10:00:00+08:00", "Alice", "m1"),
            mk_txt_msg(2, "2026-12-14T10:02:00+08:00", "Alice", "m3"),
            mk_txt_msg(3, "2026-12-14T10:03:00+08:00", "Bob", "m4"),
            mk_txt_msg(4, "2026-12-14T10:05:00+08:00", "Alice", "m5_new"),
        ];

        let res = align_and_dedup(&existing, incoming);
        assert_eq!(res.to_append.len(), 1);
        assert_eq!(res.to_append[0].text.as_deref(), Some("m5_new"));
        assert_eq!(res.to_append[0].seq, 5);
    }

    #[test]
    fn dedups_chrome_ext_dom_resync_with_synthetic_ids() {
        let mut m1 = mk_txt_msg(1, "2026-12-16T17:00:00+08:00", "Alice", "hello");
        m1.source = MessageSource::ChromeExt;
        m1.id = "msg_dom_1_1_a".into();
        let mut m2 = mk_txt_msg(2, "2026-12-16T17:11:00+08:00", "Bob", "world");
        m2.source = MessageSource::ChromeExt;
        m2.id = "msg_dom_2_2_b".into();

        let existing = vec![m1.clone(), m2.clone()];

        // Second sync sees the same 2 messages (with different synthetic IDs) + 1 new message
        let mut i1 = m1;
        i1.id = "msg_dom_1_99_a".into();
        let mut i2 = m2;
        i2.id = "msg_dom_2_100_b".into();
        let mut i3 = mk_txt_msg(3, "2026-12-17T15:12:00+08:00", "Alice", "new msg");
        i3.source = MessageSource::ChromeExt;
        i3.id = "msg_dom_3_101_a".into();

        let res = align_and_dedup(&existing, vec![i1, i2, i3]);
        assert_eq!(res.duplicate_count, 2);
        assert_eq!(res.to_append.len(), 1);
        assert_eq!(res.to_append[0].text.as_deref(), Some("new msg"));
        assert_eq!(res.to_append[0].seq, 3);
    }
}
