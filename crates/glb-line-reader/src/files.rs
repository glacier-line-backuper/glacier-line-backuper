//! LINE's own files on an Android device.
//!
//! LINE for Android keeps the chats of the signed-in account in SQLite databases in its private
//! folder. Reading them needs no screen and opens no chat, so nothing is marked as read, and each
//! message comes with the name LINE's servers know it by and the millisecond it was sent. What it
//! does need is a device that lets its owner read an app's private folder: an emulator or a
//! container running Android, or a rooted phone. An ordinary phone does not allow it; there the
//! screen is read instead.
//!
//! Only copies of the databases are opened; nothing on the device is changed.

use crate::line::{Chat, ChatsOptions, Ended, FORMAT, Line, Media, Transcript};
use anyhow::{Context, Result};
use chrono::{Local, TimeZone};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::Path;

/// The databases that hold chats, by the names LINE gives them: ordinary chats, the people in
/// them, and OpenChat.
pub const DATABASES: [&str; 3] = ["naver_line", "contact", "square"];

/// Where LINE keeps them on the device.
pub const FOLDER: &str = "/data/data/jp.naver.line.android/databases";

/// Where LINE keeps the photos, videos, voice messages and files it has fetched: a folder per
/// chat, in it `messages/<name of the message>` for the file itself and the same name with
/// `.thumb` for the small picture shown in the chat.
pub const MEDIA_FOLDER: &str = "/sdcard/Android/data/jp.naver.line.android/files/chats";

/// The ending for a file of a photo or video, by how it begins. `None` for what is neither: LINE
/// has files of its own there, too, which nobody but LINE can read.
pub fn ending_of(bytes: &[u8]) -> Option<&'static str> {
    let brand = bytes.get(4..12).and_then(|b| b.strip_prefix(b"ftyp"));
    Some(match bytes {
        [0xff, 0xd8, 0xff, ..] => "jpg",
        _ if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => "png",
        _ if bytes.starts_with(b"GIF8") => "gif",
        _ if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => "webp",
        _ => match brand? {
            b"heic" | b"heix" | b"mif1" | b"msf1" => "heic",
            b"qt  " => "mov",
            b"M4A " | b"M4B " => return None,
            _ => "mp4",
        },
    })
}

fn open(folder: &Path, name: &str) -> Result<Option<Connection>> {
    let path = folder.join(name);
    if !path.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(None);
    }
    // Opened for writing on purpose: SQLite must be able to take in what the copied
    // write-ahead log still holds. It is a copy; the device's file is not touched.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(&path, flags)
        .map(Some)
        .with_context(|| format!("LINE's database {name} could not be opened"))
}

/// The `key<TAB>value<TAB>key<TAB>value` list LINE stores with a message.
fn parameters(raw: &str) -> HashMap<&str, &str> {
    let mut parts = raw.split('\t');
    let mut all = HashMap::new();
    while let (Some(key), Some(value)) = (parts.next(), parts.next()) {
        all.insert(key, value);
    }
    all
}

/// One row of LINE's table of messages.
struct Stored {
    /// The number of the row: the app names the files of the message after it.
    row: i64,
    id: Option<String>,
    kind: i64,
    attachment: i64,
    from: Option<String>,
    content: Option<String>,
    at: i64,
    parameter: Option<String>,
    place: Option<String>,
}

/// What a message says, worded as LINE's own text export words messages without text.
fn text_of(row: &Stored) -> Option<String> {
    let raw = row.parameter.as_deref().unwrap_or("");
    let about = parameters(raw);
    let content = row.content.as_deref().unwrap_or("").trim();
    let text = match (row.kind, row.attachment) {
        // A call.
        (4, _) => match about.get("DURATION").and_then(|d| d.parse::<i64>().ok()) {
            Some(length) if length > 0 => {
                let seconds = length / 1000;
                format!("☎ 通話時間 {}:{:02}", seconds / 60, seconds % 60)
            }
            _ => "☎ 未接來電".to_string(),
        },
        // Line breaks as LINE's own export writes them.
        (_, 0) if !content.is_empty() => content.replace("\r\n", "\n"),
        (_, 1) => "[照片]".to_string(),
        (_, 2) => "[影片]".to_string(),
        (_, 3) => "[語音訊息]".to_string(),
        (_, 7) => "[貼圖]".to_string(),
        (_, 14) => match about.get("FILE_NAME") {
            Some(name) if !name.is_empty() => format!("[檔案] {name}"),
            _ => "[檔案]".to_string(),
        },
        (_, 15) => match &row.place {
            Some(place) if !place.is_empty() => format!("[位置] {place}"),
            _ => "[位置]".to_string(),
        },
        // Messages laid out by a service: they come with a plain wording of themselves.
        _ => match about.get("ALT_TEXT") {
            Some(text) if !text.is_empty() => (*text).to_string(),
            _ if !content.is_empty() => content.to_string(),
            // What is left are marks of LINE's own (somebody joined, a setting changed) that
            // the database keeps as a code, not as words.
            _ => return None,
        },
    };
    Some(text)
}

fn rows_of(db: &Connection, chat: &str, since_ms: i64) -> Result<Vec<Stored>> {
    let mut query = db.prepare(
        "SELECT server_id, type, attachement_type, from_mid, content, \
                CAST(created_time AS INTEGER), parameter, \
                TRIM(COALESCE(location_name, '') || ' ' || COALESCE(location_address, '')), id \
         FROM chat_history WHERE chat_id = ?1 AND CAST(created_time AS INTEGER) >= ?2 \
         ORDER BY CAST(created_time AS INTEGER), id",
    )?;
    let rows = query.query_map((chat, since_ms), |row| {
        Ok(Stored {
            row: row.get(8)?,
            id: row.get(0)?,
            kind: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
            attachment: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
            from: row.get(3)?,
            content: row.get(4)?,
            at: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
            parameter: row.get(6)?,
            place: row.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Whether a chat has messages from before that time.
fn older_than(db: &Connection, chat: &str, since_ms: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_history \
                        WHERE chat_id = ?1 AND CAST(created_time AS INTEGER) < ?2)",
        (chat, since_ms),
        |row| row.get(0),
    )?)
}

/// What kind of file a message is, by the number LINE stores with it, and the name the sender
/// gave it.
fn wanted_media(row: &Stored) -> Option<Wanted<'_>> {
    let kind = match row.attachment {
        1 => "image",
        2 => "video",
        3 => "audio",
        14 => "file",
        _ => return None,
    };
    let name = (kind == "file")
        .then(|| {
            parameters(row.parameter.as_deref().unwrap_or(""))
                .get("FILE_NAME")
                .copied()
        })
        .flatten()
        .filter(|name| !name.is_empty());
    Some(Wanted {
        id: row.row.to_string(),
        kind,
        name,
    })
}

/// A file of a message that is asked for.
pub struct Wanted<'a> {
    /// The number of the message in LINE's database; the app names its files after it.
    pub id: String,
    pub kind: &'static str,
    pub name: Option<&'a str>,
}

/// Gets hold of the file of a message of a chat, if the device has it.
pub type Fetch<'a> = dyn FnMut(&str, &Wanted) -> Option<Media> + 'a;

fn to_lines(
    rows: Vec<Stored>,
    chat: &str,
    me: &str,
    name_of: &dyn Fn(&str) -> String,
    fetch: &mut Fetch,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in rows {
        let Some(text) = text_of(&row) else { continue };
        let media = wanted_media(&row).and_then(|wanted| fetch(chat, &wanted));
        let Some(when) = Local.timestamp_millis_opt(row.at).single() else {
            continue;
        };
        let sender = match row.from.as_deref() {
            Some(mid) if mid == me => String::new(),
            Some(mid) if !mid.is_empty() => name_of(mid),
            // LINE stores no sender with what the user sent from this very device.
            _ => String::new(),
        };
        lines.push(Line {
            date: when.date_naive(),
            time: Some(when.format("%H:%M").to_string()),
            sender: Some(sender),
            text,
            id: row.id.filter(|id| !id.is_empty()),
            at: Some(row.at),
            media,
            ..Line::default()
        });
    }
    lines
}

/// The name LINE's servers know the signed-in user by. LINE stores it scrambled in its
/// settings, but the messages tell it: in a chat between two people, whoever writes and is not
/// the other person is the user.
fn own_id(db: &Connection) -> String {
    let from_chats: Option<String> = db
        .query_row(
            "SELECT from_mid FROM chat_history \
             WHERE chat_id LIKE 'u%' AND from_mid IS NOT NULL AND from_mid != '' AND from_mid != chat_id \
             GROUP BY from_mid ORDER BY COUNT(*) DESC LIMIT 1",
            (),
            |row| row.get(0),
        )
        .ok();
    from_chats
        .or_else(|| {
            // Older versions of LINE kept it readable.
            db.query_row(
                "SELECT value FROM setting WHERE key = 'PROFILE_MID'",
                (),
                |row| row.get::<_, String>(0),
            )
            .ok()
            .filter(|value| value.starts_with('u') && value.len() == 33)
        })
        .unwrap_or_default()
}

/// A chat with its title and when its latest message was sent.
struct Listed {
    id: String,
    title: String,
    last: i64,
    /// The signed-in user's own name in this chat's table of messages.
    me: String,
    open_chat: bool,
}

fn names(db: &Connection, sql: &str) -> Result<HashMap<String, String>> {
    let mut query = db.prepare(sql)?;
    let rows = query.query_map((), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

const UNKNOWN: &str = "(不明)";

/// Read every wanted chat out of copies of LINE's databases in `folder`.
pub fn read(
    folder: &Path,
    source: &str,
    options: &ChatsOptions,
    fetch: &mut Fetch,
    mut sink: impl FnMut(Chat) -> Result<()>,
) -> Result<usize> {
    let main = open(folder, "naver_line")?
        .context("LINE's database of chats is not there. Is LINE signed in on the device?")?;
    let people = match open(folder, "contact")? {
        Some(db) => names(
            &db,
            "SELECT mid, COALESCE(NULLIF(overridden_name, ''), profile_name) FROM contacts",
        )?,
        None => HashMap::new(),
    };
    let me = own_id(&main);
    let groups = names(&main, "SELECT id, name FROM groups")?;

    let mut chats: Vec<Listed> = Vec::new();
    {
        let mut query = main.prepare(
            "SELECT chat_id, MAX(CAST(created_time AS INTEGER)) FROM chat_history \
             WHERE chat_id IS NOT NULL GROUP BY chat_id",
        )?;
        let rows = query.query_map((), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (id, last) = row?;
            let title = match groups.get(&id).or_else(|| people.get(&id)) {
                Some(name) if !name.is_empty() => name.clone(),
                // A chat of several people without a name is called by who is in it.
                _ => {
                    let mut members =
                        main.prepare("SELECT mid FROM chat_member WHERE chat_id = ?1")?;
                    let names: Vec<String> = members
                        .query_map((&id,), |row| row.get::<_, String>(0))?
                        .filter_map(|mid| mid.ok())
                        .filter_map(|mid| people.get(&mid).cloned())
                        .collect();
                    if names.is_empty() {
                        UNKNOWN.to_string()
                    } else {
                        names.join(", ")
                    }
                }
            };
            chats.push(Listed {
                id,
                title,
                last,
                me: me.clone(),
                open_chat: false,
            });
        }
    }

    let open_chats = open(folder, "square")?;
    let mut open_chat_people = HashMap::new();
    if let Some(db) = &open_chats {
        open_chat_people = names(
            db,
            "SELECT sm_square_group_member_mid, sm_display_name FROM square_group_member",
        )?;
        let mut query = db.prepare(
            "SELECT c.chat_mid, c.chat_name, c.my_member_mid, MAX(CAST(h.created_time AS INTEGER)) \
             FROM square_chat c JOIN chat_history h ON h.chat_id = c.chat_mid GROUP BY c.chat_mid",
        )?;
        let rows = query.query_map((), |row| {
            Ok(Listed {
                id: row.get(0)?,
                title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                me: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                last: row.get(3)?,
                open_chat: true,
            })
        })?;
        for row in rows {
            let mut chat = row?;
            if chat.title.is_empty() {
                chat.title = UNKNOWN.to_string();
            }
            chats.push(chat);
        }
    }

    // As the chat list shows them: the latest first.
    chats.sort_by_key(|chat| std::cmp::Reverse(chat.last));
    let since_ms = options
        .since
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|start| Local.from_local_datetime(&start).earliest())
        .map_or(0, |start| start.timestamp_millis());

    let mut done = 0;
    for chat in chats {
        if chat.last < since_ms
            || (!options.only.is_empty() && !options.only.contains(&chat.title))
            || options.except.contains(&chat.title)
        {
            continue;
        }
        let lines = if chat.open_chat {
            let db = open_chats.as_ref().expect("listed from it");
            let name_of = |mid: &str| {
                open_chat_people
                    .get(mid)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| UNKNOWN.to_string())
            };
            to_lines(
                rows_of(db, &chat.id, since_ms)?,
                &chat.id,
                &chat.me,
                &name_of,
                fetch,
            )
        } else {
            let name_of = |mid: &str| {
                people
                    .get(mid)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| UNKNOWN.to_string())
            };
            to_lines(
                rows_of(&main, &chat.id, since_ms)?,
                &chat.id,
                &chat.me,
                &name_of,
                fetch,
            )
        };
        if lines.is_empty() {
            continue;
        }
        let db = match &open_chats {
            Some(db) if chat.open_chat => db,
            _ => &main,
        };
        let ended = match older_than(db, &chat.id, since_ms)? {
            true => Ended::Since,
            false => Ended::Beginning,
        };
        done += 1;
        sink(Chat::Read(Transcript {
            format: FORMAT,
            source: source.to_string(),
            method: "files",
            title: chat.title,
            // In an OpenChat the user goes by another name, which the database does not tell.
            own_name: (!chat.open_chat)
                .then(|| people.get(&me).cloned())
                .flatten()
                .filter(|n| !n.is_empty()),
            // The database is all the device holds of the chat, but for what was not asked for.
            reached_start: ended == Ended::Beginning,
            ended,
            read_back_to: crate::line::back_to(ended, &lines),
            lines,
            ..Transcript::default()
        }))?;
        if options.max_chats.is_some_and(|max| done >= max) {
            break;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = "
        CREATE TABLE chat_history (id INTEGER PRIMARY KEY AUTOINCREMENT, server_id TEXT, type INTEGER,
            chat_id TEXT, from_mid TEXT, content TEXT, created_time TEXT, attachement_type INTEGER,
            parameter TEXT, location_name TEXT, location_address TEXT);
        CREATE TABLE setting (key TEXT NOT NULL, value TEXT);
        CREATE TABLE groups (id TEXT PRIMARY KEY, name TEXT);
        CREATE TABLE chat_member (chat_id TEXT, mid TEXT, created_time TEXT);
        INSERT INTO setting VALUES ('PROFILE_MID', 'A1B2C3');
        INSERT INTO groups VALUES ('c-club', 'Book club');
        INSERT INTO chat_history (server_id, type, chat_id, from_mid, content, created_time, attachement_type, parameter) VALUES
            ('101', 1, 'u-alice', 'u-alice', 'hi', '1798300000000', 0, NULL),
            ('102', 1, 'u-alice', 'u-me', 'hello', '1798300060000', 0, NULL),
            ('103', 5, 'u-alice', 'u-alice', NULL, '1798300120000', 7, 'STKID\t1\tSTKPKGID\t2'),
            ('104', 1, 'u-alice', 'u-alice', NULL, '1798300180000', 14, 'FILE_SIZE\t9\tFILE_NAME\tplan.pdf'),
            ('105', 4, 'u-alice', 'u-alice', 'x', '1798300240000', 6, 'DURATION\t65000\tTYPE\tA'),
            ('106', 13, 'u-alice', 'u-alice', NULL, '1798300300000', 18, 'LOC_KEY\tC_MI'),
            ('107', 1, 'u-alice', 'u-alice', NULL, '1798300360000', 22, 'ALT_TEXT\tYour order\tFLEX_JSON\t{}'),
            ('201', 1, 'c-club', 'u-bob', 'older', '1790000000000', 0, NULL),
            ('202', 1, 'c-club', 'u-bob', 'newer', '1798500000000', 0, NULL),
            ('203', 1, 'c-club', 'u-me', 'mine', '1798500000001', 0, NULL),
            ('301', 1, 'r-room', 'u-bob', 'in a room', '1798200000000', 0, NULL);
        INSERT INTO chat_member VALUES ('r-room', 'u-alice', '0'), ('r-room', 'u-bob', '0');
    ";

    const PEOPLE: &str = "
        CREATE TABLE contacts (mid TEXT NOT NULL, profile_name TEXT NOT NULL, overridden_name TEXT);
        INSERT INTO contacts VALUES ('u-alice', 'alice_1990', 'Alice'), ('u-bob', 'Bob', NULL), ('u-me', 'Me Myself', NULL);
    ";

    const OPEN_CHAT: &str = "
        CREATE TABLE chat_history (id INTEGER PRIMARY KEY AUTOINCREMENT, server_id TEXT, type INTEGER,
            chat_id TEXT, from_mid TEXT, content TEXT, created_time TEXT, attachement_type INTEGER,
            parameter TEXT, location_name TEXT, location_address TEXT);
        CREATE TABLE square_chat (chat_mid TEXT PRIMARY KEY, chat_name TEXT, my_member_mid TEXT);
        CREATE TABLE square_group_member (sm_square_group_member_mid TEXT PRIMARY KEY, sm_display_name TEXT);
        INSERT INTO square_chat VALUES ('m-open', 'Rust Taiwan', 'p-me');
        INSERT INTO square_group_member VALUES ('p-crab', 'Ferris');
        INSERT INTO chat_history (server_id, type, chat_id, from_mid, content, created_time, attachement_type) VALUES
            ('901', 1, 'm-open', 'p-crab', 'welcome', '1798350000000', 0),
            ('902', 1, 'm-open', 'p-me', 'thanks', '1798350060000', 0),
            ('903', 1, 'm-open', 'p-gone', 'bye', '1798350120000', 0);
    ";

    fn copies() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (name, sql) in [
            ("naver_line", MAIN),
            ("contact", PEOPLE),
            ("square", OPEN_CHAT),
        ] {
            Connection::open(folder.path().join(name))
                .unwrap()
                .execute_batch(sql)
                .unwrap();
        }
        folder
    }

    fn read_all(folder: &Path, options: &ChatsOptions) -> Vec<Transcript> {
        let mut all = Vec::new();
        read(folder, "line-android", options, &mut |_, _| None, |chat| {
            if let Chat::Read(transcript) = chat {
                all.push(transcript);
            }
            Ok(())
        })
        .unwrap();
        all
    }

    #[test]
    fn chats_come_out_of_the_databases_with_names_and_message_ids() {
        let folder = copies();
        let all = read_all(folder.path(), &ChatsOptions::default());
        let titles: Vec<&str> = all.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["Book club", "Rust Taiwan", "Alice", "Alice, Bob"]);

        let alice = &all[2];
        let said: Vec<(&str, &str)> = alice
            .lines
            .iter()
            .map(|l| (l.sender.as_deref().unwrap(), l.text.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("Alice", "hi"),
                ("", "hello"),
                ("Alice", "[貼圖]"),
                ("Alice", "[檔案] plan.pdf"),
                ("Alice", "☎ 通話時間 1:05"),
                // The mark without words is left out; the service's message keeps its wording.
                ("Alice", "Your order"),
            ]
        );
        assert_eq!(alice.lines[0].id.as_deref(), Some("101"));
        assert_eq!(alice.lines[0].at, Some(1_798_300_000_000));
        assert_eq!(alice.own_name.as_deref(), Some("Me Myself"));
        assert_eq!(all[1].own_name, None);

        let open: Vec<&str> = all[1]
            .lines
            .iter()
            .map(|l| l.sender.as_deref().unwrap())
            .collect();
        assert_eq!(open, ["Ferris", "", UNKNOWN]);
    }

    #[test]
    fn only_what_was_asked_for_is_read() {
        let folder = copies();
        let since = Local
            .timestamp_millis_opt(1_798_500_000_000)
            .unwrap()
            .date_naive();
        let recent = read_all(
            folder.path(),
            &ChatsOptions {
                since: Some(since),
                ..ChatsOptions::default()
            },
        );
        assert_eq!(recent.len(), 1);
        // The chat has older ones, and that they are not here is said.
        assert!(recent[0].ended == Ended::Since && !recent[0].reached_start);
        assert_eq!(recent[0].read_back_to, Some(since));
        let whole = read_all(folder.path(), &ChatsOptions::default());
        assert!(
            whole
                .iter()
                .all(|t| t.ended == Ended::Beginning && t.reached_start)
        );
        let said: Vec<(&str, &str)> = recent[0]
            .lines
            .iter()
            .map(|l| (l.sender.as_deref().unwrap(), l.text.as_str()))
            .collect();
        // The user is told from the others in a group as well.
        assert_eq!(said, [("Bob", "newer"), ("", "mine")]);

        let named = ChatsOptions {
            only: vec!["Alice".to_string()],
            ..ChatsOptions::default()
        };
        assert_eq!(read_all(folder.path(), &named).len(), 1);
        let without = ChatsOptions {
            except: vec!["Alice".to_string()],
            max_chats: Some(2),
            ..ChatsOptions::default()
        };
        let titles: Vec<String> = read_all(folder.path(), &without)
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(titles, ["Book club", "Rust Taiwan"]);
    }

    #[test]
    fn the_files_of_messages_are_asked_for_by_the_name_of_the_message() {
        let folder = copies();
        let mut asked = Vec::new();
        let mut all = Vec::new();
        read(
            folder.path(),
            "line-android",
            &ChatsOptions::default(),
            &mut |chat, wanted| {
                asked.push(format!(
                    "{chat} {} {} {:?}",
                    wanted.id, wanted.kind, wanted.name
                ));
                Some(Media {
                    file: "media-000001".to_string(),
                    kind: wanted.kind,
                    name: wanted.name.map(str::to_string),
                    preview: false,
                })
            },
            |chat| {
                if let Chat::Read(transcript) = chat {
                    all.push(transcript);
                }
                Ok(())
            },
        )
        .unwrap();
        // Only the message that is a file is asked for: stickers and calls have no file.
        assert_eq!(asked, [r#"u-alice 4 file Some("plan.pdf")"#]);
        let with_media: Vec<&Line> = all
            .iter()
            .flat_map(|t| &t.lines)
            .filter(|line| line.media.is_some())
            .collect();
        assert_eq!(with_media.len(), 1);
        assert_eq!(with_media[0].text, "[檔案] plan.pdf");
        let json = serde_json::to_string(with_media[0]).unwrap();
        assert!(json.contains(
            r#""media":{"file":"media-000001","kind":"file","name":"plan.pdf","preview":false}"#
        ));
    }

    #[test]
    fn without_the_database_it_says_so() {
        let folder = tempfile::tempdir().unwrap();
        let error = read(
            folder.path(),
            "line-android",
            &ChatsOptions::default(),
            &mut |_, _| None,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("signed in"));
    }
}
