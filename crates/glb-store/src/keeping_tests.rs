//! What must never be lost, and what must never come back.

use super::readings::id_of_title;
use super::readings_tests::*;
use super::*;
use glb_model::{
    ChatCoverage, MediaAttachment, ReadingMethod, ReadingPlatform, ReadingSource, Untold,
};

fn txt() -> ReadingSource {
    ReadingMethod::TxtExport.into()
}

fn mac() -> ReadingSource {
    ReadingSource {
        method: ReadingMethod::UiTree,
        platform: Some(ReadingPlatform::Macos),
    }
}

fn new_store() -> (tempfile::TempDir, BackupStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = BackupStore::open(
        dir.path().join("backup"),
        dir.path().join("index.db"),
        Edition::Desktop,
    )
    .unwrap();
    (dir, store)
}

fn chat(id: &str, title: &str) -> ChatInfo {
    ChatInfo {
        more: Default::default(),
        chat_id: id.into(),
        title: title.into(),
        ..info()
    }
}

/// The identifier and the title a chat gets.
pub(super) trait Place {
    fn place(&self, title: &str, messages: &[MessageRecord]) -> Result<(String, String)>;
}

impl Place for BackupStore {
    fn place(&self, title: &str, messages: &[MessageRecord]) -> Result<(String, String)> {
        let found = self.match_chat(title, messages)?;
        Ok((found.chat_id, found.title))
    }
}

/// Every message of a chat as one line, in the order they are kept.
fn lines(store: &BackupStore, id: &str) -> Vec<String> {
    let records = store.read_messages_jsonl_on_disk(id).unwrap();
    let line = |m: &MessageRecord| {
        format!(
            "{} {} {}",
            m.timestamp.format("%H:%M"),
            m.sender.display_name,
            m.text.clone().unwrap_or_default()
        )
    };
    records.iter().map(line).collect()
}

/// Ten messages of one hour of that year.
fn ten(year: &str, words: &str) -> Vec<MessageRecord> {
    (0..10)
        .map(|i| {
            let time = format!("{year}-03-13T10:{i:02}");
            read(i, &time, "Amy", &format!("{words}{i}號內容"), window())
        })
        .collect()
}

fn ingest(store: &BackupStore, id: &str, title: &str, records: Vec<MessageRecord>) {
    let outcome = store
        .ingest_history_backfill(chat(id, title), records)
        .unwrap();
    assert_eq!(outcome.result.left_out_count, 0);
}

fn png(shade: u8) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend([shade; 40]);
    bytes
}

#[test]
fn a_chat_from_the_trash_that_does_not_fit_the_one_there_is_put_beside_it() {
    let (_dir, store) = new_store();
    let (id, title) = store.place("Amy", &ten("2024", "甲")).unwrap();
    ingest(&store, &id, &title, ten("2024", "甲"));
    let trashed = store.delete_chat(&id).unwrap();
    ingest(&store, &id, &title, ten("2024", "乙丙丁"));

    let restored = store.restore_chat(&trashed.trash_id).unwrap();
    assert_ne!(restored, id);
    assert_eq!(lines(&store, &id).len(), 10);
    assert_eq!(lines(&store, &restored).len(), 10);
    assert!(lines(&store, &restored)[0].contains('甲'));
    assert!(store.list_trash().unwrap().chats.is_empty());
    let found = store.get_chat(&restored).unwrap().unwrap();
    assert_eq!(found.title, "Amy (2)");
    assert_eq!(store.stats().unwrap(), (2, 20));
    let shown = store
        .query_messages(&restored, MessageWindow::Latest, 100)
        .unwrap();
    assert!(shown.iter().all(|m| m.chat_id == restored));
}

#[test]
fn photos_from_the_trash_do_not_hide_behind_others_of_the_same_name() {
    let (_dir, store) = new_store();
    let photo = |id, time: &str, shade: u8| {
        let mut m = read(id, time, "Amy", "[照片]", window());
        m.media = Some(MediaAttachment {
            more: Default::default(),
            path: "media/2024/03/1_photo.png".into(),
            mime: Some("image/png".into()),
            size: Some(48),
            sha256: Some(sha256_hex(&png(shade))),
        });
        m
    };
    let path = |store: &BackupStore| store.chat_dir(CHAT).join("media/2024/03/1_photo.png");
    ingest(&store, CHAT, "Amy", vec![photo(1, "2024-03-01T10:00", 1)]);
    atomic_write(&path(&store), &png(1)).unwrap();
    let trashed = store.delete_chat(CHAT).unwrap();
    ingest(&store, CHAT, "Amy", vec![photo(2, "2024-03-02T10:00", 2)]);
    atomic_write(&path(&store), &png(2)).unwrap();

    store.restore_chat(&trashed.trash_id).unwrap();
    let kept: Vec<Vec<u8>> = store
        .read_messages_jsonl_on_disk(CHAT)
        .unwrap()
        .iter()
        .map(|m| {
            let path = &m.media.as_ref().unwrap().path;
            store.read_media_bytes(CHAT, path).unwrap().unwrap()
        })
        .collect();
    assert_eq!(kept, [png(1), png(2)]);
}

#[test]
fn an_archive_that_does_not_fit_the_chat_there_is_put_beside_it() {
    let (dir, store) = new_store();
    ingest(&store, CHAT, "Amy", ten("2024", "甲"));
    let folder = dir.path().join("archives");
    fs::create_dir_all(&folder).unwrap();
    store
        .set_archive_settings(Some(folder.display().to_string()), false)
        .unwrap();
    let entry = store.archive_month("2024-03").unwrap();
    let trashed = store.delete_chat(CHAT).unwrap();
    store.purge_chat(&trashed.trash_id).unwrap();
    ingest(&store, CHAT, "Amy", ten("2024", "乙丙丁"));

    let came = store.import_archive(&entry.file, None).unwrap();
    assert_eq!((came.messages_in_archive, came.messages_added), (10, 10));
    assert_eq!(lines(&store, CHAT).len(), 10);
    assert_eq!(store.stats().unwrap(), (2, 20));
    // Once more: it is the same chat again, not a third one.
    let again = store.import_archive(&entry.file, None).unwrap();
    assert_eq!(again.messages_added, 0);
    assert_eq!(store.stats().unwrap(), (2, 20));
}

#[test]
fn the_trash_is_encrypted_with_the_backup_and_opened_with_it() {
    let (dir, store) = new_store();
    let said = || {
        vec![read(
            1,
            "2026-03-13T21:00",
            "小安",
            "祕密的一句話",
            window(),
        )]
    };
    let plain_files = || {
        let mut files = Vec::new();
        walk_files(&dir.path().join("backup"), &mut files).unwrap();
        files.retain(|file| String::from_utf8_lossy(&fs::read(file).unwrap()).contains("祕密"));
        files.len()
    };
    ingest(&store, CHAT, "小安", said());
    store.delete_chat(CHAT).unwrap();
    let folder = dir.path().join("archives");
    fs::create_dir_all(&folder).unwrap();
    store
        .set_archive_settings(Some(folder.display().to_string()), true)
        .unwrap();
    store.enable_encryption(PASSWORD).unwrap();
    assert_eq!(plain_files(), 0);
    let settings = fs::read(dir.path().join("backup/archives.json")).unwrap();
    assert!(!String::from_utf8_lossy(&settings).contains("archives"));

    ingest(&store, CHAT, "小安", said());
    let trashed = store.delete_chat(CHAT).unwrap();
    store.disable_encryption(PASSWORD).unwrap();
    assert_eq!(store.list_trash().unwrap().chats.len(), 2);
    store.restore_chat(&trashed.trash_id).unwrap();
    assert_eq!(lines(&store, CHAT).len(), 1);
    assert!(store.archive_overview().unwrap().auto);
}

#[test]
fn a_trash_that_was_left_readable_is_encrypted_at_the_next_unlock() {
    let (dir, store) = new_store();
    let said = vec![read(
        1,
        "2026-03-13T21:00",
        "小安",
        "祕密的一句話",
        window(),
    )];
    ingest(&store, CHAT, "小安", said);
    let trashed = store.delete_chat(CHAT).unwrap();
    let file = dir
        .path()
        .join("backup/trash")
        .join(&trashed.trash_id)
        .join("messages.jsonl");
    let readable = fs::read(&file).unwrap();
    store.enable_encryption(PASSWORD).unwrap();
    // As version 0.2.0 left it.
    fs::write(&file, &readable).unwrap();
    drop(store);
    let store = BackupStore::open(
        dir.path().join("backup"),
        dir.path().join("index.db"),
        Edition::Desktop,
    )
    .unwrap();
    store.unlock_encryption(PASSWORD).unwrap();
    assert_ne!(fs::read(&file).unwrap(), readable);
    assert_eq!(store.list_trash().unwrap().chats.len(), 1);
}

#[test]
fn building_the_index_again_takes_no_message_away() {
    let (_dir, store) = new_store();
    let say = |id, time, text| read(id, time, "小安", text, window());
    ingest(
        &store,
        CHAT,
        "小安",
        vec![
            say(1, "2026-03-13T08:00", "哈哈"),
            say(2, "2026-03-13T08:00", "哈哈"),
            say(3, "2026-03-13T09:00", "早安大家好"),
            say(4, "2026-03-13T09:30", "這句後來讀不到"),
            say(5, "2026-03-13T11:00", "十一點了喔"),
        ],
    );
    let mut notice = say(8, "2026-03-13T10:00", "阿哲加入聊天");
    notice.msg_type = MessageType::System;
    notice.sender.id = "system".into();
    notice.sender.display_name = "System".into();
    notice.readings[0].untold.push(Untold::Time);
    ingest(
        &store,
        CHAT,
        "小安",
        vec![
            say(6, "2026-03-13T09:00", "早安大家好"),
            say(7, "2026-03-13T10:00", "十點的新訊息"),
            notice,
            say(9, "2026-03-13T11:00", "十一點了喔"),
        ],
    );
    let kept = lines(&store, CHAT);
    // The notice stands where the source had it: behind the message of ten o'clock.
    assert_eq!(
        kept[3..6],
        [
            "09:30 小安 這句後來讀不到",
            "10:00 小安 十點的新訊息",
            "10:00 System 阿哲加入聊天"
        ]
    );
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(lines(&store, CHAT), kept);

    // Also where an earlier version left them out of order.
    let dir = store.chat_dir(CHAT);
    let mut log = MessageLog::load(&dir, &store.cipher).unwrap();
    log.records.swap(3, 5);
    log.rewrite(&store.cipher).unwrap();
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(lines(&store, CHAT).len(), kept.len());
}

/// As [`purge`] for a notice, for which one of them guessed the time.
#[test]
fn a_notice_removed_for_good_stays_away_whatever_time_is_guessed() {
    let notice = |time, guessed| {
        let mut m = read(2, time, "System", "阿哲加入聊天", window());
        m.msg_type = MessageType::System;
        m.sender.id = "system".into();
        if guessed {
            m.readings[0].untold.push(Untold::Time);
        }
        m
    };
    let told = notice("2026-03-13T21:10", false);
    let (_dir, store) = new_store();
    ingest(&store, CHAT, "小安", vec![told.clone()]);
    let id = vec![
        store.read_messages_jsonl_on_disk(CHAT).unwrap()[0]
            .id
            .clone(),
    ];
    store.delete_messages(CHAT, &id).unwrap();
    store.purge_messages(CHAT, &id).unwrap();
    let another_day = notice("2026-05-13T21:10", true);
    ingest(
        &store,
        CHAT,
        "小安",
        vec![notice("2026-03-14T06:58", true), another_day],
    );
    assert_eq!(lines(&store, CHAT).len(), 1);
}

/// Read by two sources, removed for good, read by both again.
fn purge(first: MessageRecord, second: MessageRecord) -> Vec<String> {
    let (_dir, store) = new_store();
    let around = |middle: &MessageRecord, source| {
        vec![
            read(1, "2026-03-13T21:00", "小安", "第一句話在這裡", source),
            middle.clone(),
            read(3, "2026-03-13T21:20", "小安", "最後一句在這裡", source),
        ]
    };
    let first = around(&first, txt());
    let second = around(&second, window());
    ingest(&store, CHAT, "小安", first.clone());
    ingest(&store, CHAT, "小安", second.clone());
    let kept = store.read_messages_jsonl_on_disk(CHAT).unwrap();
    assert_eq!(kept.len(), 3, "{:?}", lines(&store, CHAT));
    let id = vec![kept[1].id.clone()];
    store.delete_messages(CHAT, &id).unwrap();
    store.purge_messages(CHAT, &id).unwrap();
    ingest(&store, CHAT, "小安", second);
    ingest(&store, CHAT, "小安", first);
    lines(&store, CHAT)
}

#[test]
fn what_was_removed_for_good_stays_away_whoever_reads_it() {
    let say = |sender, text, source| read(2, "2026-03-13T21:10", sender, text, source);
    let cut = |mut m: MessageRecord| {
        m.readings[0].cut = true;
        m
    };
    let untold = |mut m: MessageRecord| {
        m.msg_type = MessageType::Unknown;
        m.readings[0].untold.push(Untold::Kind);
        m
    };
    let long = "這是一段很長的話，".repeat(12);
    let beginning: String = long.chars().take(60).collect();
    for (what, first, second) in [
        (
            "a picture in it",
            say("小安", "好(happy)", txt()),
            say("小安", "好(emoji)", window()),
        ),
        (
            "a space",
            say("小安", "明天 七點見", txt()),
            say("小安", "明天七點見", window()),
        ),
        (
            "the same",
            say("小安", "明天七點見", txt()),
            say("小安", "明天七點見", window()),
        ),
        (
            "the user's name",
            say("小李", "明天七點見", txt()),
            say("本人", "明天七點見", window()),
        ),
        (
            "only the beginning",
            say("小安", &long, txt()),
            cut(say("小安", &beginning, window())),
        ),
        (
            "text of no kind",
            say("小安", "明天七點見", txt()),
            untold(say("小安", "[media]", window())),
        ),
        (
            "no kind",
            say("小安", "[照片]", txt()),
            untold(say("小安", "[media]", window())),
        ),
    ] {
        assert_eq!(purge(first, second).len(), 2, "{what}");
    }
}

#[test]
fn only_what_was_removed_for_good_stays_away() {
    let (_dir, store) = new_store();
    let say = |id, sender, text: &str| read(id, "2026-03-13T21:10", sender, text, window());
    let first = read(1, "2026-03-13T21:00", "小安", "第一句話在這裡", window());
    ingest(
        &store,
        CHAT,
        "小安",
        vec![first.clone(), say(2, "本人", "好"), say(3, "本人", "好")],
    );
    let id = vec![
        store.read_messages_jsonl_on_disk(CHAT).unwrap()[1]
            .id
            .clone(),
    ];
    store.delete_messages(CHAT, &id).unwrap();
    store.purge_messages(CHAT, &id).unwrap();
    // The other one of the two stays, and somebody else said the same, or the user something
    // else.
    let again = vec![
        first,
        say(4, "本人", "好"),
        say(5, "本人", "好"),
        say(6, "小安", "好"),
        say(7, "本人", "好(sad)"),
    ];
    ingest(&store, CHAT, "小安", again);
    assert_eq!(
        lines(&store, CHAT)[1..],
        ["21:10 本人 好", "21:10 小安 好", "21:10 本人 好(sad)"]
    );
}

#[test]
fn an_archived_month_stays_away_whoever_reads_it() {
    let (dir, store) = old_backup("plain");
    store
        .ingest_history_backfill(info(), from_the_window())
        .unwrap();
    let folder = dir.path().join("archives");
    fs::create_dir_all(&folder).unwrap();
    store
        .set_archive_settings(Some(folder.display().to_string()), false)
        .unwrap();
    let entry = store.archive_month("2026-03").unwrap();
    let removed = store.remove_archived_month("2026-03").unwrap();
    assert!(removed > 9);
    store
        .ingest_history_backfill(info(), from_the_window())
        .unwrap();
    // One of the backup is in the trash and was not archived.
    assert_eq!(lines(&store, CHAT), ["21:05 阿哲 可以，我帶瓦斯爐"]);
    assert_eq!(store.stats().unwrap().1, 0);
    store.import_archive(&entry.file, None).unwrap();
    assert_eq!(store.stats().unwrap().1, removed);
}

#[test]
fn a_chat_joined_by_its_name_alone_is_marked_until_messages_prove_it() {
    let (_dir, store) = new_store();
    ingest(&store, CHAT, "Amy", ten("2024", "甲"));
    let found = store.match_chat("Amy", &ten("2026", "乙")).unwrap();
    assert_eq!((found.chat_id.as_str(), found.by_name_only), (CHAT, true));
    ingest(&store, CHAT, "Amy", ten("2026", "乙"));
    let mut by_name = run("2026-03-13T10:00", "2026-03-13T10:09");
    by_name.by_name_only = true;
    let coverage = store.record_reading_run(CHAT, by_name).unwrap().unwrap();
    assert!(coverage.by_name_only);
    // A reading that has messages of both in common shows that they are one chat.
    let mut both = ten("2024", "甲");
    both.extend(ten("2026", "乙"));
    assert!(!store.match_chat("Amy", &both).unwrap().by_name_only);
    let coverage = store
        .record_reading_run(CHAT, run("2024-03-13T10:00", "2026-03-13T10:09"))
        .unwrap()
        .unwrap();
    assert!(!coverage.by_name_only);
}

#[test]
fn which_of_two_chats_of_one_name_is_meant_is_not_guessed() {
    let (_dir, store) = new_store();
    ingest(&store, CHAT, "Amy", ten("2024", "甲"));
    let (second, title) = store.place("Amy", &ten("2024", "乙丙丁")).unwrap();
    assert_eq!(title, "Amy (2)");
    ingest(&store, &second, &title, ten("2024", "乙丙丁"));

    let later = ten("2026", "後來的");
    let error = store.match_chat("Amy", &later).unwrap_err().to_string();
    assert!(error.contains("Amy (2)"), "{error}");
    // Named in full it is clear.
    let found = store.match_chat("Amy (2)", &later).unwrap();
    assert_eq!(found.chat_id, second);
    // So it is where messages tell.
    let mut known = ten("2024", "乙丙丁");
    known.extend(later);
    assert_eq!(store.match_chat("Amy", &known).unwrap().chat_id, second);
}

#[test]
fn of_two_chats_that_fit_the_one_with_more_in_common_is_meant() {
    let (_dir, store) = new_store();
    let whole = ten("2024", "甲");
    // A few of the same words at other times, as a faulty reading leaves them.
    let mut poor = ten("2024", "乙丙丁");
    poor.truncate(5);
    poor.extend(ten("2025", "甲").into_iter().take(5));
    ingest(&store, CHAT, "Amy", poor);
    let second = id_of_title("Amy (2)");
    ingest(&store, &second, "Amy (2)", whole.clone());
    assert_eq!(store.match_chat("Amy", &whole).unwrap().chat_id, second);
}

#[test]
fn months_nobody_read_are_a_gap() {
    let (_dir, store) = old_backup("plain");
    let mut late = run("2026-09-01T10:00", "2026-09-20T10:00");
    late.reached_start = Some(false);
    late.ended = Some("time".into());
    let coverage = store.record_reading_run(CHAT, late).unwrap().unwrap();
    assert!(!coverage.is_complete());
    assert_eq!(coverage.gaps.len(), 1);
    assert_eq!(coverage.gaps[0].before, at("2026-09-01T10:00"));
}

#[test]
fn an_export_of_a_computer_has_no_certain_beginning() {
    let (_dir, store) = new_store();
    ingest(&store, CHAT, "小安", from_the_window());
    let mut on_the_mac = run("2026-03-13T21:04", "2026-03-20T10:00");
    on_the_mac.source = mac();
    on_the_mac.reached_start = Some(true);
    store.record_reading_run(CHAT, on_the_mac.clone()).unwrap();
    // Later readers say in a word of its own that this is where a computer's LINE ends.
    let (_dir, other) = new_store();
    ingest(&other, CHAT, "小安", from_the_window());
    let mut in_a_word = on_the_mac.clone();
    in_a_word.reached_start = Some(false);
    in_a_word.ended = Some("this_computer".into());
    let coverage = other.record_reading_run(CHAT, in_a_word).unwrap().unwrap();
    assert_eq!(coverage.beginning_of, Some(ReadingPlatform::Macos));
    assert!(coverage.whole);
    // Its export begins where its window does.
    let mut export = on_the_mac;
    export.source = txt();
    export.reached_start = None;
    export.ended = None;
    let coverage = store
        .record_reading_run(CHAT, export.clone())
        .unwrap()
        .unwrap();
    assert_eq!(coverage.beginning_of, Some(ReadingPlatform::Macos));
    // One that goes back further is not of this computer.
    export.from = at("2025-01-01T10:00");
    let coverage = store.record_reading_run(CHAT, export).unwrap().unwrap();
    assert_eq!(coverage.beginning_of, None);
}

#[test]
fn an_archive_of_a_month_only_tells_of_that_month() {
    let (dir, store) = new_store();
    let mut records = ten("2026", "三月");
    records.push(read(
        20,
        "2026-04-02T10:00",
        "Amy",
        "四月的第一句",
        window(),
    ));
    records.push(read(
        21,
        "2026-05-02T10:00",
        "Amy",
        "五月的第一句",
        window(),
    ));
    ingest(&store, CHAT, "Amy", records);
    let mut whole = run("2026-03-13T10:00", "2026-05-02T10:00");
    whole.reached_start = Some(true);
    store.record_reading_run(CHAT, whole).unwrap();
    let folder = dir.path().join("archives");
    fs::create_dir_all(&folder).unwrap();
    let settings = |store: &BackupStore| {
        store
            .set_archive_settings(Some(folder.display().to_string()), false)
            .unwrap();
    };
    settings(&store);
    let months = ["2026-03", "2026-04", "2026-05"].map(|m| store.archive_month(m).unwrap().file);

    let (_other_dir, other) = new_store();
    settings(&other);
    other.import_archive(&months[1], None).unwrap();
    let runs = other.reading_runs(CHAT).unwrap();
    assert_eq!(runs[0].from, at("2026-04-01T00:00"));
    assert_eq!(runs[0].to, at("2026-05-01T00:00"));
    assert_ne!(runs[0].reached_start, Some(true));
    // All of them together are the whole chat again.
    other.import_archive(&months[0], None).unwrap();
    other.import_archive(&months[2], None).unwrap();
    let runs = other.reading_runs(CHAT).unwrap();
    assert!(ChatCoverage::of(&runs).unwrap().is_complete(), "{runs:?}");
}

#[test]
fn pictures_kept_before_a_crash_do_not_take_the_name_of_the_chat() {
    let (_dir, store) = new_store();
    let said = ten("2026", "甲");
    let first = store.place("Amy", &said).unwrap();
    store
        .store_screens(&first.0, "run", vec![("a.png".to_string(), png(1))])
        .unwrap();
    assert_eq!(store.place("Amy", &said).unwrap(), first);
}

#[test]
fn a_photo_removed_for_good_does_not_stay_where_line_saved_it() {
    for encrypted in [false, true] {
        let (dir, store) = new_store();
        let saved = dir.path().join("backup/line-saved/20261231-010203");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join("a.png"), png(1)).unwrap();
        fs::write(saved.join("b.png"), png(2)).unwrap();
        ingest(
            &store,
            CHAT,
            "小安",
            vec![read(1, "2026-03-13T21:00", "小安", "[照片]", window())],
        );
        let upload = MediaUpload {
            target_id: None,
            target_seq: Some(1),
            filename: "a.png".into(),
            mime: None,
            bytes: png(1),
        };
        store.attach_media_files(CHAT, vec![upload]).unwrap();
        if encrypted {
            store.enable_encryption(PASSWORD).unwrap();
        }
        let id = vec![
            store.read_messages_jsonl_on_disk(CHAT).unwrap()[0]
                .id
                .clone(),
        ];
        store.delete_messages(CHAT, &id).unwrap();
        assert!(saved.join("a.png").exists());
        if encrypted {
            store.purge_messages(CHAT, &id).unwrap();
        } else {
            store.restore_messages(CHAT, &id).unwrap();
            let trashed = store.delete_chat(CHAT).unwrap();
            store.purge_chat(&trashed.trash_id).unwrap();
        }
        assert!(!saved.join("a.png").exists());
        assert!(saved.join("b.png").exists());
    }
}

#[test]
fn damaged_notes_beside_a_chat_are_kept_and_not_written_over() {
    let (_dir, store) = new_store();
    ingest(&store, CHAT, "Amy", ten("2026", "甲"));
    store
        .record_reading_run(CHAT, run("2026-03-13T10:00", "2026-03-13T10:09"))
        .unwrap();
    let ids: Vec<String> = store
        .read_messages_jsonl_on_disk(CHAT)
        .unwrap()
        .iter()
        .map(|m| m.id.clone())
        .collect();
    store.delete_messages(CHAT, &ids[..3]).unwrap();
    store.purge_messages(CHAT, &ids[..2]).unwrap();
    let dir = store.chat_dir(CHAT);
    for name in ["readings.json", "purged.json"] {
        let bytes = fs::read(dir.join(name)).unwrap();
        fs::write(dir.join(name), &bytes[..bytes.len() - 3]).unwrap();
    }
    let damaged = |name: &str| {
        fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                let file = e.file_name().to_string_lossy().into_owned();
                file.starts_with(name) && file.contains("damaged")
            })
            .count()
    };
    store
        .record_reading_run(CHAT, run("2026-03-13T10:00", "2026-03-13T10:09"))
        .unwrap();
    store.purge_messages(CHAT, &ids[2..3]).unwrap();
    assert_eq!((damaged("readings.json"), damaged("purged.json")), (1, 1));
    // What can still be read of the damaged list keeps its messages away.
    ingest(&store, CHAT, "Amy", ten("2026", "甲"));
    assert!(lines(&store, CHAT).len() <= 8);
}

#[test]
fn a_reading_with_the_clock_of_another_zone_joins_and_brings_nothing_removed_back() {
    let (_dir, store) = new_store();
    let talk = |hours: i64, source: fn() -> glb_model::ReadingSource| -> Vec<MessageRecord> {
        (0..60)
            .map(|i| {
                let mut m = read(
                    i + 1,
                    "2026-03-13T21:00",
                    "小安",
                    &format!("第{i}句話在這裡"),
                    source(),
                );
                m.timestamp += chrono::Duration::minutes(i as i64 * 20 + hours * 60);
                m
            })
            .collect()
    };
    ingest(&store, CHAT, "小安", talk(0, txt));
    let gone = vec![
        store.read_messages_jsonl_on_disk(CHAT).unwrap()[40]
            .id
            .clone(),
    ];
    store.delete_messages(CHAT, &gone).unwrap();
    store.purge_messages(CHAT, &gone).unwrap();
    // A phone set to another time zone: eight hours less on every message.
    let out = store
        .ingest_history_backfill(chat(CHAT, "小安"), talk(-8, window)[30..].to_vec())
        .unwrap();
    assert_eq!(out.result.clock_off_minutes, -480);
    assert_eq!(
        (out.result.left_out_count, out.result.appended_count),
        (0, 0)
    );
    assert_eq!(out.result.not_in_source_count, 0);
    let kept = store.read_messages_jsonl_on_disk(CHAT).unwrap();
    assert_eq!(kept.len(), 59);
    assert!(kept.iter().all(|m| !m.readings_differ()));
}

#[test]
fn a_notice_stored_as_words_of_nobody_is_a_notice_and_is_not_added_again() {
    let (_dir, store) = new_store();
    let mut said = ten("2026", "甲");
    said[4].sender.display_name = String::new();
    said[4].sender.id = "u_txt_nobody".into();
    said[4].msg_type = MessageType::Text;
    said[4].source = MessageSource::TxtImport;
    said[4].readings.clear();
    let mut right = said.clone();
    right[4].sender.id = "system".into();
    right[4].sender.display_name = "System".into();
    right[4].msg_type = MessageType::System;
    ingest(&store, CHAT, "小安", said);
    ingest(&store, CHAT, "小安", right);
    let kept = store.read_messages_jsonl_on_disk(CHAT).unwrap();
    assert_eq!(kept.len(), 10);
    assert_eq!(kept[4].msg_type, MessageType::System);
    assert_eq!(kept[4].sender.display_name, "System");
}
