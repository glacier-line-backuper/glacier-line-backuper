//! Canonical JSONL + Media Folder Storage & Rebuildable SQLite FTS5 Index (`glb-store`).
//!
//! Design principle (`glacier-line-backuper.md` §4.5):
//! - `backup/chats/<chat_id>/messages.jsonl` + `chat.json` + `media/` is the single source of truth.
//! - `index.db` (SQLite + FTS5 trigram) is a disposable, rebuildable search & query acceleration layer.

pub mod html_export;

use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset, Local};
use glb_dedup::align_and_dedup;
use glb_model::{
    BackupManifest, ChatInfo, ChatLinkItem, ChatSummary, Edition, FORMAT_VERSION, ImportResult,
    IntegrityReport, MediaAttachment, MediaItem, MessageRecord, MessageSource, MessageType,
    SearchHit, Sender, TimestampPrecision,
};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Cursor, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};
use tracing::info;

pub struct BackupStore {
    backup_dir: RwLock<PathBuf>,
    index_path: PathBuf,
    edition: Edition,
    conn: Mutex<Connection>,
}

impl BackupStore {
    /// Open (or initialize) a `BackupStore` pointing at `backup_dir` for canonical JSONL files
    /// and `index_path` for the SQLite index database.
    pub fn open(backup_dir: PathBuf, index_path: PathBuf, edition: Edition) -> Result<Self> {
        fs::create_dir_all(backup_dir.join("chats"))
            .with_context(|| format!("Failed to create backup dir {}", backup_dir.display()))?;
        if let Some(parent) = index_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let manifest_path = backup_dir.join("manifest.json");
        if !manifest_path.exists() {
            let now = Local::now().fixed_offset();
            let manifest = BackupManifest {
                format_version: FORMAT_VERSION,
                edition,
                account_name: None,
                exported_at: now,
            };
            fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
        }

        let conn = Connection::open(&index_path)
            .with_context(|| format!("Failed to open SQLite index {}", index_path.display()))?;
        init_schema(&conn)?;

        let store = Self {
            backup_dir: RwLock::new(backup_dir),
            index_path,
            edition,
            conn: Mutex::new(conn),
        };

        // If canonical chats exist on disk but SQLite index is empty (e.g. newly migrated folder),
        // automatically rebuild the index from canonical JSONL files!
        if store.indexed_chat_count()? == 0 && store.has_chats_on_disk() {
            info!("Index is empty while canonical backup files exist; rebuilding SQLite index...");
            store.rebuild_index_from_disk()?;
        }

        Ok(store)
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.backup_dir.read().unwrap().clone()
    }

    pub fn index_path(&self) -> &Path {
        &self.index_path
    }

    pub fn edition(&self) -> Edition {
        self.edition
    }

    /// Dynamically switch the canonical backup folder at runtime, initializing `chats/` +
    /// `manifest.json` if absent and rebuilding the SQLite search index from the target folder.
    pub fn relocate_backup_dir(&self, new_dir: PathBuf) -> Result<(usize, usize)> {
        fs::create_dir_all(new_dir.join("chats"))
            .with_context(|| format!("無法建立備份資料夾 {}", new_dir.display()))?;
        let manifest_path = new_dir.join("manifest.json");
        if !manifest_path.exists() {
            let manifest = BackupManifest {
                format_version: FORMAT_VERSION,
                edition: self.edition,
                account_name: None,
                exported_at: Local::now().fixed_offset(),
            };
            fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
        }
        {
            let mut guard = self.backup_dir.write().unwrap();
            *guard = new_dir;
        }
        self.rebuild_index_from_disk()
    }

    fn chat_dir(&self, chat_id: &str) -> PathBuf {
        self.backup_dir
            .read()
            .unwrap()
            .join("chats")
            .join(sanitize_path_segment(chat_id))
    }

    fn has_chats_on_disk(&self) -> bool {
        let chats_root = self.backup_dir.read().unwrap().join("chats");
        fs::read_dir(chats_root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.path().join("chat.json").exists())
    }

    fn indexed_chat_count(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0))?;
        Ok(cnt as usize)
    }

    /// Read canonical `chat.json` from disk if present.
    pub fn read_chat_info_on_disk(&self, chat_id: &str) -> Result<Option<ChatInfo>> {
        let path = self.chat_dir(chat_id).join("chat.json");
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        Ok(Some(serde_json::from_str(&raw)?))
    }

    /// Read all canonical `messages.jsonl` records for `chat_id` from disk.
    pub fn read_messages_jsonl_on_disk(&self, chat_id: &str) -> Result<Vec<MessageRecord>> {
        let path = self.chat_dir(chat_id).join("messages.jsonl");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let file = fs::File::open(&path)?;
        let reader = BufReader::new(file);
        let mut records = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let rec: MessageRecord = serde_json::from_str(trimmed)
                .with_context(|| format!("Malformed JSONL record in {}", path.display()))?;
            records.push(rec);
        }
        Ok(records)
    }

    /// Ingest incoming messages for a chat: deduplicate against canonical `messages.jsonl`,
    /// append new lines to `messages.jsonl`, update `chat.json` + `manifest.json`, and index in SQLite.
    pub fn ingest_chat_messages(
        &self,
        incoming_chat: ChatInfo,
        incoming_messages: Vec<MessageRecord>,
    ) -> Result<ImportResult> {
        let parsed_count = incoming_messages.len();
        let chat_id = incoming_chat.chat_id.clone();
        let chat_dir = self.chat_dir(&chat_id);
        fs::create_dir_all(chat_dir.join("media"))?;

        // Merge members with existing chat.json if present
        let merged_chat = if let Some(existing_chat) = self.read_chat_info_on_disk(&chat_id)? {
            let mut members_by_name: BTreeMap<String, Sender> = existing_chat
                .members
                .into_iter()
                .map(|m| (m.display_name.clone(), m))
                .collect();
            for m in incoming_chat.members {
                members_by_name.entry(m.display_name.clone()).or_insert(m);
            }
            let members: Vec<Sender> = members_by_name.into_values().collect();
            ChatInfo {
                chat_id: chat_id.clone(),
                title: incoming_chat.title,
                is_group: existing_chat.is_group || incoming_chat.is_group || members.len() > 2,
                members,
            }
        } else {
            incoming_chat
        };

        let mut existing_messages = self.read_messages_jsonl_on_disk(&chat_id)?;
        let outcome = align_and_dedup(&existing_messages, incoming_messages);
        let appended_count = outcome.to_append.len();
        let duplicate_count = outcome.duplicate_count;
        let unsent_set: HashSet<u64> = outcome.newly_unsent_seqs.iter().copied().collect();
        let unsent_count = unsent_set.len();

        // 1. Write updated chat.json
        fs::write(
            chat_dir.join("chat.json"),
            serde_json::to_string_pretty(&merged_chat)?,
        )?;

        // 2. Write / append canonical messages.jsonl (preserving original content of newly unsent rows!)
        let jsonl_path = chat_dir.join("messages.jsonl");
        if !unsent_set.is_empty() {
            for m in &mut existing_messages {
                if unsent_set.contains(&m.seq) {
                    m.unsent = true;
                }
            }
            let tmp_path = chat_dir.join("messages.jsonl.tmp");
            {
                let mut tmp = fs::File::create(&tmp_path)?;
                for m in existing_messages.iter().chain(outcome.to_append.iter()) {
                    let mut line = serde_json::to_string(m)?;
                    line.push('\n');
                    tmp.write_all(line.as_bytes())?;
                }
                tmp.flush()?;
            }
            fs::rename(&tmp_path, &jsonl_path)?;
        } else if !outcome.to_append.is_empty() {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&jsonl_path)?;
            for msg in &outcome.to_append {
                let mut line = serde_json::to_string(msg)?;
                line.push('\n');
                file.write_all(line.as_bytes())?;
            }
            file.flush()?;
        }

        // 3. Touch manifest.json exported_at
        let manifest = BackupManifest {
            format_version: FORMAT_VERSION,
            edition: self.edition,
            account_name: None,
            exported_at: Local::now().fixed_offset(),
        };
        fs::write(
            self.backup_dir.read().unwrap().join("manifest.json"),
            serde_json::to_string_pretty(&manifest)?,
        )?;

        // 4. Update SQLite index in a transaction
        {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            upsert_chat_row(&tx, &merged_chat)?;
            for seq in &outcome.newly_unsent_seqs {
                tx.execute(
                    "UPDATE messages SET unsent = 1 WHERE chat_id = ?1 AND seq = ?2",
                    params![&chat_id, *seq as i64],
                )?;
            }
            for msg in &outcome.to_append {
                insert_message_row(&tx, msg)?;
            }
            refresh_chat_aggregates(&tx, &chat_id)?;
            tx.commit()?;
        }

        Ok(ImportResult {
            chat_id,
            chat_title: merged_chat.title,
            parsed_count,
            appended_count,
            duplicate_count,
            unsent_count,
        })
    }

    /// Rebuild the entire SQLite + FTS5 index from canonical `backup/chats/*` files on disk.
    pub fn rebuild_index_from_disk(&self) -> Result<(usize, usize)> {
        let chats_root = self.backup_dir.read().unwrap().join("chats");
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;

        tx.execute_batch(
            "DELETE FROM messages_fts;
             DELETE FROM messages;
             DELETE FROM chats;",
        )?;

        let mut chat_cnt = 0usize;
        let mut msg_cnt = 0usize;

        if chats_root.exists() {
            for entry in fs::read_dir(&chats_root)? {
                let entry = entry?;
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let chat_json_path = dir.join("chat.json");
                if !chat_json_path.exists() {
                    continue;
                }
                let chat: ChatInfo = serde_json::from_str(&fs::read_to_string(&chat_json_path)?)?;
                upsert_chat_row(&tx, &chat)?;

                let jsonl_path = dir.join("messages.jsonl");
                if jsonl_path.exists() {
                    let reader = BufReader::new(fs::File::open(&jsonl_path)?);
                    for line in reader.lines() {
                        let line = line?;
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let msg: MessageRecord = serde_json::from_str(trimmed)?;
                        insert_message_row(&tx, &msg)?;
                        msg_cnt += 1;
                    }
                }
                refresh_chat_aggregates(&tx, &chat.chat_id)?;
                chat_cnt += 1;
            }
        }

        tx.commit()?;
        info!("Rebuilt SQLite index: {chat_cnt} chats, {msg_cnt} messages");
        Ok((chat_cnt, msg_cnt))
    }

    /// Return overall `(chat_count, message_count)` from the SQLite index.
    pub fn stats(&self) -> Result<(usize, usize)> {
        let conn = self.conn.lock().unwrap();
        let chats: i64 = conn.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0))?;
        let msgs: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        Ok((chats as usize, msgs as usize))
    }

    /// List all backed-up chats ordered by most recent message timestamp descending.
    pub fn list_chats(&self) -> Result<Vec<ChatSummary>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT chat_id, title, is_group, members_json, message_count, last_message_at, last_message_preview
             FROM chats
             ORDER BY COALESCE(last_message_epoch_ms, 0) DESC, title ASC",
        )?;

        let rows = stmt.query_map([], |row| {
            let members_raw: String = row.get(3)?;
            let members: Vec<Sender> = serde_json::from_str(&members_raw).unwrap_or_default();
            let last_ts_str: Option<String> = row.get(5)?;
            let last_message_at = last_ts_str
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
            Ok(ChatSummary {
                chat_id: row.get(0)?,
                title: row.get(1)?,
                is_group: row.get::<_, i64>(2)? != 0,
                member_count: members.len(),
                message_count: row.get::<_, i64>(4)? as u64,
                last_message_at,
                last_message_preview: row.get(6)?,
            })
        })?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Fetch single chat info from index.
    pub fn get_chat(&self, chat_id: &str) -> Result<Option<ChatInfo>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT chat_id, title, is_group, members_json FROM chats WHERE chat_id = ?1",
            params![chat_id],
            |row| {
                let members_raw: String = row.get(3)?;
                let members: Vec<Sender> = serde_json::from_str(&members_raw).unwrap_or_default();
                Ok(ChatInfo {
                    chat_id: row.get(0)?,
                    title: row.get(1)?,
                    is_group: row.get::<_, i64>(2)? != 0,
                    members,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Query messages in `chat_id` ordered chronologically (`seq ASC`), with optional windowing:
    /// - If `around_seq` is specified, loads `limit` messages centered around `around_seq`.
    /// - Else if `before_seq` is specified, loads up to `limit` messages before `before_seq`.
    /// - Else loads the latest `limit` messages (so opening a huge chat room shows recent messages immediately).
    pub fn query_messages(
        &self,
        chat_id: &str,
        before_seq: Option<u64>,
        around_seq: Option<u64>,
        limit: usize,
    ) -> Result<Vec<MessageRecord>> {
        let limit = limit.clamp(1, 2000) as i64;
        let conn = self.conn.lock().unwrap();

        if let Some(center) = around_seq {
            let half = (limit / 2).max(1);
            let low = (center as i64 - half).max(1);
            let mut stmt = conn.prepare(
                "SELECT id, chat_id, seq, timestamp_rfc3339, timestamp_precision, sender_id, sender_name,
                        msg_type, text, media_json, reply_to, unsent, edited, reactions_json, source
                 FROM messages
                 WHERE chat_id = ?1 AND seq >= ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![chat_id, low, limit], map_message_row)?;
            return rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into);
        }

        if let Some(before) = before_seq {
            let mut stmt = conn.prepare(
                "SELECT id, chat_id, seq, timestamp_rfc3339, timestamp_precision, sender_id, sender_name,
                        msg_type, text, media_json, reply_to, unsent, edited, reactions_json, source
                 FROM (
                   SELECT * FROM messages
                   WHERE chat_id = ?1 AND seq < ?2
                   ORDER BY seq DESC
                   LIMIT ?3
                 )
                 ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![chat_id, before as i64, limit], map_message_row)?;
            return rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into);
        }

        let mut stmt = conn.prepare(
            "SELECT id, chat_id, seq, timestamp_rfc3339, timestamp_precision, sender_id, sender_name,
                    msg_type, text, media_json, reply_to, unsent, edited, reactions_json, source
             FROM (
               SELECT * FROM messages
               WHERE chat_id = ?1
               ORDER BY seq DESC
               LIMIT ?2
             )
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![chat_id, limit], map_message_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Full-text CJK-aware search across messages with optional `chat_id`, `msg_type`,
    /// `date_from` (`YYYY-MM-DD`), and `date_to` (`YYYY-MM-DD`) filters.
    /// - Queries with `>= 3` Unicode scalar values use SQLite FTS5 `trigram` index (`MATCH`).
    /// - Queries with `1..=2` characters (e.g. `"身分"` or `"好"`) seamlessly use `LIKE` so short
    ///   Chinese/Japanese two-character words work with 100% recall!
    /// - Empty query with active date/type filters returns matching messages directly.
    pub fn search_messages(
        &self,
        query: &str,
        chat_id: Option<&str>,
        msg_type: Option<&str>,
        date_from: Option<&str>,
        date_to: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let q = query.trim();
        let df = date_from.map(str::trim).filter(|s| !s.is_empty());
        let dt = date_to.map(str::trim).filter(|s| !s.is_empty());
        if q.is_empty() && df.is_none() && dt.is_none() && msg_type.is_none() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 500) as i64;
        let char_count = q.chars().count();
        let conn = self.conn.lock().unwrap();

        let hits = if char_count >= 3 {
            // Escape double quotes for FTS5 phrase match
            let fts_phrase = format!("\"{}\"", q.replace('"', "\"\""));
            let mut stmt = conn.prepare(
                "SELECT m.id, m.chat_id, m.seq, m.timestamp_rfc3339, m.timestamp_precision,
                        m.sender_id, m.sender_name, m.msg_type, m.text, m.media_json,
                        m.reply_to, m.unsent, m.edited, m.reactions_json, m.source, c.title
                 FROM messages_fts f
                 JOIN messages m ON m.rowid = f.rowid
                 JOIN chats c ON c.chat_id = m.chat_id
                 WHERE messages_fts MATCH ?1
                   AND (?2 IS NULL OR m.chat_id = ?2)
                   AND (?3 IS NULL OR m.msg_type = ?3)
                   AND (?4 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) >= ?4)
                   AND (?5 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) <= ?5)
                 ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
                 LIMIT ?6",
            )?;
            let rows = stmt.query_map(
                params![fts_phrase, chat_id, msg_type, df, dt, limit],
                |row| {
                    let message = map_message_row(row)?;
                    let chat_title: String = row.get(15)?;
                    Ok(SearchHit { message, chat_title })
                },
            )?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else if !q.is_empty() {
            let like_pat = format!("%{}%", q.replace('%', "\\%").replace('_', "\\_"));
            let mut stmt = conn.prepare(
                "SELECT m.id, m.chat_id, m.seq, m.timestamp_rfc3339, m.timestamp_precision,
                        m.sender_id, m.sender_name, m.msg_type, m.text, m.media_json,
                        m.reply_to, m.unsent, m.edited, m.reactions_json, m.source, c.title
                 FROM messages m
                 JOIN chats c ON c.chat_id = m.chat_id
                 WHERE (m.text LIKE ?1 ESCAPE '\\' OR m.sender_name LIKE ?1 ESCAPE '\\')
                   AND (?2 IS NULL OR m.chat_id = ?2)
                   AND (?3 IS NULL OR m.msg_type = ?3)
                   AND (?4 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) >= ?4)
                   AND (?5 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) <= ?5)
                 ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
                 LIMIT ?6",
            )?;
            let rows = stmt.query_map(
                params![like_pat, chat_id, msg_type, df, dt, limit],
                |row| {
                    let message = map_message_row(row)?;
                    let chat_title: String = row.get(15)?;
                    Ok(SearchHit { message, chat_title })
                },
            )?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.chat_id, m.seq, m.timestamp_rfc3339, m.timestamp_precision,
                        m.sender_id, m.sender_name, m.msg_type, m.text, m.media_json,
                        m.reply_to, m.unsent, m.edited, m.reactions_json, m.source, c.title
                 FROM messages m
                 JOIN chats c ON c.chat_id = m.chat_id
                 WHERE (?1 IS NULL OR m.chat_id = ?1)
                   AND (?2 IS NULL OR m.msg_type = ?2)
                   AND (?3 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) >= ?3)
                   AND (?4 IS NULL OR substr(m.timestamp_rfc3339, 1, 10) <= ?4)
                 ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
                 LIMIT ?5",
            )?;
            let rows = stmt.query_map(params![chat_id, msg_type, df, dt, limit], |row| {
                let message = map_message_row(row)?;
                let chat_title: String = row.get(15)?;
                Ok(SearchHit { message, chat_title })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        Ok(hits)
    }

    /// Export a chat room as a standalone offline HTML viewer `(filename, html_string)`.
    pub fn export_chat_html(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        let Some(chat) = self.read_chat_info_on_disk(chat_id)? else {
            return Ok(None);
        };
        let chat_dir = self.chat_dir(chat_id);
        let messages = self.read_messages_jsonl_on_disk(chat_id)?;
        let html = html_export::render_chat_html(&chat, &messages, self_sender, Some(&chat_dir));
        let safe_name = sanitize_path_segment(&chat.title);
        Ok(Some((format!("{safe_name}.html"), html)))
    }

    /// Export a complete self-contained offline `.zip` archive `(filename, zip_bytes)` containing
    /// `index.html` (linked to local `media/...`), canonical `chat.json`, `messages.jsonl`, and
    /// all original photos, videos, audio, stickers, and file attachments with zero size limit.
    pub fn export_chat_zip(
        &self,
        chat_id: &str,
        self_sender: Option<&str>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let Some(chat) = self.read_chat_info_on_disk(chat_id)? else {
            return Ok(None);
        };
        let chat_dir = self.chat_dir(chat_id);
        let messages = self.read_messages_jsonl_on_disk(chat_id)?;
        let html = html_export::render_chat_html_with_mode(
            &chat,
            &messages,
            self_sender,
            Some(&chat_dir),
            html_export::HtmlMediaMode::RelativePaths,
        );

        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let text_opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let bin_opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);

            zw.start_file("index.html", text_opts)?;
            zw.write_all(html.as_bytes())?;

            let chat_json = serde_json::to_string_pretty(&chat)?;
            zw.start_file("chat.json", text_opts)?;
            zw.write_all(chat_json.as_bytes())?;

            let jsonl_path = chat_dir.join("messages.jsonl");
            if jsonl_path.is_file() {
                zw.start_file("messages.jsonl", text_opts)?;
                zw.write_all(&fs::read(&jsonl_path)?)?;
            }

            let mut added_media_paths = HashSet::new();
            for m in &messages {
                if let Some(ref att) = m.media
                    && added_media_paths.insert(att.path.clone())
                    && let Some(full) = self.resolve_media_file(chat_id, &att.path)
                    && let Ok(bytes) = fs::read(&full)
                {
                    let zip_entry_name = att.path.replace('\\', "/");
                    zw.start_file(zip_entry_name, bin_opts)?;
                    zw.write_all(&bytes)?;
                }
            }
            zw.finish()?;
        }

        let safe_name = sanitize_path_segment(&chat.title);
        Ok(Some((format!("{safe_name}.zip"), buf.into_inner())))
    }

    /// Attach a media binary to a message in `chat_id` (either explicit `target_seq` or smart
    /// auto-matching by filename / unattached media placeholder), saving the file under
    /// `chats/<chat_id>/media/YYYY/MM/` and updating canonical `messages.jsonl` + SQLite index.
    pub fn attach_media_file(
        &self,
        chat_id: &str,
        target_seq: Option<u64>,
        filename: &str,
        mime_override: Option<String>,
        bytes: &[u8],
    ) -> Result<MessageRecord> {
        let mut messages = self.read_messages_jsonl_on_disk(chat_id)?;
        if messages.is_empty() {
            anyhow::bail!("找不到聊天室訊息，無法附加媒體");
        }

        let clean_filename = sanitize_path_segment(filename);
        let guessed_mime = mime_override
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| guess_mime_from_filename(&clean_filename).to_string());
        let inferred_type = infer_msg_type_from_mime(&guessed_mime);

        let target_idx = if let Some(seq) = target_seq {
            messages
                .iter()
                .position(|m| m.seq == seq)
                .with_context(|| format!("找不到訊息序號 #{seq}"))?
        } else {
            // 1. Exact filename match on an unattached message (e.g. `Resume.pdf`)
            messages
                .iter()
                .position(|m| {
                    m.media.is_none()
                        && m.text
                            .as_deref()
                            .is_some_and(|t| t.trim().eq_ignore_ascii_case(filename.trim()))
                })
                // 2. Earliest unattached placeholder matching the media category (Image / Video / Audio / File)
                .or_else(|| {
                    messages
                        .iter()
                        .position(|m| m.media.is_none() && m.msg_type == inferred_type)
                })
                .context("找不到尚未附加原檔的對應訊息佔位（可直接在對話氣泡上點擊「附加原檔」指定）")?
        };

        let ts = messages[target_idx].timestamp;
        let seq = messages[target_idx].seq;
        let chat_dir = self.chat_dir(chat_id);

        let sha256_hex: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        // Content-addressed deduplication within the chat folder: if an identical binary (e.g. a
        // frequently used LINE sticker or re-forwarded file) already exists on disk in this chat,
        // reuse its relative `media/...` path instead of duplicating bytes on disk!
        let existing_same_hash_path = messages.iter().find_map(|m| {
            let att = m.media.as_ref()?;
            if att.sha256.as_deref() == Some(sha256_hex.as_str())
                && chat_dir.join(&att.path).is_file()
            {
                Some(att.path.clone())
            } else {
                None
            }
        });

        let rel_path = if let Some(reused) = existing_same_hash_path {
            reused
        } else {
            let rel_dir = format!("media/{}/{}", ts.format("%Y"), ts.format("%m"));
            let candidate = format!("{rel_dir}/{seq}_{clean_filename}");
            let full_media_dir = chat_dir.join(&rel_dir);
            fs::create_dir_all(&full_media_dir)?;
            let full_media_path = chat_dir.join(&candidate);
            fs::write(&full_media_path, bytes)?;
            candidate
        };

        let attachment = MediaAttachment {
            path: rel_path,
            mime: Some(guessed_mime),
            size: Some(bytes.len() as u64),
            sha256: Some(sha256_hex),
        };

        messages[target_idx].media = Some(attachment.clone());
        if messages[target_idx].msg_type == MessageType::Text
            || messages[target_idx].msg_type == MessageType::Unknown
        {
            messages[target_idx].msg_type = inferred_type;
        }
        let updated_record = messages[target_idx].clone();

        // Atomically rewrite canonical messages.jsonl via temporary sibling file
        let jsonl_path = chat_dir.join("messages.jsonl");
        let tmp_path = chat_dir.join("messages.jsonl.tmp");
        {
            let mut tmp = fs::File::create(&tmp_path)?;
            for m in &messages {
                let mut line = serde_json::to_string(m)?;
                line.push('\n');
                tmp.write_all(line.as_bytes())?;
            }
            tmp.flush()?;
        }
        fs::rename(&tmp_path, &jsonl_path)?;

        // Update SQLite row
        {
            let conn = self.conn.lock().unwrap();
            let media_json = serde_json::to_string(&attachment)?;
            conn.execute(
                "UPDATE messages SET media_json = ?1, msg_type = ?2 WHERE chat_id = ?3 AND seq = ?4",
                params![
                    media_json,
                    updated_record.msg_type.as_str(),
                    chat_id,
                    seq as i64
                ],
            )?;
        }

        Ok(updated_record)
    }

    /// Safely resolve a relative `media/...` path inside a chat directory, preventing path traversal.
    pub fn resolve_media_file(&self, chat_id: &str, rel_path: &str) -> Option<PathBuf> {
        let rel = Path::new(rel_path);
        if rel.is_absolute() {
            return None;
        }
        for comp in rel.components() {
            if !matches!(comp, Component::Normal(_)) {
                return None;
            }
        }
        if !rel.starts_with("media") {
            return None;
        }
        let candidate = self.chat_dir(chat_id).join(rel);
        if candidate.is_file() {
            Some(candidate)
        } else {
            None
        }
    }

    /// List backed-up media attachments across all (or one) chat room, newest first.
    pub fn list_media(&self, chat_id: Option<&str>, limit: usize) -> Result<Vec<MediaItem>> {
        let limit = limit.clamp(1, 500) as i64;
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT m.id, m.chat_id, m.seq, m.timestamp_rfc3339, m.timestamp_precision,
                    m.sender_id, m.sender_name, m.msg_type, m.text, m.media_json,
                    m.reply_to, m.unsent, m.edited, m.reactions_json, m.source, c.title
             FROM messages m
             JOIN chats c ON c.chat_id = m.chat_id
             WHERE m.media_json IS NOT NULL
               AND (?1 IS NULL OR m.chat_id = ?1)
             ORDER BY m.timestamp_epoch_ms DESC, m.seq DESC
             LIMIT ?2",
        )?;

        let rows = stmt.query_map(params![chat_id, limit], |row| {
            let rec = map_message_row(row)?;
            let chat_title: String = row.get(15)?;
            Ok((rec, chat_title))
        })?;

        let mut items = Vec::new();
        for r in rows {
            let (rec, chat_title) = r?;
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

    /// Extract all HTTP/HTTPS URLs shared inside `chat_id` (newest first) for the Chat Cabinet Links drawer.
    pub fn list_chat_links(&self, chat_id: &str, limit: usize) -> Result<Vec<ChatLinkItem>> {
        let limit = limit.clamp(1, 500);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, chat_id, seq, timestamp_rfc3339, timestamp_precision, sender_id, sender_name,
                    msg_type, text, media_json, reply_to, unsent, edited, reactions_json, source
             FROM messages
             WHERE chat_id = ?1
               AND text IS NOT NULL
               AND (text LIKE '%http://%' OR text LIKE '%https://%')
             ORDER BY seq DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![chat_id, (limit * 2) as i64], map_message_row)?;

        let mut links = Vec::new();
        for r in rows {
            let rec = r?;
            let Some(ref text) = rec.text else {
                continue;
            };
            for url in extract_urls_from_text(text) {
                links.push(ChatLinkItem {
                    chat_id: rec.chat_id.clone(),
                    seq: rec.seq,
                    timestamp: rec.timestamp,
                    sender: rec.sender.clone(),
                    url,
                    context_text: text.clone(),
                });
                if links.len() >= limit {
                    return Ok(links);
                }
            }
        }
        Ok(links)
    }

    /// Scrub and verify all canonical `chat.json`, `messages.jsonl`, and `media/*` SHA-256 digests.
    pub fn verify_backup_integrity(&self) -> Result<IntegrityReport> {
        let chats_root = self.backup_dir.read().unwrap().join("chats");
        let mut chats_checked = 0usize;
        let mut messages_checked = 0usize;
        let mut media_files_verified = 0usize;
        let mut media_missing = Vec::new();
        let mut media_hash_mismatch = Vec::new();
        let mut malformed_lines = Vec::new();

        if chats_root.exists() {
            for entry in fs::read_dir(&chats_root)? {
                let entry = entry?;
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let chat_json_path = dir.join("chat.json");
                if !chat_json_path.exists() {
                    continue;
                }
                let dir_name = dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();

                if serde_json::from_str::<ChatInfo>(&fs::read_to_string(&chat_json_path)?).is_err()
                {
                    malformed_lines.push(format!("{dir_name}/chat.json"));
                    continue;
                }
                chats_checked += 1;

                let jsonl_path = dir.join("messages.jsonl");
                if !jsonl_path.exists() {
                    continue;
                }
                let mut verified_hashes: HashSet<String> = HashSet::new();
                let reader = BufReader::new(fs::File::open(&jsonl_path)?);
                for (line_idx, line) in reader.lines().enumerate() {
                    let line = line?;
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let msg: MessageRecord = match serde_json::from_str(trimmed) {
                        Ok(m) => m,
                        Err(_) => {
                            malformed_lines
                                .push(format!("{dir_name}/messages.jsonl:L{}", line_idx + 1));
                            continue;
                        }
                    };
                    messages_checked += 1;

                    if let Some(ref att) = msg.media {
                        let full = dir.join(&att.path);
                        if !full.is_file() {
                            media_missing.push(format!("{dir_name}/{}", att.path));
                        } else if let Some(ref expected_sha) = att.sha256 {
                            let cache_key = format!("{}:{expected_sha}", att.path);
                            if verified_hashes.contains(&cache_key) {
                                media_files_verified += 1;
                            } else if let Ok(bytes) = fs::read(&full) {
                                let actual_sha: String = Sha256::digest(&bytes)
                                    .iter()
                                    .map(|b| format!("{b:02x}"))
                                    .collect();
                                if &actual_sha != expected_sha {
                                    media_hash_mismatch.push(format!("{dir_name}/{}", att.path));
                                } else {
                                    verified_hashes.insert(cache_key);
                                    media_files_verified += 1;
                                }
                            }
                        } else {
                            media_files_verified += 1;
                        }
                    }
                }
            }
        }

        let healthy = media_missing.is_empty()
            && media_hash_mismatch.is_empty()
            && malformed_lines.is_empty();

        Ok(IntegrityReport {
            chats_checked,
            messages_checked,
            media_files_verified,
            media_missing,
            media_hash_mismatch,
            malformed_lines,
            healthy,
        })
    }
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

fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;

         CREATE TABLE IF NOT EXISTS chats (
             chat_id TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             is_group INTEGER NOT NULL,
             members_json TEXT NOT NULL,
             message_count INTEGER NOT NULL DEFAULT 0,
             last_message_at TEXT,
             last_message_epoch_ms INTEGER,
             last_message_preview TEXT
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
             UNIQUE(chat_id, seq)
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
    Ok(())
}

fn upsert_chat_row(conn: &Connection, chat: &ChatInfo) -> Result<()> {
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

fn insert_message_row(conn: &Connection, msg: &MessageRecord) -> Result<()> {
    let ts_rfc = msg.timestamp.to_rfc3339();
    let ts_ms = msg.timestamp.timestamp_millis();
    let media_json = msg
        .media
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let reactions_json = serde_json::to_string(&msg.reactions)?;

    conn.execute(
        "INSERT OR IGNORE INTO messages (
             id, chat_id, seq, timestamp_rfc3339, timestamp_epoch_ms, timestamp_precision,
             sender_id, sender_name, msg_type, text, media_json, reply_to,
             unsent, edited, reactions_json, source
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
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

fn refresh_chat_aggregates(conn: &Connection, chat_id: &str) -> Result<()> {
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

fn map_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRecord> {
    let ts_str: String = row.get(3)?;
    let timestamp = DateTime::parse_from_rfc3339(&ts_str).unwrap_or_else(|_| {
        DateTime::<FixedOffset>::parse_from_rfc3339("1970-01-01T00:00:00+00:00").unwrap()
    });
    let prec_str: String = row.get(4)?;
    let msg_type_str: String = row.get(7)?;
    let media_raw: Option<String> = row.get(9)?;
    let media: Option<MediaAttachment> = media_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let reactions_raw: String = row.get(13)?;
    let reactions: Vec<String> = serde_json::from_str(&reactions_raw).unwrap_or_default();
    let source_str: String = row.get(14)?;

    Ok(MessageRecord {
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
    })
}

fn sanitize_path_segment(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "chat".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    fs2::available_space(probe).ok()
}

pub fn is_cloud_synced_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower.contains("mobile documents")
        || lower.contains("icloud")
        || lower.contains("dropbox")
        || lower.contains("onedrive")
        || lower.contains("google drive")
        || lower.contains("googledrive")
}

pub fn guess_mime_from_filename(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".mp4") {
        "video/mp4"
    } else if lower.ends_with(".mov") {
        "video/quicktime"
    } else if lower.ends_with(".webm") {
        "video/webm"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".m4a") {
        "audio/mp4"
    } else if lower.ends_with(".wav") {
        "audio/wav"
    } else if lower.ends_with(".pdf") {
        "application/pdf"
    } else {
        "application/octet-stream"
    }
}

fn infer_msg_type_from_mime(mime: &str) -> MessageType {
    if mime == "image/gif" {
        MessageType::Gif
    } else if mime.starts_with("image/") {
        MessageType::Image
    } else if mime.starts_with("video/") {
        MessageType::Video
    } else if mime.starts_with("audio/") {
        MessageType::Audio
    } else {
        MessageType::File
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn stores_dedups_searches_cjk_and_rebuilds_index() {
        let dir = tempdir().unwrap();
        let backup_dir = dir.path().join("backup");
        let index_path = dir.path().join("index.db");

        let store = BackupStore::open(backup_dir.clone(), index_path.clone(), Edition::Desktop).unwrap();

        let chat = ChatInfo {
            chat_id: "chat_id_docs".into(),
            title: "身分證 學生證".into(),
            is_group: true,
            members: vec![Sender {
                id: "u_1".into(),
                display_name: "王小明".into(),
            }],
        };

        let mk = |seq: u64, ts: &str, text: &str| MessageRecord {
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
            .search_messages("身分證正面", None, None, None, None, 20)
            .unwrap();
        assert_eq!(hits3.len(), 1);

        // 2-char CJK search (hits LIKE fallback!)
        let hits2 = store
            .search_messages("護照", None, None, None, None, 20)
            .unwrap();
        assert_eq!(hits2.len(), 1);

        // Date-range filtering works
        let hits_date_miss = store
            .search_messages("護照", None, None, Some("2026-12-16"), None, 20)
            .unwrap();
        assert_eq!(hits_date_miss.len(), 0);
        let hits_date_hit = store
            .search_messages("", None, None, Some("2026-12-15"), Some("2026-12-15"), 20)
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
            .attach_media_file(
                "chat_id_docs",
                Some(1),
                "id_front.png",
                Some("image/png".into()),
                png_bytes,
            )
            .unwrap();
        let attached2 = store
            .attach_media_file(
                "chat_id_docs",
                Some(2),
                "duplicate_sticker.png",
                Some("image/png".into()),
                png_bytes,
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
        let all_msgs = store.query_messages("chat_id_docs", None, None, 20).unwrap();
        // Message #2 is STILL preserved with its original text AND marked unsent!
        let msg2 = all_msgs.iter().find(|m| m.seq == 2).unwrap();
        assert!(msg2.unsent);
        assert_eq!(msg2.text.as_deref(), Some("這是學生證反面備份"));

        let links = store.list_chat_links("chat_id_docs", 20).unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "https://glacier.example.com/docs?v=1");

        let (zip_name, zip_bytes) = store
            .export_chat_zip("chat_id_docs", Some("王小明"))
            .unwrap()
            .unwrap();
        assert_eq!(zip_name, "身分證 學生證.zip");
        assert!(zip_bytes.starts_with(b"PK\x03\x04"));

        let integrity = store.verify_backup_integrity().unwrap();
        assert!(integrity.healthy);
        assert_eq!(integrity.chats_checked, 1);
        assert_eq!(integrity.messages_checked, 4);
        assert_eq!(integrity.media_files_verified, 2);

        // Drop store, delete index.db, reopen -> auto-rebuilds index from messages.jsonl!
        drop(store);
        fs::remove_file(&index_path).unwrap();
        let reopened = BackupStore::open(backup_dir.clone(), index_path, Edition::Desktop).unwrap();
        assert_eq!(reopened.stats().unwrap(), (1, 4));
        assert_eq!(
            reopened
                .search_messages("學生證反面", None, None, None, None, 20)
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
        assert!(is_cloud_synced_path(Path::new("C:\\Users\\alice\\OneDrive\\GLB")));
        assert!(!is_cloud_synced_path(Path::new("/Users/alice/Documents/GLB")));
    }
}
