//! Anchor Alignment & Fault-Tolerant Incremental Deduplication Engine (`glb-dedup`).
//!
//! Aligns newly collected or imported message sequences against the tail of canonical
//! `messages.jsonl` history, supporting:
//! - Exact ID deduplication when authoritative server message IDs exist.
//! - Minute-precision fingerprint alignment across TXT imports, DOM captures, and Fiber records.
//! - Preservation of consecutive identical messages (e.g. two `"好"` in the same minute).
//! - Fault-tolerant LCS overlap matching and **automatic detection of unsent messages** (preserving
//!   previously backed-up content while marking `newly_unsent_seqs`).

use glb_model::{MessageRecord, MessageSource, MessageType};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const DEFAULT_ANCHOR_WINDOW: usize = 30;

#[derive(Debug, Clone)]
pub struct DedupOutcome {
    pub to_append: Vec<MessageRecord>,
    pub duplicate_count: usize,
    /// `seq` numbers in `existing` that were previously backed up intact and later unsent in LINE.
    pub newly_unsent_seqs: Vec<u64>,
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
    // In cross-source mode, manually attaching media to a text/filename line upgrades `msg_type`
    // (e.g. Text -> Image); omitting `msg_type` when non-system `norm_text` is non-empty keeps
    // subsequent `.txt` re-imports aligned without breaking empty-text media distinction.
    if !cross_source_txt || msg.msg_type == MessageType::System || norm_text.is_empty() {
        hasher.update(msg.msg_type.as_str().as_bytes());
    }
    hasher.update(b"|");
    hasher.update(norm_text.as_bytes());
    hasher.finalize().into()
}

fn normalize_text(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_string()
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
    let has_unsent_notice = incoming.iter().any(is_unsent_system_notice);
    find_anchor_cut(&existing_fps, &incoming_fps, has_unsent_notice).is_some()
}

fn uses_synthetic_id(msg: &MessageRecord) -> bool {
    msg.source == MessageSource::TxtImport
        || msg.id.starts_with("msg_txt_")
        || msg.id.starts_with("msg_dom_")
        || msg.id.starts_with("msg_")
}

/// Align `incoming` messages against `existing` canonical history and return only new messages
/// with monotonically assigned `seq` numbers, plus any `newly_unsent_seqs` detected in `existing`.
pub fn align_and_dedup(existing: &[MessageRecord], incoming: Vec<MessageRecord>) -> DedupOutcome {
    if incoming.is_empty() {
        return DedupOutcome {
            to_append: Vec::new(),
            duplicate_count: 0,
            newly_unsent_seqs: Vec::new(),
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
            newly_unsent_seqs: Vec::new(),
        };
    }

    let last_seq = existing.last().map(|m| m.seq).unwrap_or(0);
    let has_synthetic_ids =
        existing.iter().any(uses_synthetic_id) || incoming.iter().any(uses_synthetic_id);
    let incoming_is_bot = incoming.iter().all(|m| m.source == MessageSource::Bot);

    // Fast path 1: Webhook Bot deliveries (single/batch events with authoritative server IDs).
    if !has_synthetic_ids && incoming_is_bot {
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
            newly_unsent_seqs: Vec::new(),
        };
    }

    // Path 2: Windowed Anchor Alignment (handles TXT, ChromeExt DOM, and ChromeExt React Fiber IDs,
    // plus detects messages in the anchor window that were later unsent!).
    let existing_fps: Vec<[u8; 32]> = existing
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();
    let incoming_fps: Vec<[u8; 32]> = incoming
        .iter()
        .map(|m| message_fingerprint(m, true))
        .collect();
    let has_unsent_notice = incoming.iter().any(is_unsent_system_notice);

    let known_authoritative_ids: HashSet<&str> = existing
        .iter()
        .filter(|m| !uses_synthetic_id(m))
        .map(|m| m.id.as_str())
        .collect();

    if let Some(resume_idx) = find_anchor_cut(&existing_fps, &incoming_fps, has_unsent_notice) {
        let newly_unsent_seqs =
            detect_unsent_in_anchor(existing, &existing_fps, &incoming, &incoming_fps);
        let total_in = incoming.len();
        let mut to_append: Vec<MessageRecord> = incoming
            .into_iter()
            .skip(resume_idx)
            .filter(|m| uses_synthetic_id(m) || !known_authoritative_ids.contains(m.id.as_str()))
            .collect();
        for (i, msg) in to_append.iter_mut().enumerate() {
            msg.seq = last_seq + (i as u64) + 1;
        }
        let duplicate_count = total_in.saturating_sub(to_append.len());
        return DedupOutcome {
            to_append,
            duplicate_count,
            newly_unsent_seqs,
        };
    }

    // Fallback: if `incoming` is completely newer than the last existing timestamp, append all.
    let last_ts = existing.last().unwrap().timestamp;
    let first_in_ts = incoming.first().unwrap().timestamp;
    if first_in_ts > last_ts {
        let mut to_append: Vec<MessageRecord> = incoming
            .into_iter()
            .filter(|m| uses_synthetic_id(m) || !known_authoritative_ids.contains(m.id.as_str()))
            .collect();
        for (i, msg) in to_append.iter_mut().enumerate() {
            msg.seq = last_seq + (i as u64) + 1;
        }
        return DedupOutcome {
            to_append,
            duplicate_count: 0,
            newly_unsent_seqs: Vec::new(),
        };
    }

    // Strictly older or already contained inside `existing`
    let total = incoming.len();
    let mut to_append: Vec<MessageRecord> = incoming
        .into_iter()
        .filter(|m| {
            m.timestamp > last_ts
                && (uses_synthetic_id(m) || !known_authoritative_ids.contains(m.id.as_str()))
        })
        .collect();
    for (i, msg) in to_append.iter_mut().enumerate() {
        msg.seq = last_seq + (i as u64) + 1;
    }
    let duplicate_count = total - to_append.len();
    DedupOutcome {
        to_append,
        duplicate_count,
        newly_unsent_seqs: Vec::new(),
    }
}

/// Detect messages in `existing`'s tail anchor window that disappeared from `incoming` due to
/// LINE's Unsend feature, without false positives across TXT/DOM format differences.
fn detect_unsent_in_anchor(
    existing: &[MessageRecord],
    existing_fps: &[[u8; 32]],
    incoming: &[MessageRecord],
    incoming_fps: &[[u8; 32]],
) -> Vec<u64> {
    let anchor_len = existing.len().min(DEFAULT_ANCHOR_WINDOW);
    let anchor_offset = existing.len() - anchor_len;
    let anchor_msgs = &existing[anchor_offset..];
    let anchor_fps = &existing_fps[anchor_offset..];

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

        // Guard against cross-source formatting differences (e.g. TXT "a.pdf" vs DOM "a.pdf (12 KB)"):
        // Only flag if both came from the same collector source OR an explicit unsent notice exists,
        // and no non-matched message of the same (minute, sender, msg_type) sits in that incoming span.
        let msg_minute = msg.timestamp.format("%Y-%m-%dT%H:%M").to_string();
        let search_end = if is_bracketed_gap {
            (last_b + 1).min(incoming.len())
        } else {
            incoming.len()
        };
        let has_formatting_twin = incoming[first_b..search_end].iter().any(|inc| {
            inc.msg_type == msg.msg_type
                && inc.sender.display_name.trim() == msg.sender.display_name.trim()
                && inc.timestamp.format("%Y-%m-%dT%H:%M").to_string() == msg_minute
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
fn find_anchor_cut(
    existing_fps: &[[u8; 32]],
    incoming_fps: &[[u8; 32]],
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
        if &anchor[anchor.len() - win..] == &incoming_fps[..win] {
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
fn lcs_score_and_end(a: &[[u8; 32]], b: &[[u8; 32]]) -> (usize, usize) {
    let pairs = lcs_matched_pairs(a, b);
    let score = pairs.len();
    let max_j = pairs.last().map(|(_, b_idx)| b_idx + 1).unwrap_or(0);
    (score, max_j)
}

/// Compute ordered `(a_idx, b_idx)` index pairs forming an optimal Longest Common Subsequence.
fn lcs_matched_pairs(a: &[[u8; 32]], b: &[[u8; 32]]) -> Vec<(usize, usize)> {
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
    fn tolerates_unsent_message_gap_in_anchor_and_flags_unsent_seq() {
        let existing = vec![
            mk_txt_msg(1, "2026-12-14T10:00:00+08:00", "Alice", "m1"),
            mk_txt_msg(2, "2026-12-14T10:01:00+08:00", "Bob", "m2_later_unsent"),
            mk_txt_msg(3, "2026-12-14T10:02:00+08:00", "Alice", "m3"),
            mk_txt_msg(4, "2026-12-14T10:03:00+08:00", "Bob", "m4"),
        ];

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
        assert_eq!(res.newly_unsent_seqs, vec![2]);
    }

    #[test]
    fn detects_tail_unsent_message_when_line_shows_unsent_notice() {
        let mut m1 = mk_txt_msg(1, "2026-12-16T17:00:00+08:00", "Alice", "在嗎");
        m1.source = MessageSource::ChromeExt;
        let mut m2 = mk_txt_msg(2, "2026-12-16T17:01:00+08:00", "Bob", "傳錯機密訊息");
        m2.source = MessageSource::ChromeExt;

        let existing = vec![m1.clone(), m2];

        // Bob immediately unsends m2; next DOM sync sees m1 + System("Bob已收回訊息")
        let mut sys = mk_txt_msg(2, "2026-12-16T17:01:00+08:00", "System", "Bob已收回訊息");
        sys.source = MessageSource::ChromeExt;
        sys.msg_type = MessageType::System;

        let res = align_and_dedup(&existing, vec![m1, sys]);
        assert_eq!(res.newly_unsent_seqs, vec![2]);
        assert_eq!(res.to_append.len(), 1);
        assert_eq!(res.to_append[0].msg_type, MessageType::System);
    }

    #[test]
    fn dedups_chrome_ext_dom_resync_and_fiber_server_id_upgrade() {
        let mut m1 = mk_txt_msg(1, "2026-12-16T17:00:00+08:00", "Alice", "hello");
        m1.source = MessageSource::ChromeExt;
        m1.id = "msg_dom_1_1_a".into();
        let mut m2 = mk_txt_msg(2, "2026-12-16T17:11:00+08:00", "Bob", "world");
        m2.source = MessageSource::ChromeExt;
        m2.id = "msg_dom_2_2_b".into();

        let existing = vec![m1.clone(), m2.clone()];

        // Upgraded sync now extracts authoritative React Fiber IDs (`line_*`) with millisecond precision!
        let mut i1 = m1;
        i1.id = "line_50001".into();
        i1.timestamp = DateTime::parse_from_rfc3339("2026-12-16T17:00:42.123+08:00").unwrap();
        let mut i2 = m2;
        i2.id = "line_50002".into();
        i2.timestamp = DateTime::parse_from_rfc3339("2026-12-16T17:11:09.800+08:00").unwrap();
        let mut i3 = mk_txt_msg(3, "2026-12-17T15:12:05.500+08:00", "Alice", "new msg");
        i3.source = MessageSource::ChromeExt;
        i3.id = "line_50003".into();

        let res = align_and_dedup(&existing, vec![i1, i2, i3]);
        assert_eq!(res.duplicate_count, 2);
        assert_eq!(res.to_append.len(), 1);
        assert_eq!(res.to_append[0].text.as_deref(), Some("new msg"));
        assert_eq!(res.to_append[0].seq, 3);
        assert!(res.newly_unsent_seqs.is_empty());
    }
}
