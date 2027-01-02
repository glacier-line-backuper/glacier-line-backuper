use super::*;
use chrono::DateTime;
use glb_model::{FORMAT_VERSION, MessageType, Sender, TimestampPrecision};

fn mk_txt_msg(seq: u64, time: &str, sender: &str, text: &str) -> MessageRecord {
    MessageRecord {
        more: Default::default(),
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
        deleted_at: None,
        readings: Vec::new(),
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

fn texts(messages: &[MessageRecord]) -> Vec<&str> {
    messages
        .iter()
        .map(|m| m.text.as_deref().unwrap())
        .collect()
}

fn mk_dom_msg(seq: u64, time: &str, sender: &str, text: &str) -> MessageRecord {
    let mut m = mk_txt_msg(seq, time, sender, text);
    m.id = format!("line_{seq}00000");
    m.source = MessageSource::ChromeExt;
    m
}

#[test]
fn txt_import_backfills_history_older_than_the_collector() {
    let existing = vec![
        mk_dom_msg(1, "2026-12-20T10:00:12+08:00", "Alice", "recent 1"),
        mk_dom_msg(2, "2026-12-20T10:05:40+08:00", "Bob", "recent 2"),
    ];
    let incoming = vec![
        mk_txt_msg(1, "2024-01-01T09:00:00+08:00", "Alice", "old 1"),
        mk_txt_msg(2, "2025-06-01T09:00:00+08:00", "Bob", "old 2"),
        mk_txt_msg(3, "2026-12-20T10:00:00+08:00", "Alice", "recent 1"),
        mk_txt_msg(4, "2026-12-20T10:05:00+08:00", "Bob", "recent 2"),
        mk_txt_msg(5, "2026-12-20T10:09:00+08:00", "Bob", "newer"),
    ];
    let res = align_and_dedup(&existing, incoming);
    let backfill: Vec<_> = res
        .to_backfill
        .iter()
        .map(|(p, m)| (*p, m.text.as_deref().unwrap()))
        .collect();
    assert_eq!(backfill, vec![(0, "old 1"), (0, "old 2")]);
    assert_eq!(texts(&res.to_append), vec!["newer"]);
    assert_eq!(res.duplicate_count, 2);
}

#[test]
fn txt_import_fills_a_logout_gap_in_the_middle() {
    let existing = vec![
        mk_dom_msg(1, "2026-12-01T10:00:00+08:00", "Alice", "before"),
        mk_dom_msg(2, "2026-12-20T10:00:00+08:00", "Bob", "after"),
    ];
    let incoming = vec![
        mk_txt_msg(1, "2026-12-01T10:00:00+08:00", "Alice", "before"),
        mk_txt_msg(2, "2026-12-10T10:00:00+08:00", "Alice", "during logout"),
        mk_txt_msg(3, "2026-12-20T10:00:00+08:00", "Bob", "after"),
    ];
    let res = align_and_dedup(&existing, incoming);
    assert_eq!(res.to_backfill.len(), 1);
    assert_eq!(res.to_backfill[0].0, 1);
    assert!(res.to_append.is_empty());
}

#[test]
fn txt_import_with_systematic_mismatch_does_not_duplicate_the_chat() {
    // Same conversation, but every timestamp is shifted by an hour (wrong time zone).
    let existing: Vec<_> = (0..10)
        .map(|i| {
            mk_dom_msg(
                i + 1,
                &format!("2026-12-20T10:{:02}:00+08:00", i * 5),
                "Alice",
                &format!("m{i}"),
            )
        })
        .collect();
    let incoming: Vec<_> = (0..10)
        .map(|i| {
            mk_txt_msg(
                i + 1,
                &format!("2026-12-20T10:{:02}:00+08:00", i * 5 + 1),
                "Alice",
                &format!("m{i}"),
            )
        })
        .collect();
    let res = align_and_dedup(&existing, incoming);
    assert!(res.to_backfill.is_empty());
    // Only the message after the end of the stored period cannot be told apart from a new one.
    assert_eq!(res.to_append.len(), 1);
}

#[test]
fn formatting_and_offset_differences_are_duplicates() {
    let mut photo = mk_dom_msg(1, "2026-12-20T10:00:30+08:00", "Alice", "圖片");
    photo.msg_type = MessageType::Image;
    let mut file = mk_dom_msg(2, "2026-12-20T10:01:30+08:00", "Alice", "a.pdf (12 KB)");
    file.msg_type = MessageType::File;
    let mut photo_txt = mk_txt_msg(1, "2026-12-20T02:00:00+00:00", "Alice", "[照片]");
    photo_txt.msg_type = MessageType::Image;
    let mut file_txt = mk_txt_msg(2, "2026-12-20T02:01:00+00:00", "Alice", "a.pdf");
    file_txt.msg_type = MessageType::File;

    let res = align_and_dedup(&[photo, file], vec![photo_txt, file_txt]);
    assert_eq!(res.duplicate_count, 2);
    assert!(res.to_append.is_empty() && res.to_backfill.is_empty());
}

#[test]
fn capture_without_anchor_keeps_new_messages_of_the_last_minute() {
    let existing = vec![mk_txt_msg(
        1,
        "2026-12-20T10:00:00+08:00",
        "Alice",
        "stored",
    )];
    let incoming = vec![
        mk_dom_msg(1, "2026-12-20T09:59:00+08:00", "Bob", "earlier"),
        mk_dom_msg(2, "2026-12-20T10:00:20+08:00", "Alice", "stored"),
        mk_dom_msg(3, "2026-12-20T10:00:50+08:00", "Bob", "same minute"),
        mk_dom_msg(4, "2026-12-20T10:07:00+08:00", "Bob", "later"),
    ];
    let res = align_and_dedup(&existing, incoming);
    assert_eq!(texts(&res.to_append), vec!["same minute", "later"]);
    assert_eq!(res.appended_from, vec![2, 3]);
}

#[test]
fn sender_alias_or_fiber_timestamp_upgrade_is_not_false_unsent() {
    let existing = vec![
        mk_dom_msg(1, "2026-12-24T16:46:00+08:00", "劉啟祥", "矽谷戰神回台了"),
        // Stored earlier with DOM-inherited 16:46 instead of true Fiber 17:18:
        mk_dom_msg(
            2,
            "2026-12-24T16:46:00+08:00",
            "CT Yeh",
            "都是token燒出來的",
        ),
        mk_dom_msg(3, "2026-12-24T17:18:00+08:00", "CT Yeh", "居然看到野生吉姆"),
        // Stored earlier under fallback self label "本人":
        mk_dom_msg(4, "2026-12-24T17:20:00+08:00", "本人", "麥當勞環中餐廳"),
        mk_dom_msg(5, "2026-12-24T17:23:00+08:00", "Jing-yao", "之前是說新創"),
    ];
    let incoming = vec![
        mk_dom_msg(1, "2026-12-24T16:46:12+08:00", "劉啟祥", "矽谷戰神回台了"),
        mk_dom_msg(
            2,
            "2026-12-24T17:18:03+08:00",
            "CT Yeh",
            "都是token燒出來的",
        ),
        mk_dom_msg(3, "2026-12-24T17:18:45+08:00", "CT Yeh", "居然看到野生吉姆"),
        mk_dom_msg(4, "2026-12-24T17:20:10+08:00", "陳小華", "麥當勞環中餐廳"),
        mk_dom_msg(5, "2026-12-24T17:23:05+08:00", "Jing-yao", "之前是說新創"),
    ];
    let res = align_and_dedup(&existing, incoming);
    assert!(
        res.newly_unsent_seqs.is_empty(),
        "upgraded timestamp/self-name must not flag unsent: {:?}",
        res.newly_unsent_seqs
    );
    assert!(res.to_append.is_empty());
}

#[test]
fn deduplicates_duplicate_authoritative_bot_ids_within_same_batch() {
    let mut b1 = mk_dom_msg(1, "2026-12-25T10:00:00+08:00", "User A", "hello");
    b1.id = "line_90001".into();
    b1.source = MessageSource::Bot;
    let b1_dup = b1.clone();
    let mut b2 = mk_dom_msg(2, "2026-12-25T10:00:02+08:00", "User B", "world");
    b2.id = "line_90002".into();
    b2.source = MessageSource::Bot;

    // 1) Empty existing history: duplicate ID inside the very first batch must still be dropped.
    let first = align_and_dedup(&[], vec![b1.clone(), b1_dup, b2.clone()]);
    assert_eq!(first.to_append.len(), 2);
    assert_eq!(first.appended_from, vec![0, 2]);
    assert_eq!(first.duplicate_count, 1);

    // 2) Non-empty existing history: both existing IDs and intra-batch duplicate IDs are dropped.
    let mut b3 = mk_dom_msg(3, "2026-12-25T10:00:05+08:00", "User A", "next");
    b3.id = "line_90003".into();
    b3.source = MessageSource::Bot;
    let second = align_and_dedup(&first.to_append, vec![b1, b3.clone(), b3, b2]);
    assert_eq!(second.to_append.len(), 1);
    assert_eq!(second.to_append[0].id, "line_90003");
    assert_eq!(second.to_append[0].seq, 3);
    assert_eq!(second.appended_from, vec![1]);
    assert_eq!(second.duplicate_count, 3);
}

#[test]
fn gap_bridge_requires_both_boundary_anchors_not_just_time_span() {
    use crate::{has_anchor_overlap, is_gap_bridged_by_slice};

    let pre = mk_dom_msg(1, "2026-12-20T10:00:35+08:00", "Alice", "pre-gap anchor");
    let post = mk_dom_msg(2, "2026-12-24T14:30:18+08:00", "Bob", "post-gap anchor");
    let existing = vec![pre.clone(), post.clone()];

    // Empty incoming capture never overlaps non-empty history:
    assert!(!has_anchor_overlap(&existing, &[]));
    // Earlier timestamp WITHOUT matching content or server-ID anchor must NOT count as anchor overlap:
    let unanchored_early = vec![mk_dom_msg(
        99,
        "2026-12-20T10:00:00+08:00",
        "Bob",
        "completely different message in same minute",
    )];
    assert!(!has_anchor_overlap(
        std::slice::from_ref(&pre),
        &unanchored_early
    ));

    // 1) Imported TXT covering 12-19 .. 12-25 from wrong chat / missing anchors -> NOT bridged!
    let wrong_span = vec![
        mk_txt_msg(1, "2026-12-19T09:00:00+08:00", "Mallory", "unrelated early"),
        mk_txt_msg(2, "2026-12-25T18:00:00+08:00", "Mallory", "unrelated late"),
    ];
    assert!(!is_gap_bridged_by_slice(
        &existing,
        &wrong_span,
        pre.timestamp,
        post.timestamp
    ));

    // 2) Truncated TXT matching pre-gap anchor only (missing post-gap anchor) -> NOT bridged!
    let half_bridge = vec![
        mk_txt_msg(1, "2026-12-20T10:00:00+08:00", "Alice", "pre-gap anchor"),
        mk_txt_msg(2, "2026-12-22T12:00:00+08:00", "Alice", "middle"),
    ];
    assert!(!is_gap_bridged_by_slice(
        &existing,
        &half_bridge,
        pre.timestamp,
        post.timestamp
    ));

    // 3) Genuine TXT matching BOTH pre-gap and post-gap anchors -> bridged!
    let full_bridge = vec![
        mk_txt_msg(1, "2026-12-20T10:00:00+08:00", "Alice", "pre-gap anchor"),
        mk_txt_msg(2, "2026-12-22T12:00:00+08:00", "Alice", "recovered middle"),
        mk_txt_msg(3, "2026-12-24T14:30:00+08:00", "Bob", "post-gap anchor"),
    ];
    assert!(is_gap_bridged_by_slice(
        &existing,
        &full_bridge,
        pre.timestamp,
        post.timestamp
    ));
}

#[test]
fn txt_backfill_with_self_alias_or_upgraded_authoritative_id_stores_middle_and_never_duplicates() {
    use crate::{is_gap_bridged_by_slice, merge_history_slice};

    // Bug 1 reproduction: existing backup used fallback self name "本人", while TXT export uses
    // real display name "陳小華". `merge_txt` MUST actually backfill the missing middle message
    // AND `is_gap_bridged_by_slice` must agree with `merge_txt`!
    let pre = mk_dom_msg(1, "2026-12-20T10:00:35+08:00", "本人", "出門了");
    let post = mk_dom_msg(2, "2026-12-24T14:30:18+08:00", "本人", "到家了");
    let existing = vec![pre.clone(), post.clone()];

    let txt_incoming = vec![
        mk_txt_msg(1, "2026-12-20T10:00:00+08:00", "陳小華", "出門了"),
        mk_txt_msg(
            2,
            "2026-12-22T12:00:00+08:00",
            "陳小華",
            "這則在缺口中不能漏掉",
        ),
        mk_txt_msg(3, "2026-12-24T14:30:00+08:00", "陳小華", "到家了"),
    ];
    let merged = align_and_dedup(&existing, txt_incoming.clone());
    assert_eq!(
        merged.to_backfill.len(),
        1,
        "middle message must actually be backfilled when sender is 本人 vs real name"
    );
    assert_eq!(
        merged.to_backfill[0].1.text.as_deref(),
        Some("這則在缺口中不能漏掉")
    );
    assert!(is_gap_bridged_by_slice(
        &existing,
        &txt_incoming,
        pre.timestamp,
        post.timestamp
    ));

    // Bug 5 reproduction: deep-scroll backfill encounters an existing message (`line_200000`)
    // whose Fiber timestamp or extracted Flex text changed since initial DOM capture — must NOT
    // write a duplicate record!
    let mut post_upgraded = post.clone();
    post_upgraded.timestamp = DateTime::parse_from_rfc3339("2026-12-24T14:35:09+08:00").unwrap();
    post_upgraded.text = Some("到家了（完整卡片文字）".into());
    let mut gap_dom = mk_dom_msg(55, "2026-12-22T09:15:00+08:00", "Alice", "補回的圖片");
    gap_dom.msg_type = MessageType::Image;

    let deep_outcome = merge_history_slice(&existing, vec![pre.clone(), gap_dom, post_upgraded]);
    assert_eq!(deep_outcome.to_backfill.len(), 1);
    assert_eq!(deep_outcome.backfilled_from, vec![1]);
    assert!(deep_outcome.to_append.is_empty());
    assert_eq!(deep_outcome.duplicate_count, 2);

    // Bug 12 verification: 5,000 stored x 5,000 incoming mismatched messages must complete in
    // linear O(N + M) time, never quadratic O(N * M); the limit leaves room for a busy machine.
    let base_ts = DateTime::parse_from_rfc3339("2026-01-01T00:00:00+08:00").unwrap();
    let big_existing: Vec<_> = (0..5_000u64)
        .map(|i| {
            let mut m = pre.clone();
            m.id = format!("msg_ex_{i}");
            m.seq = i + 1;
            m.timestamp = base_ts + chrono::Duration::minutes(i as i64);
            m.text = Some(format!("ex_{i}"));
            m
        })
        .collect();
    let big_incoming: Vec<_> = (0..5_000u64)
        .map(|i| {
            let mut m = pre.clone();
            m.id = format!("msg_in_{i}");
            m.source = MessageSource::TxtImport;
            m.seq = i + 1;
            m.timestamp = base_ts + chrono::Duration::minutes(i as i64);
            m.sender.display_name = "Other".into();
            m.text = Some(format!("in_{i}"));
            m
        })
        .collect();
    let start = std::time::Instant::now();
    assert!(!is_gap_bridged_by_slice(
        &big_existing,
        &big_incoming,
        big_existing[100].timestamp,
        big_existing[4_000].timestamp,
    ));
    assert!(
        start.elapsed().as_millis() < 1500,
        "expected linear O(N+M) runtime, took {:?}",
        start.elapsed()
    );
}

#[test]
fn the_same_words_from_another_person_are_not_a_duplicate() {
    // Stored: Alice and Bob talk, and Alice says "好" at 10:05.
    let existing = vec![
        mk_dom_msg(1, "2026-12-15T10:03:00+08:00", "Alice", "要不要去吃飯"),
        mk_dom_msg(2, "2026-12-15T10:04:00+08:00", "Bob", "幾點"),
        mk_dom_msg(3, "2026-12-15T10:05:00+08:00", "Alice", "好"),
        mk_dom_msg(4, "2026-12-15T10:09:00+08:00", "Alice", "走吧"),
    ];
    // The export also has Bob's "好" of the same minute, which the backup had missed.
    let incoming = vec![
        mk_txt_msg(0, "2026-12-15T10:03:00+08:00", "Alice", "要不要去吃飯"),
        mk_txt_msg(0, "2026-12-15T10:04:00+08:00", "Bob", "幾點"),
        mk_txt_msg(0, "2026-12-15T10:05:00+08:00", "Bob", "好"),
        mk_txt_msg(0, "2026-12-15T10:05:00+08:00", "Alice", "好"),
        mk_txt_msg(0, "2026-12-15T10:09:00+08:00", "Alice", "走吧"),
    ];
    let out = align_and_dedup(&existing, incoming);
    let added: Vec<_> = out
        .to_backfill
        .iter()
        .map(|(_, m)| (m.sender.display_name.as_str(), m.text.as_deref().unwrap()))
        .collect();
    assert_eq!(added, [("Bob", "好")]);
    assert_eq!(out.duplicate_count, 4);

    // Without Alice's own "好" in the export, Bob's must still not be taken for hers.
    let incoming = vec![
        mk_txt_msg(0, "2026-12-15T10:03:00+08:00", "Alice", "要不要去吃飯"),
        mk_txt_msg(0, "2026-12-15T10:04:00+08:00", "Bob", "幾點"),
        mk_txt_msg(0, "2026-12-15T10:05:00+08:00", "Bob", "好"),
        mk_txt_msg(0, "2026-12-15T10:09:00+08:00", "Alice", "走吧"),
    ];
    let out = align_and_dedup(&existing, incoming);
    assert_eq!(out.to_backfill.len(), 1);
    assert_eq!(out.to_backfill[0].1.sender.display_name, "Bob");
}

#[test]
fn one_person_under_two_names_is_still_a_duplicate() {
    // The collector records the user as "本人", a TXT export under the profile name.
    let existing = vec![
        mk_dom_msg(1, "2026-12-15T10:03:00+08:00", "Alice", "要不要去吃飯"),
        mk_dom_msg(2, "2026-12-15T10:04:00+08:00", "本人", "好"),
        mk_dom_msg(3, "2026-12-15T10:05:00+08:00", "Alice", "走吧"),
    ];
    let incoming = vec![
        mk_txt_msg(0, "2026-12-15T10:03:00+08:00", "Alice", "要不要去吃飯"),
        mk_txt_msg(0, "2026-12-15T10:04:00+08:00", "王小明", "好"),
        mk_txt_msg(0, "2026-12-15T10:05:00+08:00", "Alice", "走吧"),
    ];
    let out = align_and_dedup(&existing, incoming);
    assert!(out.to_append.is_empty() && out.to_backfill.is_empty());
    assert_eq!(out.duplicate_count, 3);
}

#[test]
fn a_notice_without_a_time_is_found_by_its_words_wherever_it_stands() {
    use glb_model::{Reading, ReadingMethod, Untold};
    let day = |time: &str| format!("2026-12-14T{time}:00+08:00");
    let notice = |time: &str, text: &str, told: bool| {
        let mut msg = mk_txt_msg(1, &day(time), "System", text);
        msg.msg_type = MessageType::System;
        if !told {
            let mut reading = Reading::new(ReadingMethod::UiTree.into(), None);
            reading.untold.push(Untold::Time);
            msg.readings = vec![reading];
        }
        msg
    };
    let talk = |time: &str| mk_txt_msg(1, &day(time), "小安", &format!("到了嗎{time}"));
    let export = vec![
        talk("09:00"),
        notice("09:30", "阿哲加入聊天", true),
        talk("10:00"),
        talk("11:00"),
        notice("11:30", "小安已收回訊息", true),
        notice("11:40", "小安已收回訊息", true),
    ];
    let window = vec![
        talk("09:00"),
        talk("10:00"),
        talk("11:00"),
        notice("11:00", "阿哲加入聊天", false),
        notice("11:00", "群組名稱已變更", false),
    ];
    for (stored, incoming) in [(&export, &window), (&window, &export)] {
        let out = merge_history_slice(stored, incoming.clone());
        let new = out.to_append.len() + out.to_backfill.len();
        assert_eq!(new, incoming.len() - 4);
    }
}

/// Twelve messages from ten o'clock on, seven minutes apart, `by` minutes too late.
fn twelve(by: i64, words: &str) -> Vec<MessageRecord> {
    (0..12)
        .map(|i| {
            let mut m = mk_txt_msg(
                i + 1,
                "2026-12-20T10:00:00+08:00",
                ["Amy", "Bob"][i as usize % 2],
                &format!("{words}{i}號內容"),
            );
            m.timestamp += chrono::Duration::minutes(i as i64 * 7 + by);
            m
        })
        .collect()
}

#[test]
fn a_source_whose_clock_is_off_by_hours_is_put_right() {
    // Two days of talk around the twelve that the source has.
    let mut existing = twelve(0, "甲");
    for i in 0..280 {
        let mut m = mk_txt_msg(0, "2026-12-19T10:03:00+08:00", "Amy", &format!("其他{i}號"));
        m.timestamp += chrono::Duration::minutes(i * 10);
        existing.push(m);
    }
    existing.sort_by_key(|m| m.timestamp);
    for (i, m) in existing.iter_mut().enumerate() {
        m.seq = i as u64 + 1;
        m.id = format!("msg_{}", m.seq);
    }
    for by in [-480, 60, 330] {
        let mut incoming = twelve(by, "甲");
        let mut new = mk_txt_msg(99, "2026-12-20T10:16:00+08:00", "Bob", "只有這裡有的一句");
        new.timestamp += chrono::Duration::minutes(by);
        incoming.insert(3, new);
        let out = merge_history_slice(&existing, incoming.clone());
        assert_eq!((out.duplicate_count, out.left_out), (12, 0), "{by}");
        assert_eq!(out.clock_off_minutes, by);
        assert!(out.to_append.is_empty());
        assert_eq!(out.to_backfill.len(), 1);
        let (at, placed) = &out.to_backfill[0];
        assert_eq!(placed.timestamp.to_rfc3339(), "2026-12-20T10:16:00+08:00");
        assert!(existing[at - 1].timestamp <= placed.timestamp);
        assert!(existing[*at].timestamp >= placed.timestamp);
        assert_eq!(fit(&existing, &incoming), Fit::Same);
    }
    // Another chat is no clock that is off, nor is what is said again a day later.
    for other in [twelve(0, "乙丙"), twelve(1440, "甲")] {
        assert_eq!(merge_history_slice(&existing, other).clock_off_minutes, 0);
    }
    // What a bot says every twelve hours is said again, not told with a wrong clock.
    let morning = twelve(0, "提醒");
    let out = merge_history_slice(&morning, twelve(720, "提醒"));
    assert_eq!((out.to_append.len(), out.clock_off_minutes), (12, 0));
}

#[test]
fn of_a_source_with_wrong_times_only_what_is_there_is_left_out() {
    let existing = twelve(0, "甲");
    // Every time is wrong by something else.
    let mut incoming = twelve(0, "甲");
    for (i, m) in incoming.iter_mut().enumerate() {
        m.timestamp += chrono::Duration::minutes([1, 3, -2, 5][i % 4]);
    }
    let new = mk_txt_msg(99, "2026-12-20T10:24:00+08:00", "Bob", "只有這裡有的一句");
    // Said once more than the chat has it.
    let mut again = incoming[5].clone();
    again.timestamp += chrono::Duration::minutes(9);
    incoming.extend([new, again]);
    incoming.sort_by_key(|m| m.timestamp);
    let read = incoming.len();
    let out = merge_history_slice(&existing, incoming);
    let stored: Vec<_> = out
        .to_backfill
        .iter()
        .map(|(_, m)| m)
        .chain(&out.to_append)
        .filter_map(|m| m.text.as_deref())
        .collect();
    assert!(stored.contains(&"只有這裡有的一句"), "{stored:?}");
    assert!(stored.contains(&"甲5號內容"), "{stored:?}");
    assert_eq!(stored.len(), 2, "{stored:?}");
    assert_eq!(out.duplicate_count + out.left_out + stored.len(), read);
}

#[test]
fn a_clock_that_is_off_shows_even_where_other_messages_have_those_very_minutes() {
    // One person, every twenty minutes, or many in each minute.
    for (apart, said) in [(20, 40), (0, 40), (1, 600)] {
        let talk = |by: i64| -> Vec<MessageRecord> {
            (0..said)
                .map(|i| {
                    let mut m = mk_txt_msg(
                        i + 1,
                        "2026-12-20T09:00:00+08:00",
                        "Amy",
                        &format!("第{i}句話在這裡"),
                    );
                    let at = if apart == 0 {
                        i as i64 / 8 * 15
                    } else {
                        i as i64 * apart
                    };
                    m.timestamp += chrono::Duration::minutes(at + by);
                    m
                })
                .collect()
        };
        for by in [-60, 60] {
            let out = merge_history_slice(&talk(0), talk(by));
            assert_eq!(out.clock_off_minutes, by, "{apart}");
            assert_eq!(out.duplicate_count, said as usize, "{apart}");
            assert!(out.to_append.is_empty() && out.to_backfill.is_empty());
        }
        // The same again is the same, and misread it is still told by its time.
        let mut misread = talk(0);
        for m in misread.iter_mut().skip(3) {
            m.text = m.text.take().map(|t| t.replace("句話", "旬話"));
        }
        let out = merge_history_slice(&talk(0), misread);
        assert_eq!(out.clock_off_minutes, 0);
    }
}

#[test]
fn a_removed_message_that_a_source_gives_to_somebody_else_stays_away() {
    let at = "2026-12-20T09:00:00+08:00";
    let words = "明天早上九點在車站前面集合";
    let others = HashSet::from(["Amy", "Ben"]);
    let removed = || {
        let mut purged = Purged::default();
        purged.add(&mk_txt_msg(1, at, "Amy", words));
        purged
    };
    let (amy, ben) = (
        mk_txt_msg(2, at, "Amy", words),
        mk_txt_msg(3, at, "Ben", words),
    );
    assert_eq!(removed().take(&[&ben], &others, &People::default()), [true]);
    // Who really said the same is known by the other one being there as well.
    assert_eq!(
        removed().take(&[&ben, &amy], &others, &People::default()),
        [false, true]
    );
    // Short words are said by many in one minute, and another minute is another message.
    let mut short = Purged::default();
    short.add(&mk_txt_msg(1, at, "Amy", "早安"));
    assert_eq!(
        short.take(
            &[&mk_txt_msg(2, at, "Ben", "早安")],
            &others,
            &People::default()
        ),
        [false]
    );
    let later = mk_txt_msg(4, "2026-12-20T09:01:00+08:00", "Ben", words);
    assert_eq!(
        removed().take(&[&later], &others, &People::default()),
        [false]
    );
}

#[test]
fn a_removed_message_stays_away_from_a_source_with_another_name_of_the_person() {
    let talk = |me: &str| -> Vec<MessageRecord> {
        (0..20)
            .map(|i| {
                let who = if i % 2 == 0 { me } else { "Ben" };
                let mut m = mk_txt_msg(i + 1, "2026-12-20T09:00:00+08:00", who, &format!("好{i}"));
                m.timestamp += chrono::Duration::minutes(i as i64);
                m
            })
            .collect()
    };
    let mut stored = talk("Amy");
    let mut purged = Purged::default();
    for at in [12, 4] {
        purged.add(&stored.remove(at));
    }
    let out = merge_history_slice(&stored, talk("Amy Lin"));
    let new: Vec<&MessageRecord> = out
        .to_backfill
        .iter()
        .map(|(_, m)| m)
        .chain(&out.to_append)
        .collect();
    let gone = purged.take(&new, &HashSet::from(["Amy", "Ben"]), &out.people);
    assert_eq!(gone, vec![true; 2]);
}

#[test]
fn cards_that_each_source_words_in_its_own_way_are_one_chat_by_their_times() {
    let side = |words: &str, shift: usize| -> Vec<MessageRecord> {
        (0..12)
            .map(|n| {
                let time = format!(
                    "2026-03-{:02}T10:{:02}:00+08:00",
                    n + 1,
                    (n * 7 + shift) % 60
                );
                mk_txt_msg(n as u64 + 1, &time, "Shop", &format!("{words} {n}"))
            })
            .collect()
    };
    let export = side("You spent some money at a shop", 0);
    let window = side("\u{6d88}\u{8cbb} NT$ 120 \u{660e}\u{7d30}", 0);
    assert_eq!(fit(&export, &window), Fit::Same);
    let out = align_and_dedup(&export, window.clone());
    assert!(out.to_append.is_empty() && out.to_backfill.is_empty());
    // Another chat of this name has other times.
    let other = side("\u{6d88}\u{8cbb} NT$ 120 \u{660e}\u{7d30}", 3);
    assert_eq!(fit(&export, &other), Fit::Other);
    // Nor do times say anything where something is sent every minute.
    let every_minute = |words: &str| -> Vec<MessageRecord> {
        (0..40)
            .map(|n| {
                let time = format!("2026-03-01T10:{n:02}:00+08:00");
                mk_txt_msg(n + 1, &time, "Shop", &format!("{words} {n}"))
            })
            .collect()
    };
    let (a, b) = (
        every_minute("You spent some money"),
        every_minute("\u{6d88}\u{8cbb} NT$"),
    );
    assert_eq!(fit(&a, &b), Fit::Other);
    // A few that agree prove nothing.
    assert_eq!(fit(&export[..6], &window[..6]), Fit::Other);
    // Where one has a message more in a minute, which is which is not guessed.
    let mut more = window;
    more.insert(
        5,
        mk_txt_msg(99, "2026-03-05T10:28:00+08:00", "Shop", "another thing"),
    );
    let out = align_and_dedup(&export, more);
    assert_eq!(out.to_append.len() + out.to_backfill.len(), 2);
}
