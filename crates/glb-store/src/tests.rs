use super::*;
use chrono::DateTime;
use glb_model::{MessageSource, MessageType, Sender, TimestampPrecision};
use tempfile::tempdir;

fn png_upload(seq: u64, filename: &str, bytes: &[u8]) -> MediaUpload {
    MediaUpload {
        target_id: None,
        target_seq: Some(seq),
        filename: filename.into(),
        mime: Some("image/png".into()),
        bytes: bytes.to_vec(),
    }
}

#[test]
fn stores_dedups_searches_cjk_and_rebuilds_index() {
    let dir = tempdir().unwrap();
    let backup_dir = dir.path().join("backup");
    let index_path = dir.path().join("index.db");

    let store =
        BackupStore::open(backup_dir.clone(), index_path.clone(), Edition::Desktop).unwrap();

    let chat = ChatInfo {
        more: Default::default(),
        chat_id: "chat_id_docs".into(),
        title: "身分證 學生證".into(),
        is_group: true,
        members: vec![Sender {
            id: "u_1".into(),
            display_name: "王小明".into(),
        }],
        line_room_mid: None,
        previous_titles: Vec::new(),
    };

    let mk = |seq: u64, ts: &str, text: &str| MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: format!("m_{seq}"),
        chat_id: "chat_id_docs".into(),
        seq,
        timestamp: DateTime::parse_from_rfc3339(ts).unwrap(),
        timestamp_precision: TimestampPrecision::Minute,
        sender: Sender {
            id: "u_1".into(),
            display_name: "王小明".into(),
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
    };

    let batch1 = vec![
        mk(1, "2026-12-15T10:00:00+08:00", "這是身分證正面備份"),
        mk(2, "2026-12-15T10:01:00+08:00", "這是學生證反面備份"),
    ];
    let res1 = store.ingest_chat_messages(chat.clone(), batch1).unwrap();
    assert_eq!(res1.appended_count, 2);

    // Re-importing overlapping history + 1 new line appends only the new line
    let batch2 = vec![
        mk(1, "2026-12-15T10:00:00+08:00", "這是身分證正面備份"),
        mk(2, "2026-12-15T10:01:00+08:00", "這是學生證反面備份"),
        mk(3, "2026-12-15T10:05:00+08:00", "護照掃描檔也放這裡"),
    ];
    let res2 = store.ingest_chat_messages(chat, batch2).unwrap();
    assert_eq!(res2.appended_count, 1);
    assert_eq!(res2.duplicate_count, 2);

    // 3+ char CJK search (hits FTS5 trigram!)
    let hits3 = store
        .search_messages(
            SearchFilter {
                query: "身分證正面",
                ..Default::default()
            },
            20,
        )
        .unwrap();
    assert_eq!(hits3.len(), 1);

    // 2-char CJK search (hits LIKE fallback!)
    let hits2 = store
        .search_messages(
            SearchFilter {
                query: "護照",
                ..Default::default()
            },
            20,
        )
        .unwrap();
    assert_eq!(hits2.len(), 1);

    // Date-range filtering works
    let hits_date_miss = store
        .search_messages(
            SearchFilter {
                query: "護照",
                date_from: Some("2026-12-16"),
                ..Default::default()
            },
            20,
        )
        .unwrap();
    assert_eq!(hits_date_miss.len(), 0);
    let hits_date_hit = store
        .search_messages(
            SearchFilter {
                query: "",
                date_from: Some("2026-12-15"),
                date_to: Some("2026-12-15"),
                ..Default::default()
            },
            20,
        )
        .unwrap();
    assert_eq!(hits_date_hit.len(), 3);
    assert!(available_disk_bytes(&backup_dir).unwrap_or(0) > 0);

    // HTML export works (with right-aligned self bubble)
    let (fname, html) = store
        .export_chat_html("chat_id_docs", Some("王小明"))
        .unwrap()
        .unwrap();
    assert_eq!(fname, "身分證 學生證.html");
    assert!(html.contains("護照掃描檔也放這裡"));
    assert!(html.contains("msg self"));

    // Media attachment works, deduplicates identical SHA-256 binaries, and persists across index rebuilds
    let png_bytes = b"\x89PNG\r\n\x1a\nfake_sticker";
    let attached1 = store
        .attach_media_file("chat_id_docs", png_upload(1, "id_front.png", png_bytes))
        .unwrap();
    let attached2 = store
        .attach_media_file(
            "chat_id_docs",
            png_upload(2, "duplicate_sticker.png", png_bytes),
        )
        .unwrap();
    assert_eq!(attached1.msg_type, MessageType::Image);
    // Second identical binary reuses the first file's path via SHA-256 content addressing!
    assert_eq!(
        attached1.media.as_ref().unwrap().path,
        attached2.media.as_ref().unwrap().path
    );
    assert_eq!(store.list_media(None, 20).unwrap().len(), 2);

    // Link extraction & full ZIP export & integrity scrub work
    let batch_link = vec![
        mk(1, "2026-12-15T10:00:00+08:00", "這是身分證正面備份"),
        // Note: seq 2 omitted here simulates user unsending message #2!
        mk(3, "2026-12-15T10:05:00+08:00", "護照掃描檔也放這裡"),
        mk(
            4,
            "2026-12-15T10:06:00+08:00",
            "請參考官網 https://glacier.example.com/docs?v=1 說明",
        ),
    ];
    let chat_again = store.get_chat("chat_id_docs").unwrap().unwrap();
    let res_unsent = store.ingest_chat_messages(chat_again, batch_link).unwrap();
    assert_eq!(res_unsent.unsent_count, 1);
    let all_msgs = store
        .query_messages("chat_id_docs", MessageWindow::Latest, 20)
        .unwrap();
    // Message #2 is STILL preserved with its original text AND marked unsent!
    let msg2 = all_msgs.iter().find(|m| m.seq == 2).unwrap();
    assert!(msg2.unsent);
    assert_eq!(msg2.text.as_deref(), Some("這是學生證反面備份"));

    let links = store.list_chat_links("chat_id_docs", 20).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].url, "https://glacier.example.com/docs?v=1");

    let mut zip_file = std::io::Cursor::new(Vec::new());
    let zip_name = store
        .export_chat_zip("chat_id_docs", Some("王小明"), &mut zip_file)
        .unwrap()
        .unwrap();
    let zip_bytes = zip_file.into_inner();
    assert_eq!(zip_name, "身分證 學生證.zip");
    assert!(zip_bytes.starts_with(b"PK\x03\x04"));

    let integrity = store.verify_backup_integrity().unwrap();
    assert!(integrity.healthy);
    assert_eq!(integrity.chats_checked, 1);
    assert_eq!(integrity.messages_checked, 4);
    assert_eq!(integrity.media_files_verified, 2);
    assert_eq!(integrity.media_without_checksum, 0);

    // Drop store, delete index.db, reopen -> auto-rebuilds index from messages.jsonl!
    drop(store);
    fs::remove_file(&index_path).unwrap();
    let reopened = BackupStore::open(backup_dir.clone(), index_path, Edition::Desktop).unwrap();
    assert_eq!(reopened.stats().unwrap(), (1, 4));
    assert_eq!(
        reopened
            .search_messages(
                SearchFilter {
                    query: "學生證反面",
                    ..Default::default()
                },
                20
            )
            .unwrap()
            .len(),
        1
    );

    // Dynamic backup folder relocation switches index to empty target and back cleanly
    let alt_dir = dir.path().join("alt_backup");
    assert_eq!(reopened.relocate_backup_dir(alt_dir).unwrap(), (0, 0));
    assert_eq!(reopened.stats().unwrap(), (0, 0));
    assert_eq!(reopened.relocate_backup_dir(backup_dir).unwrap(), (1, 4));

    // Cloud-synced path detection
    assert!(is_cloud_synced_path(Path::new(
        "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/GLB"
    )));
    assert!(is_cloud_synced_path(Path::new(
        "C:\\Users\\alice\\OneDrive\\GLB"
    )));
    assert!(!is_cloud_synced_path(Path::new(
        "/Users/alice/Documents/GLB"
    )));
}

fn open_temp(dir: &Path) -> BackupStore {
    BackupStore::open(dir.join("backup"), dir.join("index.db"), Edition::Desktop).unwrap()
}

fn chat(id: &str) -> ChatInfo {
    ChatInfo {
        more: Default::default(),
        chat_id: id.into(),
        title: id.into(),
        is_group: false,
        members: vec![],
        line_room_mid: None,
        previous_titles: Vec::new(),
    }
}

fn msg(chat_id: &str, minute: u32, text: &str) -> MessageRecord {
    MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: format!("msg_{minute}"),
        chat_id: chat_id.into(),
        seq: 1,
        timestamp: DateTime::parse_from_rfc3339(&format!("2026-12-15T10:{minute:02}:00+08:00"))
            .unwrap(),
        timestamp_precision: TimestampPrecision::Minute,
        sender: Sender {
            id: "u_1".into(),
            display_name: "Alice".into(),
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
fn backfilled_history_is_renumbered_on_disk_and_in_the_index() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(
            chat("c"),
            vec![msg("c", 30, "recent"), msg("c", 31, "with photo")],
        )
        .unwrap();
    store
        .attach_media_file("c", png_upload(2, "p.png", b"photo"))
        .unwrap();

    let res = store
        .ingest_chat_messages(
            chat("c"),
            vec![
                msg("c", 1, "ancient history"),
                msg("c", 30, "recent"),
                msg("c", 31, "with photo"),
                msg("c", 40, "newest"),
            ],
        )
        .unwrap();
    assert_eq!((res.appended_count, res.backfilled_count), (2, 1));

    let on_disk = store.read_messages_jsonl_on_disk("c").unwrap();
    let indexed = store
        .query_messages("c", MessageWindow::Latest, 50)
        .unwrap();
    for messages in [&on_disk, &indexed] {
        let got: Vec<_> = messages
            .iter()
            .map(|m| (m.seq, m.text.as_deref().unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                (1, "ancient history"),
                (2, "recent"),
                (3, "with photo"),
                (4, "newest")
            ]
        );
        assert!(messages[2].media.is_some());
    }
    let search = |query| {
        store
            .search_messages(
                SearchFilter {
                    query,
                    ..Default::default()
                },
                10,
            )
            .unwrap()
            .len()
    };
    assert_eq!(search("ancient"), 1);
    assert_eq!(search("recent"), 1);
    assert!(store.verify_backup_integrity().unwrap().healthy);

    let window = |w| -> Vec<u64> {
        store
            .query_messages("c", w, 2)
            .unwrap()
            .iter()
            .map(|m| m.seq)
            .collect()
    };
    assert_eq!(window(MessageWindow::Latest), [3, 4]);
    assert_eq!(window(MessageWindow::Before(3)), [1, 2]);
    assert_eq!(window(MessageWindow::After(1)), [2, 3]);
}

#[test]
fn concurrent_ingest_loses_nothing() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    std::thread::scope(|scope| {
        for worker in 0..4u32 {
            let store = &store;
            scope.spawn(move || {
                for i in 0..10 {
                    let mut m = msg("c", i, &format!("{worker}-{i}"));
                    m.id = format!("line_{worker}_{i}");
                    m.source = MessageSource::Bot;
                    store.ingest_chat_messages(chat("c"), vec![m]).unwrap();
                }
            });
        }
    });
    let seqs: Vec<u64> = store
        .read_messages_jsonl_on_disk("c")
        .unwrap()
        .iter()
        .map(|m| m.seq)
        .collect();
    assert_eq!(seqs, (1..=40).collect::<Vec<u64>>());
    assert_eq!(store.stats().unwrap(), (1, 40));
}

#[test]
fn interrupted_write_does_not_block_the_chat_or_startup() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "one"), msg("c", 2, "two")])
        .unwrap();
    drop(store);
    let jsonl = dir.path().join("backup/chats/c/messages.jsonl");
    let mut raw = fs::read_to_string(&jsonl).unwrap();
    raw.push_str("{\"format_version\":1,\"id\":\"torn");
    fs::write(&jsonl, raw).unwrap();
    fs::remove_file(dir.path().join("index.db")).unwrap();

    let store = open_temp(dir.path());
    assert_eq!(store.stats().unwrap(), (1, 2));
    let incoming = vec![msg("c", 1, "one"), msg("c", 2, "two"), msg("c", 3, "three")];
    assert_eq!(
        store
            .ingest_chat_messages(chat("c"), incoming)
            .unwrap()
            .appended_count,
        1
    );
    assert_eq!(store.read_messages_jsonl_on_disk("c").unwrap().len(), 3);
    let report = store.verify_backup_integrity().unwrap();
    assert_eq!(report.malformed_lines, ["c/messages.jsonl:L3"]);
}

#[test]
fn stale_index_is_rebuilt_on_open() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "one")])
        .unwrap();
    // Simulate a crash after the canonical write, before the index update.
    set_meta(&store.conn(), META_DIRTY, "1").unwrap();
    store.conn().execute("DELETE FROM messages", []).unwrap();
    drop(store);
    assert_eq!(open_temp(dir.path()).stats().unwrap(), (1, 1));

    // Same index file, different backup folder.
    let other = BackupStore::open(
        dir.path().join("other"),
        dir.path().join("index.db"),
        Edition::Desktop,
    )
    .unwrap();
    assert_eq!(other.stats().unwrap(), (0, 0));
}

#[test]
fn replacing_an_attachment_keeps_files_shared_with_other_messages() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "a"), msg("c", 2, "b")])
        .unwrap();
    store
        .attach_media_file("c", png_upload(1, "p.png", b"original"))
        .unwrap();
    store
        .attach_media_file("c", png_upload(2, "p.png", b"original"))
        .unwrap();
    let replaced = store
        .attach_media_file("c", png_upload(1, "p.png", b"replacement"))
        .unwrap();

    let shared = store
        .query_messages("c", MessageWindow::After(1), 1)
        .unwrap()
        .remove(0);
    let read = |m: &MessageRecord| {
        fs::read(
            store
                .resolve_media_file("c", &m.media.as_ref().unwrap().path)
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read(&shared), b"original");
    assert_eq!(read(&replaced), b"replacement");
    assert!(store.verify_backup_integrity().unwrap().healthy);
}

#[test]
fn path_segments_are_safe_and_bounded() {
    assert_eq!(sanitize_path_segment(".."), "_");
    assert_eq!(sanitize_path_segment("a/b\\c"), "a_b_c");
    let long = sanitize_filename(&format!("{}.jpeg", "照".repeat(200)));
    assert!(long.len() <= 180 && long.ends_with(".jpeg"));
}

#[test]
fn exported_html_escapes_untrusted_values() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let mut system = msg("c", 2, "Tom & JERRY joined");
    system.msg_type = MessageType::System;
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "<script>x</script>"), system])
        .unwrap();
    let mut upload = png_upload(1, "100% #1.png", b"img");
    upload.mime = Some("image/png\" onerror=\"alert(1)".into());
    store.attach_media_file("c", upload).unwrap();

    let (_, html) = store.export_chat_html("c", None).unwrap().unwrap();
    assert!(!html.contains("<script>x") && !html.contains("\" onerror=\""));
    // The filter compares lower-cased text, escaped exactly once.
    assert!(html.contains("data-q=\"tom &amp; jerry joined\""));

    let mut zip = std::io::Cursor::new(Vec::new());
    store.export_chat_zip("c", None, &mut zip).unwrap().unwrap();
    let mut archive = zip::ZipArchive::new(zip).unwrap();
    let index = std::io::read_to_string(archive.by_name("index.html").unwrap()).unwrap();
    assert!(index.contains("1_100%25%20%231.png"));
}

#[test]
fn edge_cases_unique_synthetic_ids_inverted_dates_reply_html_and_integrity_traversal() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());

    let mut m1 = msg("c", 1, "first");
    m1.id = "line_1001".into();
    let mut m2 = msg("c", 2, "second");
    m2.id = "msg_dom_1700_1_u1".into();
    m2.sender.display_name = "本人".into();
    store.ingest_chat_messages(chat("c"), vec![m1, m2]).unwrap();

    // Second ingest has a colliding synthetic `msg_dom_1700_1_u1` on a new message + a `line_*` reply:
    let mut m3 = msg("c", 3, "third");
    m3.id = "msg_dom_1700_1_u1".into();
    m3.reply_to = Some("line_1001".into());
    store.ingest_chat_messages(chat("c"), vec![m3]).unwrap();

    let all = store.read_messages_jsonl_on_disk("c").unwrap();
    assert_eq!(all.len(), 3);
    assert_ne!(
        all[1].id, all[2].id,
        "colliding synthetic IDs must be disambiguated"
    );

    // Inverted date_from > date_to automatically swaps bounds:
    let hits = store
        .search_messages(
            SearchFilter {
                query: "first",
                date_from: Some("2099-12-31"),
                date_to: Some("2000-01-01"),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);

    // HTML export aligns "本人" as self and resolves `line_1001` reply quote:
    let (_, html) = store
        .export_chat_html("c", Some("陳小華"))
        .unwrap()
        .unwrap();
    assert!(html.contains("class=\"msg self\""));
    assert!(html.contains("↩ Alice: first"));

    // Integrity check rejects path-traversal media paths without reading outside chat_dir:
    let mut tampered = all;
    tampered[0].media = Some(glb_model::MediaAttachment {
        more: Default::default(),
        path: "../../Cargo.toml".into(),
        mime: Some("text/plain".into()),
        size: Some(10),
        sha256: None,
    });
    let jsonl = tampered
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.path().join("backup/chats/c/messages.jsonl"), jsonl).unwrap();
    let report = store.verify_backup_integrity().unwrap();
    assert!(!report.healthy);
    assert!(
        report
            .malformed_lines
            .iter()
            .any(|l| l.contains("../../Cargo.toml"))
    );
}

#[test]
fn recovers_missing_chat_json_and_marks_unsent_by_id() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let mut m1 = msg("c", 1, "keep this when unsent");
    m1.id = "line_777".into();
    store.ingest_chat_messages(chat("c"), vec![m1]).unwrap();

    // Simulate missing chat.json on disk: rebuild_index must still discover & recover the chat!
    fs::remove_file(dir.path().join("backup/chats/c/chat.json")).unwrap();
    let (chats, msgs) = store.rebuild_index_from_disk().unwrap();
    assert_eq!((chats, msgs), (1, 1));
    assert!(dir.path().join("backup/chats/c/chat.json").is_file());

    // Mark message unsent by authoritative ID (used by Bot `unsend` webhooks):
    assert!(store.mark_message_unsent_by_id("c", "line_777").unwrap());
    assert!(!store.mark_message_unsent_by_id("c", "line_777").unwrap());
    let loaded = store
        .query_messages("c", MessageWindow::Latest, 10)
        .unwrap();
    assert!(loaded[0].unsent);
    assert_eq!(loaded[0].text.as_deref(), Some("keep this when unsent"));
}

#[test]
fn media_upload_by_target_id_survives_concurrent_txt_backfill_renumbering() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());

    // 1) Bot message arrives first with seq=1 and permanent ID `line_88001` (plus another at seq=2).
    let mut bot_img = msg("c", 30, "[圖片]");
    bot_img.id = "line_88001".into();
    bot_img.msg_type = MessageType::Image;
    bot_img.source = MessageSource::Bot;

    let mut bot_txt = msg("c", 31, "follow-up text");
    bot_txt.id = "line_88002".into();
    bot_txt.source = MessageSource::Bot;

    let outcome = store
        .ingest_with_mapping(chat("c"), vec![bot_img, bot_txt])
        .unwrap();
    assert_eq!(outcome.appended[0].1.seq, 1);

    // 2) While Bot media download is in flight, a TXT historical backfill inserts 2 older messages,
    //    shifting `line_88001` from seq=1 to seq=3!
    let backfill = store
        .ingest_chat_messages(
            chat("c"),
            vec![
                msg("c", 1, "older history 1"),
                msg("c", 2, "older history 2"),
            ],
        )
        .unwrap();
    assert_eq!(backfill.backfilled_count, 2);

    // 3) Bot media download finishes and attaches using `target_id = Some("line_88001")`.
    //    Had it used stale `seq = 1`, it would have attached to "older history 1"!
    let updated = store
        .attach_media_file(
            "c",
            MediaUpload {
                target_id: Some("line_88001".into()),
                target_seq: None,
                filename: "bot_88001.png".into(),
                mime: Some("image/png".into()),
                bytes: b"png-bytes-for-88001".to_vec(),
            },
        )
        .unwrap();
    assert_eq!(updated.id, "line_88001");
    assert_eq!(updated.seq, 3);

    for records in [
        store.read_messages_jsonl_on_disk("c").unwrap(),
        store
            .query_messages("c", MessageWindow::Latest, 10)
            .unwrap(),
    ] {
        assert!(records[0].media.is_none(), "seq=1 must NOT get Bot media");
        assert!(records[1].media.is_none(), "seq=2 must NOT get Bot media");
        assert!(
            records[2].media.is_some(),
            "seq=3 (line_88001) MUST get Bot media"
        );
        assert_eq!(records[2].id, "line_88001");
        assert!(records[3].media.is_none());
    }
    assert!(store.verify_backup_integrity().unwrap().healthy);
}

#[test]
fn ingest_history_backfill_bridges_unanchored_middle_gap_without_duplication() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());

    // Simulate unanchored history on disk: early message at m=1, then gap, then post-gap at m=30..31.
    let mut early = msg("c", 1, "before gap");
    early.source = MessageSource::ChromeExt;
    let mut post1 = msg("c", 30, "after gap 1");
    post1.source = MessageSource::ChromeExt;
    let mut post2 = msg("c", 31, "after gap 2");
    post2.source = MessageSource::ChromeExt;
    store
        .ingest_chat_messages(chat("c"), vec![early.clone(), post1.clone(), post2.clone()])
        .unwrap();

    // Deep-scroll retry captures m=1, m=15 (image), m=16, m=30, m=31 (with upgraded Fiber time/text):
    let mut mid1 = msg("c", 15, "missing middle 1");
    mid1.msg_type = MessageType::Image;
    mid1.source = MessageSource::ChromeExt;
    let mut mid2 = msg("c", 16, "missing middle 2");
    mid2.source = MessageSource::ChromeExt;
    let mut post2_upgraded = post2.clone();
    post2_upgraded.id = "line_31000".into();

    // First upgrade post2 on disk to have authoritative `line_31000`, then vary its timestamp/text
    // during backfill to verify Bug 5 (never writes duplicate record to messages.jsonl or HTML):
    let mut early_auth = early.clone();
    early_auth.id = "line_1000".into();
    let dir2 = tempdir().unwrap();
    let store2 = open_temp(dir2.path());
    store2
        .ingest_chat_messages(
            chat("c"),
            vec![early_auth.clone(), post1.clone(), post2_upgraded.clone()],
        )
        .unwrap();
    let mut post2_changed = post2_upgraded;
    post2_changed.timestamp = DateTime::parse_from_rfc3339("2026-12-20T10:45:00+08:00").unwrap();
    post2_changed.text = Some("after gap 2 (expanded card)".into());

    let outcome2 = store2
        .ingest_history_backfill(
            chat("c"),
            vec![
                early_auth,
                mid1.clone(),
                mid2.clone(),
                post1.clone(),
                post2_changed,
            ],
        )
        .unwrap();
    assert_eq!(outcome2.result.backfilled_count, 2);
    // Bug 4: `outcome.appended` maps incoming index 1 (`mid1` image) to its final backfilled record
    // (`seq = 2`), so `attach_captured_media` saves backfilled images instead of dropping them!
    let backfilled_img = &outcome2
        .appended
        .iter()
        .find(|(inc_idx, _)| *inc_idx == 1)
        .expect("backfilled record must appear in outcome.appended mapping")
        .1;
    assert_eq!(backfilled_img.seq, 2);
    let attached = store2
        .attach_media_file(
            "c",
            MediaUpload {
                target_id: Some(backfilled_img.id.clone()),
                target_seq: Some(backfilled_img.seq),
                filename: "backfilled.png".into(),
                mime: Some("image/png".into()),
                bytes: b"img-bytes".to_vec(),
            },
        )
        .unwrap();
    assert!(attached.media.is_some());
    assert_eq!(store2.read_messages_jsonl_on_disk("c").unwrap().len(), 5);

    let outcome = store
        .ingest_history_backfill(chat("c"), vec![early, mid1, mid2, post1, post2])
        .unwrap();
    assert_eq!(outcome.result.backfilled_count, 2);
    assert_eq!(outcome.result.appended_count, 2);

    let texts: Vec<_> = store
        .query_messages("c", MessageWindow::Latest, 10)
        .unwrap()
        .into_iter()
        .map(|m| (m.seq, m.text.unwrap()))
        .collect();
    assert_eq!(
        texts,
        vec![
            (1, "before gap".into()),
            (2, "missing middle 1".into()),
            (3, "missing middle 2".into()),
            (4, "after gap 1".into()),
            (5, "after gap 2".into()),
        ]
    );
}

#[test]
fn legacy_duplicate_message_ids_on_disk_normalize_and_attach_to_exact_message() {
    // Bug 9 reproduction: older backups could contain two lines in `messages.jsonl` sharing the
    // same `id`. Rebuilding the index and attaching media to the 2nd message by its queried `id`
    // must attach strictly to message #2 without failing or misattaching to message #1!
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let mut m1 = msg("c", 1, "[圖片]");
    m1.id = "msg_legacy_dup".into();
    m1.msg_type = MessageType::Image;
    let mut m2 = msg("c", 2, "[圖片]");
    m2.id = "msg_legacy_dup".into();
    m2.msg_type = MessageType::Image;
    store
        .ingest_chat_messages(chat("c"), vec![m1.clone()])
        .unwrap();

    // Force raw duplicate IDs onto disk to simulate a legacy backup folder:
    m1.seq = 1;
    m2.seq = 2;
    let raw_jsonl = format!(
        "{}\n{}\n",
        serde_json::to_string(&m1).unwrap(),
        serde_json::to_string(&m2).unwrap()
    );
    fs::write(dir.path().join("backup/chats/c/messages.jsonl"), raw_jsonl).unwrap();
    let (_, count) = store.rebuild_index_from_disk().unwrap();
    assert_eq!(count, 2);

    let queried = store
        .query_messages("c", MessageWindow::Latest, 10)
        .unwrap();
    assert_eq!(queried.len(), 2);
    assert_ne!(queried[0].id, queried[1].id);

    // Attach media specifically to message #2 using the ID returned by SQLite (`queried[1].id`):
    let updated = store
        .attach_media_file(
            "c",
            MediaUpload {
                target_id: Some(queried[1].id.clone()),
                target_seq: None,
                filename: "second.png".into(),
                mime: Some("image/png".into()),
                bytes: b"second-photo".to_vec(),
            },
        )
        .unwrap();
    assert_eq!(updated.seq, 2);

    let reloaded = store
        .query_messages("c", MessageWindow::Latest, 10)
        .unwrap();
    assert!(
        reloaded[0].media.is_none(),
        "message #1 must remain untouched"
    );
    assert!(
        reloaded[1].media.is_some(),
        "message #2 must receive the attachment"
    );
    assert_eq!(
        store.message_seq_by_id("c", &reloaded[1].id).unwrap(),
        Some(2)
    );
}

#[test]
fn encrypts_vault_at_rest_locks_on_reopen_dedups_stickers_across_chats_and_repairs_inversions() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());

    // 1) Cross-chat sticker deduplication: identical sticker in two different chats writes 1 file.
    let png_bytes = b"\x89PNG\r\n\x1a\nsticker-payload-123".to_vec();
    let mut s1 = msg("chat_1", 1, "貼圖");
    s1.msg_type = MessageType::Sticker;
    let mut s2 = msg("chat_2", 2, "貼圖");
    s2.msg_type = MessageType::Sticker;
    store
        .ingest_chat_messages(chat("chat_1"), vec![s1])
        .unwrap();
    store
        .ingest_chat_messages(chat("chat_2"), vec![s2])
        .unwrap();

    let u1 = store
        .attach_media_file(
            "chat_1",
            MediaUpload {
                target_id: None,
                target_seq: Some(1),
                filename: "stk.png".into(),
                mime: Some("application/octet-stream".into()),
                bytes: png_bytes.clone(),
            },
        )
        .unwrap();
    let u2 = store
        .attach_media_file(
            "chat_2",
            MediaUpload {
                target_id: None,
                target_seq: Some(1),
                filename: "stk.png".into(),
                mime: Some("application/octet-stream".into()),
                bytes: png_bytes.clone(),
            },
        )
        .unwrap();
    let p1 = u1.media.as_ref().unwrap().path.clone();
    let p2 = u2.media.as_ref().unwrap().path.clone();
    assert!(p1.starts_with("stickers/"));
    assert_eq!(p1, p2, "identical stickers across chats share one file");
    assert_eq!(u1.media.unwrap().mime.as_deref(), Some("image/png"));

    // 2) Enable AES-256-GCM encryption at rest: wipes plaintext index.db on disk and encrypts JSONL/media.
    let status = store.enable_encryption("MyStrongVaultPass!").unwrap();
    assert!(status.encrypted && !status.locked);
    assert!(!dir.path().join("index.db").exists());
    let raw_jsonl = fs::read(dir.path().join("backup/chats/chat_1/messages.jsonl")).unwrap();
    assert!(raw_jsonl.starts_with(b"GLBE1"));
    assert!(store.verify_backup_integrity().unwrap().healthy);

    // 3) Re-opening the encrypted backup folder starts in Locked state until unlocked with password:
    drop(store);
    let reopened = open_temp(dir.path());
    assert!(reopened.is_locked());
    assert!(reopened.read_messages_jsonl_on_disk("chat_1").is_err());
    assert!(reopened.unlock_encryption("wrong-password").is_err());
    assert!(reopened.is_locked());

    let unlocked = reopened.unlock_encryption("MyStrongVaultPass!").unwrap();
    assert!(unlocked.encrypted && !unlocked.locked);
    assert_eq!(reopened.stats().unwrap(), (2, 2));
    assert_eq!(
        reopened.read_media_bytes("chat_2", &p2).unwrap().unwrap(),
        png_bytes
    );

    // 4) Disabling encryption restores plaintext JSONL + on-disk SQLite index:
    let plain_status = reopened.disable_encryption("MyStrongVaultPass!").unwrap();
    assert!(!plain_status.encrypted && !plain_status.locked);
    assert!(dir.path().join("index.db").exists());
    let restored_raw = fs::read(dir.path().join("backup/chats/chat_1/messages.jsonl")).unwrap();
    assert!(!restored_raw.starts_with(b"GLBE1"));
}

#[test]
fn data_export_escapes_csv_fields_and_filters_by_local_date() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let mut quoted = msg("c", 1, "he said \"hi\",\nthen left");
    quoted.reply_to = Some("msg_0".into());
    let mut late = msg("c", 2, "-1 next day");
    // 23:30 UTC on the 15th is already the 16th for the +08:00 sender.
    late.timestamp = DateTime::parse_from_rfc3339("2026-12-16T07:30:00+08:00").unwrap();
    store
        .ingest_chat_messages(chat("c"), vec![quoted, late])
        .unwrap();

    let all = DateRange::default();
    let (name, csv) = store
        .export_chat_data("c", DataExportFormat::Csv, all)
        .unwrap()
        .unwrap();
    assert_eq!(name, "c.csv");
    assert!(csv.contains("\"he said \"\"hi\"\",\nthen left\""));
    assert!(csv.contains(",\"msg_0\",false,false,txt-import,\"msg_1\",\"txt-export\",\r\n"));
    assert!(csv.contains("\"'-1 next day\""));

    let only_16th = DateRange {
        from: chrono::NaiveDate::from_ymd_opt(2026, 12, 16),
        to: None,
    };
    let (name, json) = store
        .export_chat_data("c", DataExportFormat::Json, only_16th)
        .unwrap()
        .unwrap();
    assert_eq!(name, "c_2026-12-16_.json");
    let doc: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(doc["message_count"], 1);
    assert_eq!(doc["messages"][0]["text"], "-1 next day");

    assert!(
        store
            .export_chat_data("missing", DataExportFormat::Csv, all)
            .unwrap()
            .is_none()
    );
}

#[test]
fn interrupted_encryption_is_finished_on_the_next_unlock() {
    let dir = tempdir().unwrap();
    let backup_dir = dir.path().join("backup");
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("a"), vec![msg("a", 1, "first secret")])
        .unwrap();
    store
        .ingest_chat_messages(chat("b"), vec![msg("b", 2, "second secret")])
        .unwrap();

    // The key material reaches the disk before any file is encrypted ...
    store
        .begin_encryption("correct horse", &backup_dir)
        .unwrap();
    let meta = fs::read_to_string(backup_dir.join(ENCRYPTION_META_FILE)).unwrap();
    assert!(meta.contains("\"pending\": true"));
    // ... so stopping after only one file was converted loses nothing.
    let converted = backup_dir.join("chats/a/messages.jsonl");
    let raw = fs::read(&converted).unwrap();
    atomic_write(&converted, &store.cipher.encrypt_bytes(&raw).unwrap()).unwrap();
    drop(store);

    let reopened = open_temp(dir.path());
    assert!(reopened.is_locked());
    assert!(reopened.enable_encryption("another password").is_err());
    assert!(reopened.unlock_encryption("wrong password").is_err());
    reopened.unlock_encryption("correct horse").unwrap();
    assert_eq!(reopened.stats().unwrap(), (2, 2));
    for chat_id in ["a", "b"] {
        let on_disk = fs::read(backup_dir.join(format!("chats/{chat_id}/messages.jsonl"))).unwrap();
        assert!(
            on_disk.starts_with(b"GLBE1"),
            "{chat_id} is still plaintext"
        );
    }
    let meta = fs::read_to_string(backup_dir.join(ENCRYPTION_META_FILE)).unwrap();
    assert!(!meta.contains("pending"));

    // Kept copies of damaged files are encrypted too, and leftover temporary files are removed.
    let chat_b = backup_dir.join("chats/b");
    fs::write(chat_b.join("messages.jsonl.damaged-1"), "old plaintext").unwrap();
    fs::write(
        chat_b.join("messages.jsonl.99.tmp"),
        "half-written plaintext",
    )
    .unwrap();
    reopened.finish_encryption(&backup_dir).unwrap();
    assert!(
        fs::read(chat_b.join("messages.jsonl.damaged-1"))
            .unwrap()
            .starts_with(b"GLBE1")
    );
    assert!(!chat_b.join("messages.jsonl.99.tmp").exists());

    // Turning encryption off again restores readable files and removes the key material.
    reopened.disable_encryption("correct horse").unwrap();
    let plain = fs::read_to_string(backup_dir.join("chats/b/messages.jsonl")).unwrap();
    assert!(plain.contains("second secret"));
    assert!(!backup_dir.join(ENCRYPTION_META_FILE).exists());
}

#[cfg(unix)]
#[test]
fn symlinks_inside_the_backup_are_neither_served_nor_rewritten() {
    let dir = tempdir().unwrap();
    let backup_dir = dir.path().join("backup");
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "hello")])
        .unwrap();
    store
        .attach_media_file("c", png_upload(1, "real.png", b"\x89PNG\r\n\x1a\nreal"))
        .unwrap();

    let outside = dir.path().join("private-key");
    fs::write(&outside, b"TOP SECRET").unwrap();
    let media_dir = backup_dir.join("chats/c/media");
    std::os::unix::fs::symlink(&outside, media_dir.join("link.png")).unwrap();
    std::os::unix::fs::symlink(dir.path(), media_dir.join("linked-dir")).unwrap();

    assert!(store.resolve_media_file("c", "media/link.png").is_none());
    assert!(
        store
            .read_media_bytes("c", "media/link.png")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .resolve_media_file("c", "media/linked-dir/private-key")
            .is_none()
    );

    // Encrypting the backup must not touch what the links point to.
    store.enable_encryption("correct horse").unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"TOP SECRET");
}

#[test]
fn concurrent_atomic_writes_to_one_file_do_not_collide() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("shared.json");
    std::thread::scope(|scope| {
        for writer in 0..8u8 {
            let target = &target;
            scope.spawn(move || {
                for _ in 0..25 {
                    atomic_write(target, &[b'0' + writer; 64]).unwrap();
                }
            });
        }
    });
    // The file is one writer's complete content, and no temporary file is left behind.
    let content = fs::read(&target).unwrap();
    assert!(content.len() == 64 && content.iter().all(|b| *b == content[0]));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn rooms_with_the_same_title_are_never_taken_for_one_another() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let titled = |id: &str, title: &str, mid: Option<&str>| ChatInfo {
        more: Default::default(),
        title: title.into(),
        line_room_mid: mid.map(str::to_string),
        ..chat(id)
    };
    let known = |id: &str| ChatIdentity::Known(id.to_string());

    // A room with an ID and a chat that only ever came from a TXT import.
    store
        .ingest_chat_messages(
            titled("family_a", "家人", Some("c111")),
            vec![msg("family_a", 1, "a")],
        )
        .unwrap();
    store
        .ingest_chat_messages(
            titled("imported", "同事", None),
            vec![msg("imported", 2, "b")],
        )
        .unwrap();

    assert_eq!(
        store.identify_chat(Some("c111"), "家人").unwrap(),
        known("family_a")
    );
    // Renamed in LINE: the room ID still finds it.
    assert_eq!(
        store.identify_chat(Some("c111"), "新名字").unwrap(),
        known("family_a")
    );
    // Another room that happens to be called the same must not be merged into it.
    assert_eq!(
        store.identify_chat(Some("c222"), "家人").unwrap(),
        ChatIdentity::SameTitleOtherRoom
    );
    // A chat without a room ID is adopted by title, and a title nobody has is a new chat.
    assert_eq!(
        store.identify_chat(Some("c333"), "同事").unwrap(),
        known("imported")
    );
    assert_eq!(
        store.identify_chat(None, "同事").unwrap(),
        known("imported")
    );
    assert_eq!(
        store.identify_chat(Some("c444"), "陌生人").unwrap(),
        ChatIdentity::New
    );

    // Once two stored chats share the title, a room without an ID cannot be told apart.
    store
        .ingest_chat_messages(
            titled("family_b", "家人", Some("c222")),
            vec![msg("family_b", 3, "c")],
        )
        .unwrap();
    assert_eq!(
        store.identify_chat(None, "家人").unwrap(),
        ChatIdentity::Ambiguous
    );
    assert_eq!(
        store.identify_chat(Some("c222"), "家人").unwrap(),
        known("family_b")
    );
    assert_eq!(
        store.chat_id_for_room_mid("c222").unwrap().as_deref(),
        Some("family_b")
    );
    assert_eq!(store.chat_id_for_room_mid("c999").unwrap(), None);
}

fn id_of(store: &BackupStore, chat_id: &str, text: &str) -> String {
    store
        .read_messages_jsonl_on_disk(chat_id)
        .unwrap()
        .into_iter()
        .find(|m| m.text.as_deref() == Some(text))
        .unwrap()
        .id
}

fn shown_texts(store: &BackupStore, chat_id: &str) -> Vec<String> {
    store
        .query_messages(chat_id, MessageWindow::Latest, 100)
        .unwrap()
        .into_iter()
        .filter_map(|m| m.text)
        .collect()
}

#[test]
fn deleted_messages_wait_in_the_trash_and_never_come_back_once_purged() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let history = || {
        vec![
            msg("c", 1, "keep"),
            msg("c", 2, "secret"),
            msg("c", 3, "tail"),
        ]
    };
    store.ingest_chat_messages(chat("c"), history()).unwrap();
    store
        .attach_media_file("c", png_upload(2, "p.png", b"photo"))
        .unwrap();
    let media_file = dir.path().join("backup/chats/c").join(
        store.read_messages_jsonl_on_disk("c").unwrap()[1]
            .media
            .clone()
            .unwrap()
            .path,
    );
    assert!(media_file.is_file());
    let secret = id_of(&store, "c", "secret");

    // In the trash: hidden everywhere, still on disk, and a re-import does not add it again.
    assert_eq!(
        store
            .delete_messages("c", std::slice::from_ref(&secret))
            .unwrap(),
        1
    );
    assert_eq!(shown_texts(&store, "c"), ["keep", "tail"]);
    assert_eq!(store.stats().unwrap(), (1, 2));
    assert!(store.list_media(None, 10).unwrap().is_empty());
    assert!(
        store
            .search_messages(
                SearchFilter {
                    query: "secret",
                    ..Default::default()
                },
                20
            )
            .unwrap()
            .is_empty()
    );
    let listing = store.list_trash().unwrap();
    assert_eq!(listing.messages.len(), 1);
    assert_eq!(listing.messages[0].message.text.as_deref(), Some("secret"));
    assert_eq!(
        store
            .ingest_chat_messages(chat("c"), history())
            .unwrap()
            .appended_count,
        0
    );
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(shown_texts(&store, "c"), ["keep", "tail"]);
    assert_eq!(store.list_trash().unwrap().messages.len(), 1);
    let (_, html) = store.export_chat_html("c", None).unwrap().unwrap();
    assert!(!html.contains("secret"));

    // Restored: back where it was.
    assert_eq!(
        store
            .restore_messages("c", std::slice::from_ref(&secret))
            .unwrap(),
        1
    );
    assert_eq!(shown_texts(&store, "c"), ["keep", "secret", "tail"]);
    assert!(store.list_trash().unwrap().messages.is_empty());

    // Removed for good: record and file are gone, and neither a re-import nor a rebuild
    // brings the message back.
    store
        .delete_messages("c", std::slice::from_ref(&secret))
        .unwrap();
    assert_eq!(store.empty_trash().unwrap(), (0, 1));
    assert!(!media_file.exists());
    let on_disk = fs::read_to_string(dir.path().join("backup/chats/c/messages.jsonl")).unwrap();
    assert!(!on_disk.contains("secret"));
    let again = store.ingest_chat_messages(chat("c"), history()).unwrap();
    assert_eq!(again.appended_count + again.backfilled_count, 0);
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(shown_texts(&store, "c"), ["keep", "tail"]);

    // New messages are still stored.
    let mut longer = history();
    longer.push(msg("c", 4, "newer"));
    assert_eq!(
        store
            .ingest_chat_messages(chat("c"), longer)
            .unwrap()
            .appended_count,
        1
    );
    assert_eq!(shown_texts(&store, "c"), ["keep", "tail", "newer"]);
}

#[test]
fn deleted_chats_can_be_restored_merged_or_removed_for_good() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "one"), msg("c", 2, "two")])
        .unwrap();
    store
        .ingest_chat_messages(chat("other"), vec![msg("other", 1, "untouched")])
        .unwrap();

    let trashed = store.delete_chat("c").unwrap();
    assert_eq!(trashed.message_count, 2);
    assert_eq!(store.stats().unwrap(), (1, 1));
    assert!(!dir.path().join("backup/chats/c").exists());
    assert_eq!(store.list_trash().unwrap().chats.len(), 1);
    // Reopening must not see the trash as a chat, nor lose it.
    drop(store);
    let store = open_temp(dir.path());
    assert_eq!(store.stats().unwrap(), (1, 1));
    assert_eq!(store.list_trash().unwrap().chats[0].title, trashed.title);

    assert_eq!(store.restore_chat(&trashed.trash_id).unwrap(), "c");
    assert_eq!(shown_texts(&store, "c"), ["one", "two"]);
    assert!(store.list_trash().unwrap().chats.is_empty());
    assert!(!dir.path().join("backup/chats/c/trashed.json").exists());

    // Deleted, then backed up again before being restored: both parts end up in one chat.
    let trashed = store.delete_chat("c").unwrap();
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 2, "two"), msg("c", 3, "three")])
        .unwrap();
    store.restore_chat(&trashed.trash_id).unwrap();
    assert_eq!(shown_texts(&store, "c"), ["one", "two", "three"]);
    assert!(store.list_trash().unwrap().chats.is_empty());

    // Removed for good, and ids that are not plain folder names are refused.
    let trashed = store.delete_chat("c").unwrap();
    assert!(store.purge_chat("../chats/other").is_err());
    assert!(store.restore_chat("..").is_err());
    assert_eq!(store.empty_trash().unwrap(), (1, 0));
    assert!(store.restore_chat(&trashed.trash_id).is_err());
    assert_eq!(shown_texts(&store, "other"), ["untouched"]);
    assert!(
        !dir.path()
            .join("backup/trash")
            .join(&trashed.trash_id)
            .exists()
    );
}

#[test]
fn only_what_has_been_in_the_trash_long_enough_is_cleared() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    store
        .ingest_chat_messages(chat("c"), vec![msg("c", 1, "old"), msg("c", 2, "recent")])
        .unwrap();
    store
        .ingest_chat_messages(chat("gone"), vec![msg("gone", 1, "x")])
        .unwrap();
    let ids = [id_of(&store, "c", "old"), id_of(&store, "c", "recent")];
    store.delete_messages("c", &ids).unwrap();
    let trashed = store.delete_chat("gone").unwrap();

    // Age one message and the chat past the retention time, as if deleted long ago.
    let long_ago = Local::now().fixed_offset() - chrono::Duration::days(TRASH_RETENTION_DAYS + 1);
    let jsonl = dir.path().join("backup/chats/c/messages.jsonl");
    let aged: String = fs::read_to_string(&jsonl)
        .unwrap()
        .lines()
        .map(|line| {
            let mut m: MessageRecord = serde_json::from_str(line).unwrap();
            if m.text.as_deref() == Some("old") {
                m.deleted_at = Some(long_ago);
            }
            serde_json::to_string(&m).unwrap() + "\n"
        })
        .collect();
    fs::write(&jsonl, aged).unwrap();
    let meta = dir
        .path()
        .join("backup/trash")
        .join(&trashed.trash_id)
        .join("trashed.json");
    let mut aged_chat: TrashedChat = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    aged_chat.deleted_at = long_ago;
    fs::write(&meta, serde_json::to_string(&aged_chat).unwrap()).unwrap();
    store.rebuild_index_from_disk().unwrap();

    assert_eq!(store.purge_expired_trash().unwrap(), (1, 1));
    let left = store.list_trash().unwrap();
    assert!(left.chats.is_empty());
    assert_eq!(left.messages.len(), 1);
    assert_eq!(left.messages[0].message.text.as_deref(), Some("recent"));
}

fn msg_on(chat_id: &str, date: &str, minute: u32, text: &str) -> MessageRecord {
    let mut m = msg(chat_id, minute, text);
    m.timestamp = DateTime::parse_from_rfc3339(&format!("{date}T10:{minute:02}:00+08:00")).unwrap();
    m
}

#[test]
fn a_month_is_archived_removed_only_when_the_archive_is_whole_and_imported_back() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let archives = dir.path().join("cold");
    let october = || {
        vec![
            msg_on("c", "2025-10-03", 1, "october one"),
            msg_on("c", "2025-10-20", 2, "october photo"),
        ]
    };
    let mut all = october();
    all.push(msg_on("c", "2025-11-02", 3, "november"));
    store.ingest_chat_messages(chat("c"), all).unwrap();
    store
        .ingest_chat_messages(chat("d"), vec![msg_on("d", "2025-10-05", 1, "other chat")])
        .unwrap();
    store
        .attach_media_file("c", png_upload(2, "p.png", b"photo"))
        .unwrap();
    let media_path = store.read_messages_jsonl_on_disk("c").unwrap()[1]
        .media
        .clone()
        .unwrap()
        .path;
    let media_file = dir.path().join("backup/chats/c").join(&media_path);

    // Nothing can be archived before a folder is chosen, and not into the backup itself.
    assert!(store.archive_month("2025-10").is_err());
    let inside = dir
        .path()
        .join("backup/cold")
        .to_string_lossy()
        .into_owned();
    assert!(store.set_archive_settings(Some(inside), true).is_err());
    store
        .set_archive_settings(Some(archives.to_string_lossy().into_owned()), true)
        .unwrap();

    // Finished months without an archive are archived by themselves.
    assert_eq!(store.archive_due_months().unwrap(), ["2025-10", "2025-11"]);
    assert!(store.archive_due_months().unwrap().is_empty());
    let overview = store.archive_overview().unwrap();
    let october_status = overview
        .months
        .iter()
        .find(|m| m.month == "2025-10")
        .unwrap();
    assert_eq!(october_status.local_messages, 3);
    assert!(october_status.file_present);
    let entry = october_status.archive.clone().unwrap();
    assert_eq!((entry.chats, entry.messages, entry.media_files), (2, 3, 1));

    // A message that arrives after archiving blocks the removal until the month is archived
    // again: nothing may be removed here that the archive does not hold.
    let mut late = october();
    late.push(msg_on("c", "2025-10-25", 9, "late arrival"));
    late.push(msg_on("c", "2025-11-02", 3, "november"));
    store.ingest_chat_messages(chat("c"), late).unwrap();
    assert!(store.remove_archived_month("2025-10").is_err());
    assert_eq!(shown_texts(&store, "c").len(), 4);
    assert_eq!(store.archive_month("2025-10").unwrap().messages, 4);

    // A damaged archive blocks it too.
    let archive_file = archives.join("GLB-archive-2025-10.zip");
    let good = fs::read(&archive_file).unwrap();
    fs::write(&archive_file, &good[..good.len() / 2]).unwrap();
    assert!(store.remove_archived_month("2025-10").is_err());
    assert_eq!(shown_texts(&store, "c").len(), 4);
    fs::write(&archive_file, &good).unwrap();

    // Removed: the month and its file are gone here, other months stay, and neither a
    // re-import of the same history nor a rebuild brings the month back.
    assert_eq!(store.remove_archived_month("2025-10").unwrap(), 4);
    assert_eq!(shown_texts(&store, "c"), ["november"]);
    assert!(shown_texts(&store, "d").is_empty());
    assert!(!media_file.exists());
    let again = store.ingest_chat_messages(chat("c"), october()).unwrap();
    assert_eq!(again.appended_count + again.backfilled_count, 0);
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(shown_texts(&store, "c"), ["november"]);
    let overview = store.archive_overview().unwrap();
    let october_status = overview
        .months
        .iter()
        .find(|m| m.month == "2025-10")
        .unwrap();
    assert_eq!(october_status.local_messages, 0);
    assert!(october_status.archive.as_ref().unwrap().removed_local);

    // Imported back: everything returns in order, with its file.
    let imported = store
        .import_archive("GLB-archive-2025-10.zip", None)
        .unwrap();
    assert_eq!((imported.chats, imported.messages_added), (2, 4));
    assert_eq!(
        shown_texts(&store, "c"),
        ["october one", "october photo", "late arrival", "november"]
    );
    assert_eq!(shown_texts(&store, "d"), ["other chat"]);
    assert_eq!(fs::read(&media_file).unwrap(), b"photo");
    assert_eq!(
        store
            .import_archive("GLB-archive-2025-10.zip", None)
            .unwrap()
            .messages_added,
        0
    );
    assert!(
        store
            .import_archive("../backup/manifest.json", None)
            .is_err()
    );
}

#[test]
fn the_remote_target_keeps_its_secret_and_knows_what_was_uploaded() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let cold = dir.path().join("cold");
    store
        .set_archive_settings(Some(cold.to_str().unwrap().to_string()), false)
        .unwrap();
    store
        .ingest_chat_messages(chat("c"), vec![msg_on("c", "2025-10-03", 1, "october")])
        .unwrap();
    let webdav = |password: &str| RemoteTarget::Webdav {
        url: "https://dav.example/glb".to_string(),
        username: "me".to_string(),
        password: password.to_string(),
    };

    // Nothing is uploaded anywhere until a target is set.
    let entry = store.archive_month("2025-10").unwrap();
    let sha256 = entry.sha256.clone().unwrap();
    assert_eq!(sha256, file_sha256(&cold.join(&entry.file)).unwrap());
    assert!(store.archives_to_upload().unwrap().is_empty());

    store.set_archive_remote(Some(webdav("s3cret"))).unwrap();
    assert_eq!(store.archives_to_upload().unwrap(), ["2025-10"]);
    // The web interface is told where, never the secret.
    let overview = serde_json::to_string(&store.archive_overview().unwrap()).unwrap();
    assert!(overview.contains("dav.example") && !overview.contains("s3cret"));
    // An empty secret keeps the stored one.
    store.set_archive_remote(Some(webdav(""))).unwrap();
    assert_eq!(store.archive_remote(), Some(webdav("s3cret")));

    // An upload of an older file does not count for the newer one.
    assert!(store.mark_archive_uploaded("2025-10", "0000").is_err());
    store.mark_archive_uploaded("2025-10", &sha256).unwrap();
    assert!(store.archives_to_upload().unwrap().is_empty());
    assert!(
        store
            .archive_file("2025-10")
            .unwrap()
            .0
            .uploaded_at
            .is_some()
    );

    // Archived again, or pointed elsewhere: it has to be uploaded again.
    store
        .ingest_chat_messages(chat("c"), vec![msg_on("c", "2025-10-04", 2, "more")])
        .unwrap();
    store.archive_month("2025-10").unwrap();
    assert_eq!(store.archives_to_upload().unwrap(), ["2025-10"]);
    let (entry, _) = store.archive_file("2025-10").unwrap();
    store
        .mark_archive_uploaded("2025-10", entry.sha256.as_deref().unwrap())
        .unwrap();
    store
        .set_archive_remote(Some(RemoteTarget::S3 {
            endpoint: "https://s3.example".to_string(),
            region: "auto".to_string(),
            bucket: "b".to_string(),
            prefix: String::new(),
            access_key: "k".to_string(),
            // Another kind of target: the old secret is not carried over.
            secret_key: String::new(),
        }))
        .unwrap();
    assert_eq!(store.archives_to_upload().unwrap(), ["2025-10"]);
    assert!(matches!(
        store.archive_remote(),
        Some(RemoteTarget::S3 { secret_key, .. }) if secret_key.is_empty()
    ));
    store.set_archive_remote(None).unwrap();
    assert!(store.archives_to_upload().unwrap().is_empty());
    assert!(store.archive_folder_file("../archives.json").is_err());
}

#[test]
fn an_encrypted_backup_makes_encrypted_archives_that_its_password_opens_anywhere() {
    let dir = tempdir().unwrap();
    let store = open_temp(dir.path());
    let cold = dir.path().join("cold");
    let cold_dir = cold.to_string_lossy().into_owned();
    store
        .ingest_chat_messages(
            chat("c"),
            vec![
                msg_on("c", "2025-10-03", 1, "a secret sentence"),
                msg_on("c", "2025-10-04", 2, "with a photo"),
            ],
        )
        .unwrap();
    store
        .attach_media_file("c", png_upload(2, "p.png", b"photo-bytes"))
        .unwrap();
    store.enable_encryption("correct horse").unwrap();
    store
        .set_archive_settings(Some(cold_dir.clone()), false)
        .unwrap();

    let entry = store.archive_month("2025-10").unwrap();
    assert!(entry.encrypted);
    let archive_file = cold.join("GLB-archive-2025-10.zip");
    let raw = fs::read(&archive_file).unwrap();
    let contains = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
    // Neither content nor names are readable in the file.
    for needle in [
        &b"a secret sentence"[..],
        b"photo-bytes",
        b"messages.jsonl",
        b"chats/",
        b"Chat c",
    ] {
        assert!(!contains(needle), "{}", String::from_utf8_lossy(needle));
    }
    let overview = store.archive_overview().unwrap();
    assert!(overview.encrypted);
    assert!(overview.needs_password.is_empty());

    // The backup that made it removes and imports the month without being asked anything.
    assert_eq!(store.remove_archived_month("2025-10").unwrap(), 2);
    assert!(shown_texts(&store, "c").is_empty());
    let imported = store
        .import_archive("GLB-archive-2025-10.zip", None)
        .unwrap();
    assert_eq!(imported.messages_added, 2);
    assert_eq!(
        shown_texts(&store, "c"),
        ["a secret sentence", "with a photo"]
    );

    // A changed byte is noticed.
    let mut damaged = raw.clone();
    let middle = damaged.len() / 3;
    damaged[middle] ^= 0x55;
    fs::write(&archive_file, &damaged).unwrap();
    assert!(store.remove_archived_month("2025-10").is_err());
    assert_eq!(shown_texts(&store, "c").len(), 2);
    fs::write(&archive_file, &raw).unwrap();

    // Another computer with a backup of its own needs the password, and only the right one.
    let other_dir = tempdir().unwrap();
    let other = open_temp(other_dir.path());
    other.set_archive_settings(Some(cold_dir), false).unwrap();
    let overview = other.archive_overview().unwrap();
    assert_eq!(overview.needs_password, ["GLB-archive-2025-10.zip"]);
    assert!(
        other
            .import_archive("GLB-archive-2025-10.zip", None)
            .is_err()
    );
    assert!(
        other
            .import_archive("GLB-archive-2025-10.zip", Some("wrong horse"))
            .is_err()
    );
    assert!(other.list_chats().unwrap().is_empty());
    let imported = other
        .import_archive("GLB-archive-2025-10.zip", Some("correct horse"))
        .unwrap();
    assert_eq!(imported.messages_added, 2);
    assert_eq!(
        shown_texts(&other, "c"),
        ["a secret sentence", "with a photo"]
    );
    let media = other.read_messages_jsonl_on_disk("c").unwrap()[1]
        .media
        .clone()
        .unwrap();
    assert_eq!(
        other.read_media_bytes("c", &media.path).unwrap().unwrap(),
        b"photo-bytes"
    );
}
