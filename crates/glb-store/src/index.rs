//! SQLite + FTS5 schema and row mapping for the disposable search index.

use anyhow::Result;
use chrono::DateTime;
use glb_model::{
    ChatInfo, FORMAT_VERSION, MediaAttachment, MessageRecord, MessageSource, MessageType, Sender,
    TimestampPrecision,
};
use rusqlite::{Connection, OptionalExtension, params};

/// Set while canonical files are being changed; still set on open means the index missed a write.
pub(crate) const META_DIRTY: &str = "dirty";
/// The backup folder the index was built from.
pub(crate) const META_BACKUP_DIR: &str = "backup_dir";

/// Columns expected by [`map_message_row`], in order, from a table aliased `m`.
pub(crate) const MESSAGE_COLUMNS: &str = "m.id, m.chat_id, m.seq, m.timestamp_rfc3339, \
     m.timestamp_precision, m.sender_id, m.sender_name, m.msg_type, m.text, m.media_json, \
     m.reply_to, m.unsent, m.edited, m.reactions_json, m.source, m.readings_json";
/// Index of the first column after [`MESSAGE_COLUMNS`].
pub(crate) const MESSAGE_COLUMN_COUNT: usize = 16;

pub(crate) fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub(crate) fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

pub(crate) fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "INSERT INTO messages_fts(messages_fts) VALUES('delete-all');
         DELETE FROM messages;
         DELETE FROM trashed_messages;
         DELETE FROM chats;",
    )?;
    Ok(())
}

pub(crate) fn clear_chat_messages(conn: &Connection, chat_id: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO messages_fts(messages_fts, rowid, text, sender_name)
         SELECT 'delete', rowid, COALESCE(text, ''), sender_name FROM messages WHERE chat_id = ?1",
        [chat_id],
    )?;
    conn.execute("DELETE FROM messages WHERE chat_id = ?1", [chat_id])?;
    conn.execute("DELETE FROM trashed_messages WHERE chat_id = ?1", [chat_id])?;
    Ok(())
}

/// Take one message out of the index, whether it is shown or in the trash.
pub(crate) fn delete_message_row(conn: &Connection, chat_id: &str, id: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO messages_fts(messages_fts, rowid, text, sender_name)
         SELECT 'delete', rowid, COALESCE(text, ''), sender_name FROM messages
         WHERE chat_id = ?1 AND id = ?2",
        [chat_id, id],
    )?;
    conn.execute(
        "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2",
        [chat_id, id],
    )?;
    conn.execute(
        "DELETE FROM trashed_messages WHERE chat_id = ?1 AND id = ?2",
        [chat_id, id],
    )?;
    Ok(())
}

pub(crate) fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA busy_timeout = 5000;

         CREATE TABLE IF NOT EXISTS meta (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );

         CREATE TABLE IF NOT EXISTS chats (
             chat_id TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             is_group INTEGER NOT NULL,
             members_json TEXT NOT NULL,
             message_count INTEGER NOT NULL DEFAULT 0,
             last_message_at TEXT,
             last_message_epoch_ms INTEGER,
             last_message_preview TEXT,
             coverage_json TEXT
         );

         CREATE TABLE IF NOT EXISTS messages (
             rowid INTEGER PRIMARY KEY AUTOINCREMENT,
             id TEXT NOT NULL,
             chat_id TEXT NOT NULL,
             seq INTEGER NOT NULL,
             timestamp_rfc3339 TEXT NOT NULL,
             timestamp_epoch_ms INTEGER NOT NULL,
             timestamp_precision TEXT NOT NULL,
             sender_id TEXT NOT NULL,
             sender_name TEXT NOT NULL,
             msg_type TEXT NOT NULL,
             text TEXT,
             media_json TEXT,
             reply_to TEXT,
             unsent INTEGER NOT NULL DEFAULT 0,
             edited INTEGER NOT NULL DEFAULT 0,
             reactions_json TEXT NOT NULL DEFAULT '[]',
             source TEXT NOT NULL,
             readings_json TEXT,
             differs INTEGER NOT NULL DEFAULT 0,
             UNIQUE(chat_id, seq),
             UNIQUE(chat_id, id)
         );

         -- Messages the user moved to the trash. They are kept apart from `messages`, so that
         -- no query that lists, counts or searches messages can show one by mistake.
         CREATE TABLE IF NOT EXISTS trashed_messages (
             chat_id TEXT NOT NULL,
             id TEXT NOT NULL,
             seq INTEGER NOT NULL,
             deleted_epoch_ms INTEGER NOT NULL,
             record_json TEXT NOT NULL,
             PRIMARY KEY (chat_id, id)
         );

         CREATE INDEX IF NOT EXISTS idx_messages_chat_seq ON messages(chat_id, seq);
         CREATE INDEX IF NOT EXISTS idx_messages_ts ON messages(timestamp_epoch_ms DESC);

         CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
             text,
             sender_name,
             content='messages',
             content_rowid='rowid',
             tokenize='trigram'
         );",
    )?;
    // An index from before readings were kept gets the columns here and is rebuilt afterwards,
    // since its version of the content is older as well.
    for (table, column, kind) in [
        ("messages", "readings_json", "TEXT"),
        ("messages", "differs", "INTEGER NOT NULL DEFAULT 0"),
        ("chats", "coverage_json", "TEXT"),
    ] {
        let there: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |r| r.get(0),
        )?;
        if there == 0 {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind};"))?;
        }
    }
    // Upgrade existing SQLite databases created before UNIQUE(chat_id, id) was added.
    // If a pre-existing disposable cache holds legacy duplicate synthetic IDs, clear and flag it
    // dirty so `BackupStore::open` rebuilds cleanly from canonical JSONL files.
    if conn
        .execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_messages_chat_msgid ON messages(chat_id, id)",
            [],
        )
        .is_err()
    {
        clear_all(conn)?;
        set_meta(conn, META_DIRTY, "1")?;
        conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_messages_chat_msgid ON messages(chat_id, id)",
            [],
        )?;
    }
    Ok(())
}

pub(crate) fn upsert_chat_row(conn: &Connection, chat: &ChatInfo) -> Result<()> {
    let members_json = serde_json::to_string(&chat.members)?;
    conn.execute(
        "INSERT INTO chats (chat_id, title, is_group, members_json)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(chat_id) DO UPDATE SET
             title = excluded.title,
             is_group = excluded.is_group,
             members_json = excluded.members_json",
        params![
            chat.chat_id,
            chat.title,
            i64::from(chat.is_group),
            members_json
        ],
    )?;
    Ok(())
}

pub(crate) fn insert_message_row(conn: &Connection, msg: &MessageRecord) -> Result<()> {
    if let Some(deleted_at) = msg.deleted_at {
        conn.execute(
            "INSERT OR REPLACE INTO trashed_messages
                 (chat_id, id, seq, deleted_epoch_ms, record_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                msg.chat_id,
                msg.id,
                msg.seq as i64,
                deleted_at.timestamp_millis(),
                serde_json::to_string(msg)?,
            ],
        )?;
        return Ok(());
    }
    let ts_rfc = msg.timestamp.to_rfc3339();
    let ts_ms = msg.timestamp.timestamp_millis();
    let media_json = msg.media.as_ref().map(serde_json::to_string).transpose()?;
    let reactions_json = serde_json::to_string(&msg.reactions)?;
    let readings_json = (!msg.readings.is_empty())
        .then(|| serde_json::to_string(&msg.readings))
        .transpose()?;

    conn.execute(
        "INSERT OR IGNORE INTO messages (
             id, chat_id, seq, timestamp_rfc3339, timestamp_epoch_ms, timestamp_precision,
             sender_id, sender_name, msg_type, text, media_json, reply_to,
             unsent, edited, reactions_json, source, readings_json, differs
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                   ?17, ?18)",
        params![
            msg.id,
            msg.chat_id,
            msg.seq as i64,
            ts_rfc,
            ts_ms,
            msg.timestamp_precision.as_str(),
            msg.sender.id,
            msg.sender.display_name,
            msg.msg_type.as_str(),
            msg.text,
            media_json,
            msg.reply_to,
            i64::from(msg.unsent),
            i64::from(msg.edited),
            reactions_json,
            msg.source.as_str(),
            readings_json,
            i64::from(msg.readings_differ()),
        ],
    )?;

    if conn.changes() > 0 {
        let rowid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO messages_fts(rowid, text, sender_name) VALUES (?1, ?2, ?3)",
            params![
                rowid,
                msg.text.as_deref().unwrap_or(""),
                msg.sender.display_name
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn refresh_chat_aggregates(conn: &Connection, chat_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE chats
         SET message_count = (SELECT COUNT(*) FROM messages WHERE chat_id = ?1),
             last_message_at = (SELECT timestamp_rfc3339 FROM messages WHERE chat_id = ?1 ORDER BY seq DESC LIMIT 1),
             last_message_epoch_ms = (SELECT timestamp_epoch_ms FROM messages WHERE chat_id = ?1 ORDER BY seq DESC LIMIT 1),
             last_message_preview = (
                 SELECT CASE
                     WHEN text IS NOT NULL AND length(text) > 0 THEN substr(replace(text, char(10), ' '), 1, 80)
                     ELSE '[' || msg_type || ']'
                 END
                 FROM messages WHERE chat_id = ?1 ORDER BY seq DESC LIMIT 1
             )
         WHERE chat_id = ?1",
        params![chat_id],
    )?;
    Ok(())
}

pub(crate) fn map_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRecord> {
    let ts_str: String = row.get(3)?;
    let timestamp = DateTime::parse_from_rfc3339(&ts_str).unwrap_or_default();
    let prec_str: String = row.get(4)?;
    let msg_type_str: String = row.get(7)?;
    let media_raw: Option<String> = row.get(9)?;
    let media: Option<MediaAttachment> = media_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let reactions_raw: String = row.get(13)?;
    let reactions: Vec<String> = serde_json::from_str(&reactions_raw).unwrap_or_default();
    let source_str: String = row.get(14)?;
    let readings_raw: Option<String> = row.get(15)?;

    Ok(MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: row.get(0)?,
        chat_id: row.get(1)?,
        seq: row.get::<_, i64>(2)? as u64,
        timestamp,
        timestamp_precision: TimestampPrecision::from_db_str(&prec_str),
        sender: Sender {
            id: row.get(5)?,
            display_name: row.get(6)?,
        },
        msg_type: MessageType::from_db_str(&msg_type_str),
        text: row.get(8)?,
        media,
        reply_to: row.get(10)?,
        unsent: row.get::<_, i64>(11)? != 0,
        edited: row.get::<_, i64>(12)? != 0,
        reactions,
        source: MessageSource::from_db_str(&source_str),
        raw: None,
        deleted_at: None,
        readings: readings_raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
    })
}
