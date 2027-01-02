//! Albums and notes: nothing is lost when LINE's change.

use super::readings_tests::{info, old_backup};
use super::*;
use chrono::{DateTime, FixedOffset};
use std::io::Cursor;

fn at(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

fn photo(n: u8) -> KeepsakeFile {
    KeepsakeFile {
        filename: format!("{n}.png"),
        bytes: [b"\x89PNG\r\n\x1a\n".as_slice(), &[n; 40]].concat(),
    }
}

fn album(name: &str, photos: &[u8], told: usize) -> AlbumRead {
    AlbumRead {
        name: name.into(),
        files: photos.iter().map(|n| photo(*n)).collect(),
        told: Some(told),
        all: photos.len() == told,
        before: Vec::new(),
    }
}

fn store_with_chat() -> (tempfile::TempDir, BackupStore, String) {
    let dir = tempfile::tempdir().unwrap();
    let open = (dir.path().join("backup"), dir.path().join("index.db"));
    let store = BackupStore::open(open.0, open.1, Edition::Desktop).unwrap();
    let chat = info();
    store.ingest_chat_messages(chat.clone(), vec![]).unwrap();
    (dir, store, chat.chat_id)
}

#[test]
fn an_album_grows_and_keeps_what_line_does_not_show_any_more() {
    let (_dir, store, id) = store_with_chat();
    let (day1, day2) = (
        at("2027-01-01T10:00:00+08:00"),
        at("2027-01-02T10:00:00+08:00"),
    );
    let first = store
        .keep_album(&id, album("旅行", &[1, 2], 3), day1)
        .unwrap();
    assert!(!first.whole && first.items.len() == 2);
    let second = store
        .keep_album(&id, album("旅行", &[2, 3], 2), day2)
        .unwrap();
    assert_eq!(
        (second.id.as_str(), second.items.len()),
        (first.id.as_str(), 3)
    );
    assert!(second.whole);
    assert_eq!(second.items[0].gone_since, Some(day2));
    assert!(second.items[1..].iter().all(|i| i.gone_since.is_none()));
    // A new name for the same photos is the same album.
    let named = store
        .keep_album(&id, album("沖繩", &[2, 3], 2), day2)
        .unwrap();
    assert_eq!(
        (named.id, named.earlier_names),
        (first.id, vec!["旅行".to_string()])
    );
    // And one of other photos is another.
    store.keep_album(&id, album("聚餐", &[9], 1), day2).unwrap();
    assert_eq!(store.keepsakes(&id).unwrap().albums.len(), 2);
}

#[test]
fn a_note_that_was_changed_keeps_what_it_said() {
    let (_dir, store, id) = store_with_chat();
    let now = at("2027-01-02T10:00:00+08:00");
    let note = |text: &str, comments: &[&str]| NoteRead {
        author: "小明".into(),
        at: at("2026-12-20T09:00:00+08:00"),
        text: text.into(),
        files: vec![photo(5)],
        comments: (comments.iter())
            .map(|text| glb_model::NoteComment {
                author: "小美".into(),
                at: None,
                text: text.to_string(),
            })
            .collect(),
    };
    assert_eq!(
        store
            .keep_notes(&id, vec![note("七點", &["好"])], now)
            .unwrap(),
        1
    );
    let again = vec![note("八點", &["好", "收到"])];
    assert_eq!(store.keep_notes(&id, again, now).unwrap(), 0);
    let kept = store.keepsakes(&id).unwrap().notes;
    assert_eq!((kept.len(), kept[0].text.as_str()), (1, "八點"));
    assert_eq!(kept[0].earlier_texts, ["七點"]);
    assert_eq!((kept[0].comments.len(), kept[0].items.len()), (2, 1));
}

#[test]
fn albums_and_notes_go_wherever_the_chat_goes() {
    let (dir, store, id) = store_with_chat();
    let now = at("2027-01-02T10:00:00+08:00");
    let kept = store
        .keep_album(&id, album("旅行", &[1, 2], 2), now)
        .unwrap();
    let path = kept.items[0].path.clone();
    let bytes = photo(1).bytes;

    let report = store.verify_backup_integrity().unwrap();
    assert!(
        report.healthy && report.media_files_verified == 2,
        "{report:?}"
    );

    // Encrypted with the rest, and readable as before.
    store.enable_encryption("correct horse").unwrap();
    let file = store.resolve_media_file(&id, &path).unwrap();
    assert_ne!(std::fs::read(file).unwrap(), bytes);
    assert_eq!(store.read_media_bytes(&id, &path).unwrap().unwrap(), bytes);
    assert_eq!(store.keepsakes(&id).unwrap().albums.len(), 1);
    store.disable_encryption("correct horse").unwrap();

    // In the ZIP of the chat.
    let mut zip = Cursor::new(Vec::new());
    store.export_chat_zip(&id, None, &mut zip).unwrap().unwrap();
    let mut zip = zip::ZipArchive::new(zip).unwrap();
    assert!(zip.by_name("keepsakes.json").is_ok() && zip.by_name(&path).is_ok());

    // Into the trash and back.
    let trashed = store.delete_chat(&id).unwrap();
    assert!(store.keepsakes(&id).unwrap().albums.is_empty());
    store.restore_chat(&trashed.trash_id).unwrap();
    assert_eq!(store.read_media_bytes(&id, &path).unwrap().unwrap(), bytes);
    assert_eq!(store.keepsakes(&id).unwrap().albums[0].items.len(), 2);

    // A damaged file is told of, and no other chat's folder is made for an album.
    std::fs::write(dir.path().join("backup/chats").join(&id).join(&path), b"x").unwrap();
    assert!(!store.verify_backup_integrity().unwrap().healthy);
    assert!(
        store
            .keep_album("nobody", album("旅行", &[1], 1), now)
            .is_err()
    );
}

#[test]
fn a_chat_that_was_backed_up_again_gets_its_albums_and_notes_back() {
    let (_dir, store, id) = store_with_chat();
    let (day1, day2) = (
        at("2027-01-01T10:00:00+08:00"),
        at("2027-01-02T10:00:00+08:00"),
    );
    let note = |text: &str, n: u8| NoteRead {
        author: "小明".into(),
        at: at("2026-12-20T09:00:00+08:00"),
        text: text.into(),
        files: vec![photo(n)],
        comments: vec![],
    };
    store
        .keep_album(&id, album("旅行", &[1, 2], 2), day1)
        .unwrap();
    store.keep_album(&id, album("生日", &[7], 1), day1).unwrap();
    store.keep_notes(&id, vec![note("七點", 5)], day1).unwrap();
    for encrypted in [false, true] {
        if encrypted {
            store.enable_encryption("correct horse").unwrap();
        }
        let trashed = store.delete_chat(&id).unwrap();
        store.ingest_chat_messages(info(), vec![]).unwrap();
        store
            .keep_album(&id, album("旅行", &[2, 3], 2), day2)
            .unwrap();
        store.keep_notes(&id, vec![note("八點", 6)], day2).unwrap();
        store.restore_chat(&trashed.trash_id).unwrap();

        let kept = store.keepsakes(&id).unwrap();
        let names: Vec<_> = kept.albums.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["旅行", "生日"]);
        assert_eq!(kept.albums[0].items.len(), 3);
        assert_eq!(kept.notes.len(), 1);
        assert_eq!(
            (kept.notes[0].text.as_str(), kept.notes[0].items.len()),
            ("八點", 2)
        );
        assert_eq!(kept.notes[0].earlier_texts, ["七點"]);
        let report = store.verify_backup_integrity().unwrap();
        assert!(
            report.healthy && report.media_files_verified == 6,
            "{report:?}"
        );
    }
}

#[test]
fn a_damaged_list_is_not_thrown_away_with_the_trash() {
    let (dir, store, id) = store_with_chat();
    let now = at("2027-01-02T10:00:00+08:00");
    store.keep_album(&id, album("旅行", &[1], 1), now).unwrap();
    let folder = dir.path().join("backup/chats").join(&id);
    std::fs::write(folder.join("keepsakes.json"), b"{\"albums\": [").unwrap();
    assert!(!store.verify_backup_integrity().unwrap().healthy);
    let trashed = store.delete_chat(&id).unwrap();
    store.ingest_chat_messages(info(), vec![]).unwrap();
    store.restore_chat(&trashed.trash_id).unwrap();
    let names: Vec<String> = (std::fs::read_dir(&folder).unwrap().flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("keepsakes.json.damaged-")),
        "{names:?}"
    );
}

#[test]
fn a_file_brought_in_changes_nothing_else_of_an_album() {
    let (dir, store, id) = store_with_chat();
    let (day1, day2) = (
        at("2027-01-01T10:00:00+08:00"),
        at("2027-01-02T10:00:00+08:00"),
    );
    store.keep_album(&id, album("旅行", &[1], 1), day1).unwrap();
    store.keep_album(&id, album("旅行", &[2], 1), day1).unwrap();
    // One photo in common does not make another name the same album.
    let (other, new) = store.add_to_album(&id, "沖繩", photo(2), day2).unwrap();
    assert!(new && other.items.len() == 1 && !other.whole);
    let (same, new) = store.add_to_album(&id, " 沖繩 ", photo(2), day2).unwrap();
    assert!(!new && same.id == other.id);
    // What LINE does not show any more is still not shown there.
    let (trip, new) = store.add_to_album(&id, "旅行", photo(1), day2).unwrap();
    assert!(!new && trip.items[0].gone_since == Some(day1) && trip.read_at == day1);
    // A file that got lost comes back.
    let file = dir
        .path()
        .join("backup/chats")
        .join(&id)
        .join(&trip.items[0].path);
    std::fs::remove_file(&file).unwrap();
    store.add_to_album(&id, "旅行", photo(1), day2).unwrap();
    assert!(file.is_file());
    let text = KeepsakeFile {
        filename: "a.txt".into(),
        bytes: b"hello".to_vec(),
    };
    assert!(store.add_to_album(&id, "沖繩", text, day2).is_err());
    assert!(store.add_to_album(&id, "  ", photo(1), day2).is_err());
    assert_eq!(store.keepsakes(&id).unwrap().albums.len(), 2);
}

#[test]
fn a_month_that_is_archived_and_removed_leaves_albums_and_notes() {
    let (dir, store) = old_backup("plain");
    let chat = store.list_chats().unwrap().remove(0);
    let id = chat.chat_id;
    assert_eq!(
        store.keepsakes(&id).unwrap(),
        glb_model::Keepsakes::default()
    );
    let now = at("2027-01-02T10:00:00+08:00");
    store
        .keep_album(&id, album("旅行", &[1, 2], 2), now)
        .unwrap();
    let before = store.keepsakes(&id).unwrap();
    let archive = dir.path().join("archive").to_string_lossy().into_owned();
    store.set_archive_settings(Some(archive), false).unwrap();
    for month in store.archive_overview().unwrap().months {
        let file = store.archive_month(&month.month).unwrap().file;
        store.remove_archived_month(&month.month).unwrap();
        assert_eq!(store.keepsakes(&id).unwrap(), before);
        store.import_archive(&file, None).unwrap();
    }
    assert_eq!(store.keepsakes(&id).unwrap(), before);
    assert!(store.verify_backup_integrity().unwrap().healthy);
    store.rebuild_index_from_disk().unwrap();
    assert_eq!(
        store
            .read_media_bytes(&id, &before.albums[0].items[1].path)
            .unwrap(),
        Some(photo(2).bytes)
    );
}

#[test]
fn the_pages_exported_show_albums_and_notes() {
    let (_dir, store, id) = store_with_chat();
    let now = at("2027-01-02T10:00:00+08:00");
    let (_, plain) = store.export_chat_html(&id, None).unwrap().unwrap();
    assert!(!plain.contains("id=\"kept\""));
    let kept = store
        .keep_album(&id, album("<旅行>", &[1], 1), now)
        .unwrap();
    let note = NoteRead {
        author: "小明".into(),
        at: now,
        text: "帶<水>".into(),
        files: vec![photo(5)],
        comments: vec![],
    };
    store.keep_notes(&id, vec![note], now).unwrap();
    let (_, alone) = store.export_chat_html(&id, None).unwrap().unwrap();
    assert!(alone.contains("&lt;旅行&gt;") && alone.contains("帶&lt;水&gt;"));
    // The picture of the note is in the page, those of the album are not.
    assert_eq!(alone.matches("data:image/png").count(), 1);
    let mut zip = Cursor::new(Vec::new());
    store.export_chat_zip(&id, None, &mut zip).unwrap().unwrap();
    let mut zip = zip::ZipArchive::new(zip).unwrap();
    let page = std::io::read_to_string(zip.by_name("index.html").unwrap()).unwrap();
    assert!(page.contains(&format!("src=\"{}\"", kept.items[0].path)));
}

#[test]
fn albums_are_counted_and_notes_are_found_by_a_search() {
    let (_dir, store, id) = store_with_chat();
    let now = at("2027-01-02T10:00:00+08:00");
    assert_eq!(store.keepsake_counts().unwrap(), Default::default());
    store
        .keep_album(&id, album("旅行", &[1, 2], 2), now)
        .unwrap();
    let note = |day: &str, text: &str| NoteRead {
        author: "小明".into(),
        at: at(&format!("{day}T09:00:00+08:00")),
        text: text.into(),
        files: vec![photo(5)],
        comments: vec![glb_model::NoteComment {
            author: "小美".into(),
            at: None,
            text: "我帶 Cake".into(),
        }],
    };
    let first = vec![note("2026-12-20", "七點在車站"), note("2026-12-22", "房租")];
    store.keep_notes(&id, first, now).unwrap();
    let changed = vec![note("2026-12-20", "八點在公園")];
    store.keep_notes(&id, changed, now).unwrap();

    // The photo of a note is none of an album.
    let counts = store.keepsake_counts().unwrap();
    assert_eq!((counts.albums, counts.album_items, counts.notes), (1, 2, 2));

    let find = |filter: SearchFilter| -> Vec<String> {
        let hits = store.search_notes(filter, 100).unwrap();
        assert!(hits.iter().all(|hit| hit.chat_id == id));
        hits.into_iter().map(|hit| hit.text).collect()
    };
    let of = |query| SearchFilter {
        query,
        ..Default::default()
    };
    assert_eq!(find(of("公園")), ["八點在公園"]);
    // What it said before, a comment whatever its case, and whose it is.
    assert_eq!(find(of("車站")), ["七點在車站"]);
    assert_eq!(find(of("cake")), ["小美: 我帶 Cake"; 2]);
    assert_eq!(find(of("小明")), ["房租", "八點在公園"]);
    assert!(find(of("旅行")).is_empty() && find(of(" ")).is_empty());
    let days = SearchFilter {
        date_from: Some("2026-12-21"),
        ..Default::default()
    };
    assert_eq!(find(days), ["房租"]);
    let elsewhere = SearchFilter {
        chat_id: Some("another"),
        ..of("公園")
    };
    assert!(find(elsewhere).is_empty());
    let photos = SearchFilter {
        msg_type: Some("image"),
        ..of("公園")
    };
    assert!(find(photos).is_empty());

    // Nothing of them lies about in an index, so an encrypted backup finds them as well.
    store.enable_encryption("correct horse").unwrap();
    assert_eq!(find(of("公園")), ["八點在公園"]);
    // And they go with the chat.
    store.delete_chat(&id).unwrap();
    assert!(find(of("公園")).is_empty());
    assert_eq!(store.keepsake_counts().unwrap(), Default::default());
}

#[test]
fn thumbnails_without_a_message_are_kept_once_and_stay() {
    let (_dir, store, id) = store_with_chat();
    let now = at("2027-01-01T10:00:00+08:00");
    let bytes = |n: u8| [b"\xff\xd8\xff".as_slice(), &[n; 9]].concat();
    let file = |n: u8| KeepsakeFile {
        filename: format!("{n}.jpg"),
        bytes: bytes(n),
    };
    let files = |of: &[u8]| -> Vec<LeftFile> {
        (of.iter())
            .map(|n| LeftFile {
                file: file(*n),
                itself: None,
            })
            .collect()
    };
    // Of 9 the message is known, which has a better picture.
    let kept = store.keep_thumbnails(&id, files(&[1, 2, 3]), &[bytes(9)], now);
    assert_eq!(kept.unwrap(), 3);
    // The same again: nothing is new, also where this time nothing tells of whom 9 is.
    let kept = store.keep_thumbnails(&id, files(&[1, 2, 3, 9]), &[], now);
    assert_eq!(kept.unwrap(), 0);
    // 1 is gone from the device, 4 is new.
    let kept = store.keep_thumbnails(&id, files(&[2, 3, 4]), &[], now);
    assert_eq!(kept.unwrap(), 1);
    let all = store.keepsakes(&id).unwrap();
    let [album] = all.albums.as_slice() else {
        panic!("{all:?}")
    };
    assert_eq!(album.name, crate::THUMBNAILS_ALBUM);
    let sums: Vec<&str> = album.items.iter().map(|i| i.sha256.as_str()).collect();
    assert_eq!(sums, [1, 2, 3, 4].map(|n| crate::sha256_hex(&bytes(n))));
    let chat = store.chat_dir(&id);
    assert!(album.items.iter().all(|i| chat.join(&i.path).is_file()));
    assert!(album.items.iter().all(|i| i.gone_since.is_none()));
    // LINE has the photo of 2 itself now, of 5 both, and of 9, whose message has it.
    let small = chat.join(&album.items[1].path);
    let both = |n: u8| LeftFile {
        file: file(n),
        itself: Some(file(n + 100)),
    };
    for new in [1, 0] {
        let kept = store.keep_thumbnails(&id, vec![both(2), both(5), both(9)], &[], now);
        assert_eq!(kept.unwrap(), new);
        let all = store.keepsakes(&id).unwrap();
        let sums: Vec<&str> = (all.albums[0].items.iter())
            .map(|i| i.sha256.as_str())
            .collect();
        assert_eq!(
            sums,
            [1, 102, 3, 4, 105].map(|n| crate::sha256_hex(&bytes(n)))
        );
        assert!(!small.exists());
    }
}
