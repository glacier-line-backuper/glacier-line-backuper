//! Read-only queries answered from the SQLite index.

use crate::BackupStore;
use crate::index::{MESSAGE_COLUMN_COUNT, MESSAGE_COLUMNS, map_message_row};
use anyhow::Result;
use chrono::DateTime;
use glb_model::{ChatInfo, ChatLinkItem, ChatSummary, MediaItem, MessageRecord, SearchHit, Sender};
use rusqlite::{OptionalExtension, Row, params};

/// Which part of a chat to load. Results are always ordered oldest to newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageWindow {
    Latest,
    Before(u64),
    After(u64),
    Around(u64),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SearchFilter<'a> {
    pub query: &'a str,
    pub chat_id: Option<&'a str>,
    pub msg_type: Option<&'a str>,
    /// Inclusive `YYYY-MM-DD` bounds.
    pub date_from: Option<&'a str>,
    pub date_to: Option<&'a str>,
}

impl BackupStore {
    /// Return overall `(chat_count, message_count)`.
    pub fn stats(&self) -> Result<(usize, usize)> {
        let (chats, msgs): (i64, i64) = self.conn().query_row(
            "SELECT (SELECT COUNT(*) FROM chats), (SELECT COUNT(*) FROM messages)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((chats as usize, msgs as usize))
    }

    /// List all backed-up chats, most recently active first.
    pub fn list_chats(&self) -> Result<Vec<ChatSummary>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT chat_id, title, is_group, members_json, message_count, last_message_at,
                    last_message_preview, coverage_json,
                    (SELECT COUNT(*) FROM messages m
                     WHERE m.chat_id = chats.chat_id AND m.differs = 1)
             FROM chats
             ORDER BY COALESCE(last_message_epoch_ms, 0) DESC, title ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let last_message_at: Option<String> = row.get(5)?;
            Ok(ChatSummary {
                chat_id: row.get(0)?,
                title: row.get(1)?,
                is_group: row.get(2)?,
                member_count: members_from_row(row, 3)?.len(),
                message_count: row.get::<_, i64>(4)? as u64,
                last_message_at: last_message_at
                    .and_then(|s| DateTime::parse_from_rfc3339(&s).ok()),
                last_message_preview: row.get(6)?,
                coverage: row
                    .get::<_, Option<String>>(7)?
                    .and_then(|s| serde_json::from_str(&s).ok()),
                differing_count: row.get::<_, i64>(8)? as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_chat(&self, chat_id: &str) -> Result<Option<ChatInfo>> {
        let mut chat = self
            .conn()
            .query_row(
                "SELECT chat_id, title, is_group, members_json FROM chats WHERE chat_id = ?1",
                [chat_id],
                |row| {
                    Ok(ChatInfo {
                        more: Default::default(),
                        chat_id: row.get(0)?,
                        title: row.get(1)?,
                        is_group: row.get(2)?,
                        members: members_from_row(row, 3)?,
                        line_room_mid: None,
                        previous_titles: Vec::new(),
                    })
                },
            )
            .optional()?;
        if let Some(ref mut info) = chat
            && !self.is_locked()
            && let Ok(Some(on_disk)) =
                crate::canonical::read_chat_info(&self.chat_dir(chat_id), &self.cipher)
        {
            info.line_room_mid = on_disk.line_room_mid;
            info.previous_titles = on_disk.previous_titles;
            info.more = on_disk.more;
        }
        Ok(chat)
    }

    /// Return counts of stored media attachments grouped into `(images, videos, files, stickers)`.
    pub fn media_type_counts(&self) -> Result<(u64, u64, u64, u64)> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT msg_type, COUNT(*) FROM messages WHERE media_json IS NOT NULL GROUP BY msg_type",
        )?;
        let (mut images, mut videos, mut files, mut stickers) = (0u64, 0u64, 0u64, 0u64);
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
        })?;
        for row in rows {
            let (kind, cnt) = row?;
            match kind.as_str() {
                "image" | "gif" => images += cnt,
                "video" => videos += cnt,
                "sticker" => stickers += cnt,
                _ => files += cnt,
            }
        }
        Ok((images, videos, files, stickers))
    }

    /// The messages of a chat whose sources disagree, oldest first.
    pub fn differing_messages(&self, chat_id: &str, limit: usize) -> Result<Vec<MessageRecord>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
             WHERE m.chat_id = ?1 AND m.differs = 1 ORDER BY m.seq LIMIT ?2"
        ))?;
        Ok(stmt
            .query_map(
                params![chat_id, limit.clamp(1, 2000) as i64],
                map_message_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Resolve a permanent `message_id` to its current `seq` inside `chat_id` (used when paging
    /// around a message after a historical backfill renumbered `seq`).
    pub fn message_seq_by_id(&self, chat_id: &str, message_id: &str) -> Result<Option<u64>> {
        let seq: Option<i64> = self
            .conn()
            .query_row(
                "SELECT seq FROM messages WHERE chat_id = ?1 AND id = ?2",
                params![chat_id, message_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(seq.map(|s| s as u64))
    }

    pub fn query_messages(
        &self,
        chat_id: &str,
        window: MessageWindow,
        limit: usize,
    ) -> Result<Vec<MessageRecord>> {
        let limit = limit.clamp(1, 2000) as i64;
        let (bound, newest_first) = match window {
            MessageWindow::Latest => ("?2 = ?2", true),
            MessageWindow::Before(_) => ("m.seq < ?2", true),
            MessageWindow::After(_) => ("m.seq > ?2", false),
            MessageWindow::Around(_) => ("m.seq >= ?2", false),
        };
        let seq = match window {
            MessageWindow::Latest => 0,
            MessageWindow::Before(seq) | MessageWindow::After(seq) => seq as i64,
            MessageWindow::Around(seq) => (seq as i64 - (limit / 2).max(1)).max(1),
        };
        let order = if newest_first { "DESC" } else { "ASC" };
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
             WHERE m.chat_id = ?1 AND {bound} ORDER BY m.seq {order} LIMIT ?3"
        ))?;
        let mut messages = stmt
            .query_map(params![chat_id, seq, limit], map_message_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if newest_first {
            messages.reverse();
        }
        Ok(messages)
    }

    /// Full-text search, newest first.
    ///
    /// The FTS5 trigram index needs at least three characters; shorter queries, which are common
    /// in Chinese and Japanese (`護照`), fall back to `LIKE`. An empty query with at least one
    /// other filter lists all messages passing the filters.
    pub fn search_messages(
        &self,
        filter: SearchFilter<'_>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let non_empty = |s: Option<&'_ str>| {
            s.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let q = filter.query.trim();
        let mut date_from = non_empty(filter.date_from);
        let mut date_to = non_empty(filter.date_to);
        if let (Some(from), Some(to)) = (&date_from, &date_to)
            && from > to
        {
            std::mem::swap(&mut date_from, &mut date_to);
        }
        let msg_type = non_empty(filter.msg_type);
        if q.is_empty() && date_from.is_none() && date_to.is_none() && msg_type.is_none() {
            return Ok(Vec::new());
        }

        let (source, condition, pattern) = if q.is_empty() {
            ("messages m", "?1 IS NULL", None)
        } else if q.chars().count() >= 3 {
            (
                "messages_fts f JOIN messages m ON m.rowid = f.rowid",
                "messages_fts MATCH ?1",
                Some(format!("\"{}\"", q.replace('"', "\"\""))),
            )
        } else {
            let escaped = q
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            (
                "messages m",
                "(m.text LIKE ?1 ESCAPE '\\' OR m.sender_name LIKE ?1 ESCAPE '\\')",
                Some(format!("%{escaped}%")),
            )
        };

        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS}, c.title
             FROM {source} JOIN chats c ON c.chat_id = m.chat_id
             WHERE {condition}
               AND (?2 IS NULL OR m.chat_id = ?2)
               AND (?3 IS NULL OR m.msg_type = ?3)
               AND (?4 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) >= ?4)
               AND (?5 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) <= ?5)
             ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
             LIMIT ?6"
        ))?;
        let rows = stmt.query_map(
            params![
                pattern,
                non_empty(filter.chat_id),
                msg_type,
                date_from,
                date_to,
                limit.clamp(1, 500) as i64
            ],
            |row| {
                Ok(SearchHit {
                    message: map_message_row(row)?,
                    chat_title: row.get(MESSAGE_COLUMN_COUNT)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// List media attachments across all (or one) chat room, newest first.
    pub fn list_media(&self, chat_id: Option<&str>, limit: usize) -> Result<Vec<MediaItem>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS}, c.title
             FROM messages m JOIN chats c ON c.chat_id = m.chat_id
             WHERE m.media_json IS NOT NULL AND (?1 IS NULL OR m.chat_id = ?1)
             ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
             LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![chat_id, limit.clamp(1, 500) as i64], |row| {
            Ok((map_message_row(row)?, row.get(MESSAGE_COLUMN_COUNT)?))
        })?;
        let mut items = Vec::new();
        for row in rows {
            let (rec, chat_title): (MessageRecord, String) = row?;
            if let Some(media) = rec.media {
                items.push(MediaItem {
                    chat_id: rec.chat_id,
                    chat_title,
                    seq: rec.seq,
                    message_id: rec.id,
                    timestamp: rec.timestamp,
                    sender: rec.sender,
                    msg_type: rec.msg_type,
                    text: rec.text,
                    media,
                });
            }
        }
        Ok(items)
    }

    /// Extract all HTTP/HTTPS URLs shared inside `chat_id`, newest first.
    pub fn list_chat_links(&self, chat_id: &str, limit: usize) -> Result<Vec<ChatLinkItem>> {
        let limit = limit.clamp(1, 500);
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
             WHERE m.chat_id = ?1 AND (m.text LIKE '%http://%' OR m.text LIKE '%https://%')
             ORDER BY m.seq DESC"
        ))?;
        let mut links = Vec::new();
        for row in stmt.query_map([chat_id], map_message_row)? {
            let rec = row?;
            let text = rec.text.as_deref().unwrap_or("");
            for url in extract_urls_from_text(text) {
                links.push(ChatLinkItem {
                    chat_id: rec.chat_id.clone(),
                    seq: rec.seq,
                    timestamp: rec.timestamp,
                    sender: rec.sender.clone(),
                    url,
                    context_text: text.to_string(),
                });
                if links.len() >= limit {
                    return Ok(links);
                }
            }
        }
        Ok(links)
    }
}

fn members_from_row(row: &Row<'_>, column: usize) -> rusqlite::Result<Vec<Sender>> {
    let raw: String = row.get(column)?;
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

fn extract_urls_from_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in text.split_whitespace() {
        let pos = token.find("https://").or_else(|| token.find("http://"));
        let Some(start) = pos else {
            continue;
        };
        let slice = &token[start..];
        // Stop before CJK characters, closing parens/brackets, or trailing punctuation
        let mut end = slice.len();
        for (idx, ch) in slice.char_indices() {
            if !ch.is_ascii() || matches!(ch, '"' | '\'' | '<' | '>' | '`' | ')' | ']') {
                end = idx;
                break;
            }
        }
        let cleaned = slice[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if cleaned.len() > "https://a.b".len() && !out.iter().any(|u| u == cleaned) {
            out.push(cleaned.to_string());
        }
    }
    out
}
