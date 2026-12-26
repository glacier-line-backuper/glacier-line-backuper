//! Read-only Model Context Protocol (MCP) JSON-RPC 2.0 server for Glacier Line Backuper.
//!
//! Supports both:
//! - **`stdio` transport** (`glb-desktop --mcp` / `glb-server --mcp`) for Claude Desktop, Cursor,
//!   Claude Code, Codex, and Antigravity (auto-detects both newline-delimited JSON and
//!   `Content-Length` framing).
//! - **Streamable HTTP transport** (`POST /api/mcp`) authenticated by `glb-api` token.

use anyhow::{Context, Result};
use glb_model::MessageRecord;
use glb_store::{BackupStore, MessageWindow, SearchFilter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Process a single MCP JSON-RPC 2.0 message against `store`.
/// Returns `None` for notifications (messages without an `id` field).
pub fn handle_jsonrpc(store: &BackupStore, raw: Value) -> Option<JsonRpcResponse> {
    let req: JsonRpcRequest = match serde_json::from_value(raw) {
        Ok(r) => r,
        Err(err) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                -32700,
                format!("Invalid JSON-RPC request: {err}"),
            ));
        }
    };
    let id = req.id?;

    if store.is_locked() {
        return Some(JsonRpcResponse::err(
            id,
            -32001,
            "備份資料庫已啟用 AES-256-GCM 加密且處於上鎖狀態，請先於 App 解鎖或設定 GLB_VAULT_PASSWORD 環境變數",
        ));
    }

    match req.method.as_str() {
        "initialize" => {
            let requested_ver = req
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let protocol_version = match requested_ver {
                "2025-03-26" | "2024-11-05" => requested_ver,
                _ => DEFAULT_PROTOCOL_VERSION,
            };
            Some(JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "glacier-line-backuper",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Read-only local LINE backup assistant powered by Glacier Line Backuper. Use `list_chats` to find `chat_id` values, `search_messages` for keyword/date search across chats, and `get_chat_messages` to read full chronological conversations for summarization, translation, or Q&A."
                }),
            ))
        }
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "resources/list" => Some(JsonRpcResponse::ok(id, json!({ "resources": [] }))),
        "prompts/list" => Some(JsonRpcResponse::ok(id, json!({ "prompts": [] }))),
        "tools/list" => Some(JsonRpcResponse::ok(
            id,
            json!({ "tools": tool_definitions() }),
        )),
        "tools/call" => {
            let name = req.params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(store, name, &args) {
                Ok(text) => Some(JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                )),
                Err(err) => Some(JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": format!("Error: {err:#}") }],
                        "isError": true
                    }),
                )),
            }
        }
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

/// Run the blocking MCP `stdio` transport loop until EOF on `stdin`.
/// Auto-detects both newline-delimited JSON-RPC (Claude Desktop / Cursor / Codex) and
/// `Content-Length` framed messages.
pub fn run_stdio_loop(store: &BackupStore) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    loop {
        let Some((payload, use_content_length)) = read_next_stdio_message(&mut reader)? else {
            break;
        };
        let parsed: Value = match serde_json::from_slice(&payload) {
            Ok(v) => v,
            Err(err) => {
                let resp = serde_json::to_vec(&JsonRpcResponse::err(
                    Value::Null,
                    -32700,
                    format!("JSON parse error: {err}"),
                ))?;
                write_stdio_message(&mut writer, &resp, use_content_length)?;
                continue;
            }
        };
        if let Some(resp) = handle_jsonrpc(store, parsed) {
            let encoded = serde_json::to_vec(&resp)?;
            write_stdio_message(&mut writer, &encoded, use_content_length)?;
        }
    }
    Ok(())
}

fn read_next_stdio_message(reader: &mut impl BufRead) -> Result<Option<(Vec<u8>, bool)>> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("Content-Length:")
            .or_else(|| trimmed.strip_prefix("content-length:"))
        {
            let len: usize = rest
                .trim()
                .parse()
                .context("Invalid Content-Length header")?;
            // Consume remaining headers until blank line:
            let mut hdr = String::new();
            loop {
                hdr.clear();
                if reader.read_line(&mut hdr)? == 0 || hdr.trim().is_empty() {
                    break;
                }
            }
            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf)?;
            return Ok(Some((buf, true)));
        }
        return Ok(Some((trimmed.as_bytes().to_vec(), false)));
    }
}

fn write_stdio_message(
    writer: &mut impl Write,
    payload: &[u8],
    use_content_length: bool,
) -> Result<()> {
    if use_content_length {
        write!(writer, "Content-Length: {}\r\n\r\n", payload.len())?;
        writer.write_all(payload)?;
    } else {
        writer.write_all(payload)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_chats",
            "description": "List backed-up LINE chat rooms (1-on-1 friends and groups) ordered by most recent activity, optionally filtered by chat title.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional substring filter for chat room title."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of chats to return (default 100, max 500)."
                    }
                }
            }
        },
        {
            "name": "search_messages",
            "description": "Full-text search across all backed-up LINE chats (supports Traditional/Simplified Chinese, Japanese, Thai, and English), optionally scoped to one chat_id and/or date range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keyword or phrase to search for."
                    },
                    "chat_id": {
                        "type": "string",
                        "description": "Optional chat_id from `list_chats` to restrict search to one room."
                    },
                    "date_from": {
                        "type": "string",
                        "description": "Optional inclusive start date in YYYY-MM-DD format."
                    },
                    "date_to": {
                        "type": "string",
                        "description": "Optional inclusive end date in YYYY-MM-DD format."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum hits to return (default 50, max 200)."
                    }
                }
            }
        },
        {
            "name": "get_chat_messages",
            "description": "Read chronological messages (oldest to newest) from a specific LINE chat room for summarization, translation, meeting notes, or context around a message sequence number.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chat_id": {
                        "type": "string",
                        "description": "Target `chat_id` obtained from `list_chats` or `search_messages`."
                    },
                    "around_seq": {
                        "type": "integer",
                        "description": "Optional message `seq` number to read surrounding context around. Omit to read the latest messages (or messages within `date_from`..`date_to`)."
                    },
                    "date_from": {
                        "type": "string",
                        "description": "Optional inclusive start date in YYYY-MM-DD format."
                    },
                    "date_to": {
                        "type": "string",
                        "description": "Optional inclusive end date in YYYY-MM-DD format."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum messages to return (default 100, max 500)."
                    }
                },
                "required": ["chat_id"]
            }
        },
        {
            "name": "list_chat_links",
            "description": "List URLs shared inside a specific LINE chat room along with sender, timestamp, and message context.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chat_id": {
                        "type": "string",
                        "description": "Target `chat_id`."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum links to return (default 50, max 200)."
                    }
                },
                "required": ["chat_id"]
            }
        },
        {
            "name": "list_media_files",
            "description": "List backed-up photos, videos, and document attachments across all chats or within a specific chat room.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chat_id": {
                        "type": "string",
                        "description": "Optional `chat_id` filter."
                    },
                    "media_type": {
                        "type": "string",
                        "enum": ["image", "video", "file", "sticker"],
                        "description": "Optional media category filter."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum items to return (default 50, max 200)."
                    }
                }
            }
        }
    ])
}

fn call_tool(store: &BackupStore, name: &str, args: &Value) -> Result<String> {
    match name {
        "list_chats" => {
            let filter_q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let chats = store.list_chats()?;
            let mut lines = Vec::new();
            for c in chats {
                if let Some(ref q) = filter_q
                    && !c.title.to_lowercase().contains(q)
                {
                    continue;
                }
                let kind = if c.is_group {
                    "群組"
                } else {
                    "個人/對話"
                };
                let last_ts = c
                    .last_message_at
                    .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "-".to_string());
                let preview = c.last_message_preview.unwrap_or_default();
                lines.push(format!(
                    "- [{}] {} ({}, {} 人, {} 則訊息, 最後訊息: {}) — {}",
                    c.chat_id, c.title, kind, c.member_count, c.message_count, last_ts, preview
                ));
                if lines.len() >= limit {
                    break;
                }
            }
            if lines.is_empty() {
                Ok("找不到符合條件的聊天室。".to_string())
            } else {
                Ok(format!(
                    "共找到 {} 個聊天室：\n{}",
                    lines.len(),
                    lines.join("\n")
                ))
            }
        }
        "search_messages" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let chat_id = args.get("chat_id").and_then(Value::as_str);
            let date_from = args.get("date_from").and_then(Value::as_str);
            let date_to = args.get("date_to").and_then(Value::as_str);
            if query.trim().is_empty()
                && chat_id.unwrap_or("").trim().is_empty()
                && date_from.unwrap_or("").trim().is_empty()
                && date_to.unwrap_or("").trim().is_empty()
            {
                anyhow::bail!(
                    "請至少提供 query、chat_id 或日期區間（date_from / date_to）其中一項"
                );
            }
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let hits = store.search_messages(
                SearchFilter {
                    query,
                    chat_id,
                    msg_type: None,
                    date_from,
                    date_to,
                },
                limit,
            )?;
            if hits.is_empty() {
                return Ok("找不到符合條件的訊息。".to_string());
            }
            let mut lines = Vec::with_capacity(hits.len());
            for hit in hits {
                lines.push(format_message_line(
                    Some(&hit.chat_title),
                    &hit.message,
                    true,
                ));
            }
            Ok(format!(
                "搜尋結果（共 {} 筆）：\n{}",
                lines.len(),
                lines.join("\n")
            ))
        }
        "get_chat_messages" => {
            let chat_id = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("缺少必填參數 chat_id")?;
            let chat = store
                .get_chat(chat_id)?
                .with_context(|| format!("找不到聊天室 {chat_id}"))?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let date_from = args
                .get("date_from")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let date_to = args
                .get("date_to")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let around_seq = args.get("around_seq").and_then(Value::as_u64);

            let messages: Vec<MessageRecord> = if date_from.is_some() || date_to.is_some() {
                let mut hits = store.search_messages(
                    SearchFilter {
                        query: "",
                        chat_id: Some(chat_id),
                        msg_type: None,
                        date_from,
                        date_to,
                    },
                    limit,
                )?;
                // `search_messages` returns newest-first; sort oldest-to-newest for reading:
                hits.reverse();
                hits.into_iter().map(|h| h.message).collect()
            } else {
                let window = match around_seq {
                    Some(seq) => MessageWindow::Around(seq),
                    None => MessageWindow::Latest,
                };
                store.query_messages(chat_id, window, limit)?
            };

            let members: Vec<&str> = chat
                .members
                .iter()
                .map(|m| m.display_name.as_str())
                .collect();
            let header = format!(
                "聊天室：{} ({})\n成員：{}\n訊息數：{} 則（依時間由舊到新排列）\n---",
                chat.title,
                chat.chat_id,
                members.join("、"),
                messages.len()
            );
            let lines: Vec<String> = messages
                .iter()
                .map(|m| format_message_line(None, m, false))
                .collect();
            Ok(format!("{header}\n{}", lines.join("\n")))
        }
        "list_chat_links" => {
            let chat_id = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("缺少必填參數 chat_id")?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let links = store.list_chat_links(chat_id, limit)?;
            if links.is_empty() {
                return Ok("此聊天室尚無分享連結記錄。".to_string());
            }
            let lines: Vec<String> = links
                .into_iter()
                .map(|l| {
                    format!(
                        "- [#{} {}] {}: {} （內容：{}）",
                        l.seq,
                        l.timestamp.format("%Y-%m-%d %H:%M"),
                        l.sender.display_name,
                        l.url,
                        l.context_text.replace('\n', " ")
                    )
                })
                .collect();
            Ok(lines.join("\n"))
        }
        "list_media_files" => {
            let chat_id = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let wanted_type = args
                .get("media_type")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let items = store.list_media(chat_id, limit * 4)?;
            let mut lines = Vec::new();
            for item in items {
                let kind = item.msg_type.as_str();
                if let Some(wt) = wanted_type {
                    let matches = match wt {
                        "image" => matches!(kind, "image" | "gif"),
                        "video" => kind == "video",
                        "sticker" => kind == "sticker",
                        "file" => !matches!(kind, "image" | "gif" | "video" | "sticker"),
                        _ => kind == wt,
                    };
                    if !matches {
                        continue;
                    }
                }
                lines.push(format!(
                    "- [{} #{} {}] {} ({}): {} -> {}",
                    item.chat_title,
                    item.seq,
                    item.timestamp.format("%Y-%m-%d %H:%M"),
                    item.sender.display_name,
                    kind,
                    item.text.unwrap_or_default(),
                    item.media.path
                ));
                if lines.len() >= limit {
                    break;
                }
            }
            if lines.is_empty() {
                Ok("找不到符合條件的媒體檔案。".to_string())
            } else {
                Ok(lines.join("\n"))
            }
        }
        other => anyhow::bail!("Unknown MCP tool: {other}"),
    }
}

fn format_message_line(
    chat_title: Option<&str>,
    m: &MessageRecord,
    include_chat_id: bool,
) -> String {
    let ts = m.timestamp.format("%Y-%m-%d %H:%M");
    let prefix = match (chat_title, include_chat_id) {
        (Some(title), true) => format!("[{} ({}) #{} {}]", title, m.chat_id, m.seq, ts),
        (Some(title), false) => format!("[{} #{} {}]", title, m.seq, ts),
        (None, _) => format!("[#{} {}]", m.seq, ts),
    };
    let unsent = if m.unsent { " [對方已收回]" } else { "" };
    let reply = m
        .reply_to
        .as_deref()
        .map(|r| format!(" (回覆 {r})"))
        .unwrap_or_default();
    let body = m
        .text
        .clone()
        .unwrap_or_else(|| format!("[{}]", m.msg_type.as_str()));
    let media_note = m
        .media
        .as_ref()
        .map(|att| format!(" [附件: {}]", att.path))
        .unwrap_or_default();
    format!(
        "{prefix} {}{unsent}{reply}: {body}{media_note}",
        m.sender.display_name
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glb_model::{
        ChatInfo, Edition, FORMAT_VERSION, MessageSource, MessageType, Sender, TimestampPrecision,
    };
    use serde_json::json;

    #[test]
    fn mcp_initialize_list_and_call_tools_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let store = BackupStore::open(
            dir.path().join("backup"),
            dir.path().join("index.db"),
            Edition::Desktop,
        )
        .unwrap();
        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-26T10:30:00+08:00").unwrap();
        store
            .ingest_chat_messages(
                ChatInfo {
                    chat_id: "chat_1".into(),
                    title: "產品開發群".into(),
                    is_group: true,
                    members: vec![Sender {
                        id: "u1".into(),
                        display_name: "Alice".into(),
                    }],
                    line_room_mid: None,
                    previous_titles: Vec::new(),
                },
                vec![MessageRecord {
                    format_version: FORMAT_VERSION,
                    id: "line_1001".into(),
                    chat_id: "chat_1".into(),
                    seq: 1,
                    timestamp: ts,
                    timestamp_precision: TimestampPrecision::Minute,
                    sender: Sender {
                        id: "u1".into(),
                        display_name: "Alice".into(),
                    },
                    msg_type: MessageType::Text,
                    text: Some("下週二下午三點確認官網與 MCP 上線".into()),
                    media: None,
                    reply_to: None,
                    unsent: false,
                    edited: false,
                    reactions: Vec::new(),
                    source: MessageSource::ChromeExt,
                    raw: None,
                }],
            )
            .unwrap();

        // 1. initialize
        let init = handle_jsonrpc(
            &store,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
        )
        .unwrap();
        assert!(init.error.is_none());
        assert_eq!(
            init.result.unwrap()["serverInfo"]["name"],
            "glacier-line-backuper"
        );

        // 2. notifications return None
        assert!(
            handle_jsonrpc(
                &store,
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
            )
            .is_none()
        );

        // 3. tools/list
        let tools = handle_jsonrpc(
            &store,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .unwrap();
        assert_eq!(tools.result.unwrap()["tools"].as_array().unwrap().len(), 5);

        // 4. tools/call search_messages & get_chat_messages
        let search = handle_jsonrpc(
            &store,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "search_messages",
                    "arguments": { "query": "官網與 MCP" }
                }
            }),
        )
        .unwrap();
        let text = search.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(text.contains("產品開發群"));
        assert!(text.contains("下週二下午三點確認官網與 MCP 上線"));

        let convo = handle_jsonrpc(
            &store,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "get_chat_messages",
                    "arguments": { "chat_id": "chat_1" }
                }
            }),
        )
        .unwrap();
        let convo_text = convo.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(convo_text.contains("Alice: 下週二下午三點確認官網與 MCP 上線"));
    }
}
