//! Backups that several sources wrote to, and backups from before that was possible.

use super::*;
use chrono::{DateTime, FixedOffset};
use glb_model::{
    ChatCoverage, MessageSource, Reading, ReadingGap, ReadingMethod, ReadingPlatform, ReadingRun,
    ReadingSource, UNKNOWN_SENDER_ID, Untold,
};

pub(super) const CHAT: &str = "chat_txt_5dbcf8c0aaae8477";
pub(super) const PASSWORD: &str = "correct horse";

pub(super) fn at(time: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(&format!("{time}:00+08:00")).unwrap()
}

pub(super) fn window() -> ReadingSource {
    ReadingSource {
        method: ReadingMethod::UiTree,
        platform: Some(ReadingPlatform::Android),
    }
}

pub(super) fn read(
    id: usize,
    time: &str,
    sender: &str,
    text: &str,
    source: ReadingSource,
) -> MessageRecord {
    let kind = MessageType::from_placeholder(text).unwrap_or(MessageType::Text);
    MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: format!("msg_read_{id}"),
        chat_id: CHAT.into(),
        seq: 0,
        timestamp: at(time),
        timestamp_precision: TimestampPrecision::Minute,
        sender: Sender {
            id: format!("u_{sender}"),
            display_name: sender.into(),
        },
        msg_type: kind,
        text: Some(text.into()),
        media: None,
        reply_to: None,
        unsent: false,
        edited: false,
        reactions: vec![],
        source: MessageSource::LinePc,
        raw: None,
        deleted_at: None,
        readings: vec![Reading::new(source, Some(at("2026-03-20T09:00")))],
    }
}

/// The same chat as in the stored backups, as the window shows it: one word differs, a photo
/// and a newer message more, and one message of a sender LINE does not tell.
pub(super) fn from_the_window() -> Vec<MessageRecord> {
    let say = |id, time, sender, text| read(id, time, sender, text, window());
    let mut notice = say(7, "2026-03-14T06:58", "System", "小安已收回訊息");
    notice.msg_type = MessageType::System;
    notice.sender.id = "system".into();
    notice.readings[0].untold.push(Untold::Time);
    let mut unknown = say(12, "2026-03-14T15:41", "", "收到");
    unknown.sender.id = UNKNOWN_SENDER_ID.into();
    unknown.readings[0].untold.push(Untold::Sender);
    vec![
        say(1, "2026-03-13T21:04", "小安", "明天七點在捷運站集合可以嗎"),
        say(2, "2026-03-13T21:05", "阿哲", "可以，我帶瓦斯爐"),
        say(
            3,
            "2026-03-13T21:05",
            "本人",
            "我負責買早餐，大家要吃什麼呢",
        ),
        say(4, "2026-03-13T21:07", "小安", "[貼圖]"),
        say(
            5,
            "2026-03-13T21:09",
            "阿哲",
            "蛋餅加大冰奶\n記得幫我拿吸管",
        ),
        say(6, "2026-03-14T06:58", "本人", "我到了，在二號出口"),
        notice,
        say(8, "2026-03-14T07:01", "小安", "[照片]"),
        say(9, "2026-03-14T07:03", "阿哲", "好"),
        say(10, "2026-03-14T07:03", "阿哲", "好"),
        say(11, "2026-03-14T15:40", "本人", "今天辛苦了"),
        unknown,
    ]
}

pub(super) fn info() -> ChatInfo {
    ChatInfo {
        more: Default::default(),
        chat_id: CHAT.into(),
        title: "週末爬山小隊".into(),
        is_group: true,
        members: vec![],
        line_room_mid: None,
        previous_titles: vec![],
    }
}

/// A copy of a backup written by version 0.2.0, opened by this one.
pub(super) fn old_backup(name: &str) -> (tempfile::TempDir, BackupStore) {
    let dir = tempfile::tempdir().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/v0.2.0");
    copy_all(&from.join(name), &dir.path().join("backup"));
    let store = BackupStore::open(
        dir.path().join("backup"),
        dir.path().join("index.db"),
        Edition::Desktop,
    )
    .unwrap();
    if name == "encrypted" {
        assert!(store.is_locked());
        store.unlock_encryption(PASSWORD).unwrap();
    }
    (dir, store)
}

fn copy_all(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_all(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn all(store: &BackupStore) -> Vec<MessageRecord> {
    store
        .query_messages(CHAT, crate::MessageWindow::Latest, 2000)
        .unwrap()
}

fn texts(messages: &[MessageRecord]) -> Vec<&str> {
    messages.iter().filter_map(|m| m.text.as_deref()).collect()
}

#[test]
fn a_backup_of_version_0_2_0_is_read_as_it_is() {
    for name in ["plain", "encrypted"] {
        let (dir, store) = old_backup(name);
        let log = dir
            .path()
            .join(format!("backup/chats/{CHAT}/messages.jsonl"));
        let before = fs::read(&log).unwrap();

        assert_eq!(store.stats().unwrap(), (1, 9), "{name}");
        let messages = all(&store);
        assert_eq!(messages.len(), 9);
        assert!(messages.iter().all(|m| m.readings.is_empty()));
        assert!(!messages[0].readings_differ());
        let only = &messages[0].all_readings()[0];
        assert_eq!(only.source.method, ReadingMethod::TxtExport);
        assert_eq!(store.list_trash().unwrap().messages.len(), 1);
        assert!(store.list_chats().unwrap()[0].coverage.is_none());
        assert!(store.verify_backup_integrity().unwrap().healthy);
        // Reading changes nothing: an older version can still open it.
        assert_eq!(fs::read(&log).unwrap(), before, "{name}");
    }
}

#[test]
fn a_second_source_adds_to_an_old_backup_and_takes_nothing_away() {
    for name in ["plain", "encrypted"] {
        let (dir, store) = old_backup(name);
        let out = store
            .ingest_history_backfill(info(), from_the_window())
            .unwrap();
        assert_eq!(out.result.appended_count, 2, "{name}");
        assert_eq!(out.result.differing_count, 1);
        assert_eq!(out.result.not_in_source_count, 0);
        assert_eq!(out.matched_ids.len(), 10);

        let messages = all(&store);
        assert_eq!(messages.len(), 11);
        // The export is believed for the words, and what the window said is kept beside it.
        let differing: Vec<_> = messages.iter().filter(|m| m.readings_differ()).collect();
        assert_eq!(texts_of(&differing), ["我負責買早餐，大家要吃什麼"]);
        assert_eq!(differing[0].readings.len(), 2);
        assert_eq!(
            differing[0].readings[1].text.as_deref(),
            Some("我負責買早餐，大家要吃什麼呢")
        );
        assert!(differing[0].readings[1].sender.is_none());
        // The notice keeps the time LINE's export has for it.
        let notice = messages
            .iter()
            .find(|m| m.msg_type == MessageType::System)
            .unwrap();
        assert_eq!(notice.timestamp, at("2026-03-14T07:00"));
        assert!(notice.time_is_told() && !notice.readings_differ());
        // The photo that was attached stays; a deleted message stays deleted.
        assert!(messages.iter().any(|m| m.media.is_some()));
        assert_eq!(store.list_trash().unwrap().messages.len(), 1);
        assert!(!messages.last().unwrap().sender_is_told());
        assert_eq!(store.list_chats().unwrap()[0].differing_count, 1);
        assert_eq!(store.differing_messages(CHAT, 10).unwrap().len(), 1);

        // The same again changes nothing, not even the file.
        let log = dir
            .path()
            .join(format!("backup/chats/{CHAT}/messages.jsonl"));
        let before = store.cipher.read_file(&log).unwrap();
        let again = store
            .ingest_history_backfill(info(), from_the_window())
            .unwrap();
        assert_eq!(again.result.appended_count, 0);
        assert_eq!(store.cipher.read_file(&log).unwrap(), before);

        // The index can be made anew from the files and says the same.
        store.rebuild_index_from_disk().unwrap();
        assert_eq!(
            serde_json::to_string(&all(&store)).unwrap(),
            serde_json::to_string(&messages).unwrap()
        );
    }
}

fn texts_of<'a>(messages: &[&'a MessageRecord]) -> Vec<&'a str> {
    messages.iter().filter_map(|m| m.text.as_deref()).collect()
}

#[test]
fn an_index_of_version_0_2_0_is_brought_up_to_date() {
    let (dir, store) = old_backup("plain");
    drop(store);
    let index = dir.path().join("index.db");
    {
        let conn = Connection::open(&index).unwrap();
        conn.execute_batch(
            "ALTER TABLE messages DROP COLUMN readings_json;
             ALTER TABLE messages DROP COLUMN differs;
             ALTER TABLE chats DROP COLUMN coverage_json;
             UPDATE meta SET value = '2' WHERE key = 'normalize_ver';",
        )
        .unwrap();
    }
    let store = BackupStore::open(dir.path().join("backup"), index, Edition::Desktop).unwrap();
    assert_eq!(all(&store).len(), 9);
}

pub(super) fn run(from: &str, to: &str) -> ReadingRun {
    ReadingRun {
        source: window(),
        read_at: at("2026-03-20T09:00"),
        from: at(from),
        to: at(to),
        messages: 10,
        reached_start: Some(false),
        ended: Some("time".into()),
        gaps: vec![],
        gaps_elsewhere: 0,
        by_name_only: false,
    }
}

#[test]
fn how_whole_a_chat_is_follows_its_readings() {
    let (_dir, store) = old_backup("plain");
    store.delete_chat(CHAT).unwrap();
    store
        .ingest_history_backfill(info(), from_the_window())
        .unwrap();
    let mut first = run("2026-03-13T21:04", "2026-03-14T15:41");
    first.gaps.push(ReadingGap {
        after: at("2026-03-13T21:09"),
        before: at("2026-03-14T06:58"),
    });
    let known = store.record_reading_run(CHAT, first).unwrap().unwrap();
    assert!(!known.is_complete());
    assert_eq!(known.read_back_to, Some(at("2026-03-13T21:04")));
    assert_eq!(known.ended.as_deref(), Some("time"));
    assert_eq!(known.gaps.len(), 1);
    let listed = store.list_chats().unwrap()[0].coverage.clone();
    assert_eq!(listed.as_ref(), Some(&known));
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(store.list_chats().unwrap()[0].coverage, listed);

    // A later reading that runs over the place closes it, and the runs stay one.
    let known = store
        .record_reading_run(CHAT, run("2026-03-13T21:05", "2026-03-15T10:00"))
        .unwrap()
        .unwrap();
    assert!(known.gaps.is_empty());
    assert_eq!(store.reading_runs(CHAT).unwrap().len(), 1);
    assert_eq!(known.read_back_to, Some(at("2026-03-13T21:04")));

    // LINE's own export has the beginning.
    let mut export = run("2026-03-13T21:04", "2026-03-14T07:03");
    export.source = ReadingMethod::TxtExport.into();
    export.reached_start = None;
    export.ended = None;
    let known = store.record_reading_run(CHAT, export).unwrap().unwrap();
    assert!(known.is_complete());
}

#[test]
fn the_beginning_a_computer_has_is_not_the_beginning_of_the_chat() {
    let begun = |platform: ReadingPlatform, from: &str| {
        let mut run = run(from, "2026-03-15T10:00");
        run.source.platform = Some(platform);
        run.reached_start = Some(true);
        run.ended = Some("beginning".into());
        run
    };
    let windows = begun(ReadingPlatform::Windows, "2026-03-13T21:04");
    let known = ChatCoverage::of(std::slice::from_ref(&windows)).unwrap();
    assert_eq!(known.beginning_of, Some(ReadingPlatform::Windows));
    assert!(known.whole);
    assert_eq!(known.read_back_to, Some(at("2026-03-13T21:04")));

    // Another device went further back, though not to the beginning.
    let mut mac = run("2026-02-01T09:00", "2026-03-15T10:00");
    mac.source.platform = Some(ReadingPlatform::Macos);
    let known = ChatCoverage::of(&[windows.clone(), mac]).unwrap();
    assert!(!known.whole && known.beginning_of.is_none());
    assert_eq!(known.read_back_to, Some(at("2026-02-01T09:00")));

    // The phone came to the beginning.
    let phone = begun(ReadingPlatform::Android, "2026-01-05T08:00");
    let known = ChatCoverage::of(&[windows.clone(), phone]).unwrap();
    assert!(known.is_complete() && known.beginning_of.is_none());

    let mut export = run("2026-01-05T08:00", "2026-03-15T10:00");
    export.source = ReadingMethod::TxtExport.into();
    export.reached_start = None;
    let known = ChatCoverage::of(&[windows, export]).unwrap();
    assert!(known.is_complete() && known.read_back_to.is_none());
}

#[test]
fn quotation_marks_version_0_2_0_kept_are_mended_by_the_same_export() {
    let (_dir, store) = old_backup("plain");
    store.delete_chat(CHAT).unwrap();
    let bare = from_the_window()[0].clone();
    let message = |id: &str, time: &str, text: &str| MessageRecord {
        more: Default::default(),
        id: id.into(),
        timestamp: at(time),
        text: Some(text.into()),
        source: MessageSource::TxtImport,
        readings: vec![],
        ..bare.clone()
    };
    let old = vec![
        message("msg_1", "2026-03-13T21:04", "\"集合：\n捷運站\""),
        message("msg_2", "2026-03-13T21:04", "\"集合：\n捷運站\""),
        message("msg_3", "2026-03-13T21:05", "好"),
    ];
    store.ingest_history_backfill(info(), old).unwrap();
    let new = vec![
        message("msg_4", "2026-03-13T21:04", "集合：\n捷運站"),
        message("msg_5", "2026-03-13T21:04", "集合：\n捷運站"),
        message("msg_6", "2026-03-13T21:05", "好"),
        // Somebody's own quotation marks are part of the text.
        message("msg_7", "2026-03-13T21:06", "\"他說：\n不行\""),
    ];
    for _ in 0..2 {
        store.ingest_history_backfill(info(), new.clone()).unwrap();
        let texts: Vec<_> = store
            .read_messages_jsonl_on_disk(CHAT)
            .unwrap()
            .into_iter()
            .map(|m| m.text.unwrap())
            .collect();
        assert_eq!(
            texts,
            ["集合：\n捷運站", "集合：\n捷運站", "好", "\"他說：\n不行\""]
        );
    }
}

#[test]
fn an_archive_and_the_trash_keep_what_the_sources_said() {
    for name in ["plain", "encrypted"] {
        let (dir, store) = old_backup(name);
        let picture = [b"\x89PNG\r\n\x1a\n".as_slice(), b"screen"].concat();
        let paths = store
            .store_screens(CHAT, "run-1", [("0001.png".to_string(), picture.clone())])
            .unwrap();
        let mut messages = from_the_window();
        for m in &mut messages[..3] {
            m.readings[0].screens = vec![paths["0001.png"].clone()];
        }
        store.ingest_history_backfill(info(), messages).unwrap();
        store
            .record_reading_run(CHAT, run("2026-03-13T21:04", "2026-03-14T15:41"))
            .unwrap();
        let screen = &paths["0001.png"];
        assert_eq!(
            store.read_media_bytes(CHAT, screen).unwrap(),
            Some(picture.clone())
        );
        if name == "encrypted" {
            let raw = fs::read(store.chat_dir(CHAT).join(screen)).unwrap();
            assert!(!raw.windows(6).any(|w| w == b"screen"));
        }
        let before = all(&store);

        // Out to an archive, off this computer, and back.
        let target = dir.path().join("archives");
        fs::create_dir_all(&target).unwrap();
        store
            .set_archive_settings(Some(target.display().to_string()), false)
            .unwrap();
        let entry = store.archive_month("2026-03").unwrap();
        assert_eq!(store.remove_archived_month("2026-03").unwrap(), 11);
        assert!(all(&store).is_empty());
        assert_eq!(store.read_media_bytes(CHAT, screen).unwrap(), None);
        store.import_archive(&entry.file, None).unwrap();
        let after = all(&store);
        assert_eq!(texts(&after), texts(&before));
        for (a, b) in after.iter().zip(&before) {
            assert_eq!(a.readings, b.readings, "{name}: {:?}", a.text);
        }
        assert_eq!(
            store.read_media_bytes(CHAT, screen).unwrap(),
            Some(picture.clone())
        );

        // To the trash and back, with nothing lost.
        let trashed = store.delete_chat(CHAT).unwrap();
        store.restore_chat(&trashed.trash_id).unwrap();
        assert_eq!(all(&store).len(), 11);
        assert!(all(&store).iter().any(|m| m.readings_differ()));

        // A message that is removed for good takes the pictures it is on with it.
        let gone = all(&store)[0].id.clone();
        store
            .delete_messages(CHAT, std::slice::from_ref(&gone))
            .unwrap();
        store.purge_messages(CHAT, &[gone]).unwrap();
        assert_eq!(store.read_media_bytes(CHAT, screen).unwrap(), None);
        assert!(
            all(&store)
                .iter()
                .flat_map(|m| &m.readings)
                .all(|r| r.screens.is_empty())
        );
        assert!(store.verify_backup_integrity().unwrap().healthy);
    }
}

#[test]
fn a_reading_after_the_archive_keeps_the_month_here() {
    let (dir, store) = old_backup("plain");
    let target = dir.path().join("archives");
    fs::create_dir_all(&target).unwrap();
    store
        .set_archive_settings(Some(target.display().to_string()), false)
        .unwrap();
    store.archive_month("2026-03").unwrap();
    store
        .ingest_history_backfill(info(), from_the_window()[..5].to_vec())
        .unwrap();
    assert!(store.remove_archived_month("2026-03").is_err());
    assert_eq!(all(&store).len(), 9);
}

#[test]
fn exports_say_which_sources_had_a_message() {
    let (_dir, store) = old_backup("plain");
    store
        .ingest_history_backfill(info(), from_the_window())
        .unwrap();
    let range = DateRange::default();
    let (_, csv) = store
        .export_chat_data(CHAT, DataExportFormat::Csv, range)
        .unwrap()
        .unwrap();
    assert!(csv.contains("\"txt-export ui-tree@android\""));
    assert!(csv.contains("ui-tree@android: 我負責買早餐，大家要吃什麼呢"));
    let (_, json) = store
        .export_chat_data(CHAT, DataExportFormat::Json, range)
        .unwrap()
        .unwrap();
    assert!(json.contains("\"readings\""));
    let (_, html) = store.export_chat_html(CHAT, None).unwrap().unwrap();
    assert_eq!(html.matches("各來源不同").count(), 1);
    assert!(html.contains("未知的傳送者"));
}

#[test]
fn another_chat_of_the_same_name_is_not_mixed_in() {
    let (_dir, store) = old_backup("plain");
    let mut other = Vec::new();
    for n in 0..30 {
        let time = format!("2026-03-13T21:{:02}", 5 + n);
        other.push(read(
            n,
            &time,
            "Mia Lin",
            &format!("別的聊天室 {n}{n}{n}"),
            window(),
        ));
    }
    other.push(read(
        99,
        "2026-03-14T07:03",
        "Mia Lin",
        "另一個聊天室的最後一則",
        window(),
    ));
    let out = store.ingest_history_backfill(info(), other).unwrap();
    assert!(out.result.left_out_count > 20, "{:?}", out.result);
    assert_eq!(all(&store).len(), 9);
}

/// Fields this version does not know, as a newer one or another program may have written them.
#[test]
fn what_is_not_known_stays_when_a_file_is_written_again() {
    let (dir, store) = old_backup("plain");
    let backup = dir.path().join("backup");
    let chat = store.chat_dir(CHAT);
    let messages = chat.join("messages.jsonl");
    let with_more = |line: &str| {
        let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
        value["of_later"] = serde_json::json!({ "kept": [1, "二"] });
        if value["media"].is_object() {
            value["media"]["of_later"] = serde_json::json!(true);
        }
        value.to_string()
    };
    let lines = std::fs::read_to_string(&messages).unwrap();
    let count = lines.lines().count();
    let lines: Vec<String> = lines.lines().map(with_more).collect();
    std::fs::write(&messages, lines.join("\n") + "\n").unwrap();
    for file in [chat.join("chat.json"), backup.join("manifest.json")] {
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, with_more(&text)).unwrap();
    }

    store
        .ingest_with_mapping(info(), from_the_window())
        .unwrap();
    let all = store.read_messages_jsonl_on_disk(CHAT).unwrap();
    store.delete_messages(CHAT, &[all[0].id.clone()]).unwrap();

    let after = std::fs::read_to_string(&messages).unwrap();
    assert!(after.lines().count() > count);
    let kept = after
        .lines()
        .filter(|l| l.contains("\"of_later\":{\"kept\":[1,\"二\"]}"));
    assert_eq!(kept.count(), count);
    for file in [chat.join("chat.json"), backup.join("manifest.json")] {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(value["of_later"]["kept"][1], "二", "{}", file.display());
    }
}
