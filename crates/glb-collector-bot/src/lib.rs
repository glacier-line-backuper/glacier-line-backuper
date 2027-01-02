//! LINE Official Account Messaging API Webhook Collector (`glb-collector-bot`, Collector C).
//!
//! Designed for Server Edition (`docs/planning/glacier-line-backuper.md` §5.3):
//! - Verifies `X-Line-Signature` (`HMAC-SHA256(channel_secret, raw_body)` base64) in constant time.
//! - Parses real-time `message` webhook events (`text`, `image`, `video`, `audio`, `file`,
//!   `sticker`, `location`) with true LINE message IDs and millisecond timestamps.
//! - Optionally downloads original media content from `https://api-data.line.me/v2/bot/message/{id}/content`
//!   when `channel_access_token` is configured.

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Local, TimeZone, Utc};
use glb_model::{
    ChatInfo, FORMAT_VERSION, MessageRecord, MessageSource, MessageType, Sender,
    TimestampPrecision, ext_for_mime,
};
use glb_store::{BackupStore, MediaUpload};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone)]
pub struct BotConfig {
    pub channel_secret: String,
    pub channel_access_token: Option<String>,
}

impl BotConfig {
    pub fn from_env() -> Option<Self> {
        let secret = std::env::var("GLB_LINE_CHANNEL_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let token = std::env::var("GLB_LINE_CHANNEL_ACCESS_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Some(Self {
            channel_secret: secret,
            channel_access_token: token,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct WebhookIngestSummary {
    pub events_received: usize,
    pub messages_appended: usize,
    pub messages_marked_unsent: usize,
}

#[derive(Debug, Deserialize)]
struct WebhookPayload {
    #[serde(default)]
    events: Vec<WebhookEvent>,
}

#[derive(Debug, Deserialize)]
struct WebhookEvent {
    #[serde(rename = "type")]
    event_type: String,
    #[serde(default)]
    timestamp: i64,
    source: Option<EventSource>,
    message: Option<EventMessage>,
    unsend: Option<UnsendDetail>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnsendDetail {
    message_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventSource {
    #[serde(rename = "type")]
    source_type: String,
    user_id: Option<String>,
    group_id: Option<String>,
    room_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventMessage {
    id: String,
    #[serde(rename = "type")]
    msg_type: String,
    text: Option<String>,
    file_name: Option<String>,
    file_size: Option<u64>,
    package_id: Option<String>,
    sticker_id: Option<String>,
    title: Option<String>,
    address: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    quoted_message_id: Option<String>,
    content_provider: Option<ContentProvider>,
}

#[derive(Debug, Deserialize)]
struct ContentProvider {
    #[serde(rename = "type")]
    provider_type: String,
}

/// Verify `X-Line-Signature` header (`Base64(HMAC-SHA256(channel_secret, raw_body))`).
pub fn verify_line_signature(channel_secret: &str, raw_body: &[u8], signature_b64: &str) -> bool {
    let Ok(provided_mac) = BASE64.decode(signature_b64.trim()) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(channel_secret.as_bytes()) else {
        return false;
    };
    mac.update(raw_body);
    mac.verify_slice(&provided_mac).is_ok()
}

/// Compute base64 `X-Line-Signature` (helper for tests & tooling).
pub fn compute_line_signature(channel_secret: &str, raw_body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(channel_secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(raw_body);
    BASE64.encode(mac.finalize().into_bytes())
}

/// Media announced by a webhook event and still to be fetched from the LINE Data API.
/// Keyed by permanent `message_id` (`line_<id>`) rather than `seq`, so concurrent TXT backfills
/// renumbering the chat cannot cause the media to land on a different message.
struct PendingDownload {
    chat_id: String,
    message_id: String,
    line_message_id: String,
    file_name: Option<String>,
    msg_type: MessageType,
}

/// Parse and store a verified LINE Messaging API webhook JSON body.
///
/// Media is downloaded by a background task: LINE expects a quick response and redelivers the
/// webhook otherwise. Must be called from within a Tokio runtime.
pub async fn ingest_webhook_payload(
    store: Arc<BackupStore>,
    cfg: &BotConfig,
    raw_body: &[u8],
) -> Result<WebhookIngestSummary> {
    let payload: WebhookPayload =
        serde_json::from_slice(raw_body).context("Invalid LINE webhook JSON payload")?;
    let events_received = payload.events.len();

    // One batch per chat, so that a chat's history is read and written only once.
    let mut batches: BTreeMap<String, ChatBatch> = BTreeMap::new();
    let mut unsends: Vec<(String, String)> = Vec::new();
    for event in payload.events {
        if event.event_type == "unsend"
            && let (Some(source), Some(detail)) = (&event.source, &event.unsend)
        {
            let (chat_id, _, _) = chat_identity(source);
            unsends.push((chat_id, format!("line_{}", detail.message_id)));
            continue;
        }
        if let Some((chat, incoming)) = convert_event(event) {
            batches
                .entry(chat.chat_id.clone())
                .and_modify(|batch| batch.chat.members.extend(chat.members.iter().cloned()))
                .or_insert_with(|| ChatBatch {
                    chat,
                    messages: Vec::new(),
                })
                .messages
                .push(incoming);
        }
    }

    let store_for_ingest = Arc::clone(&store);
    let (messages_appended, messages_marked_unsent, downloads) =
        tokio::task::spawn_blocking(move || ingest_batches(&store_for_ingest, batches, &unsends))
            .await??;

    if let Some(token) = cfg.channel_access_token.clone()
        && !downloads.is_empty()
    {
        tokio::spawn(download_all(store, token, downloads));
    }

    Ok(WebhookIngestSummary {
        events_received,
        messages_appended,
        messages_marked_unsent,
    })
}

struct ChatBatch {
    chat: ChatInfo,
    messages: Vec<IncomingMessage>,
}

struct IncomingMessage {
    record: MessageRecord,
    line_message_id: String,
    file_name: Option<String>,
    has_line_content: bool,
}

fn ingest_batches(
    store: &BackupStore,
    batches: BTreeMap<String, ChatBatch>,
    unsends: &[(String, String)],
) -> Result<(usize, usize, Vec<PendingDownload>)> {
    let mut appended = 0;
    let mut downloads = Vec::new();
    for (chat_id, batch) in batches {
        let records = batch.messages.iter().map(|m| m.record.clone()).collect();
        let outcome = store.ingest_with_mapping(batch.chat, records)?;
        appended += outcome.result.appended_count;
        for (idx, stored) in outcome.appended {
            let incoming = &batch.messages[idx];
            if incoming.has_line_content {
                downloads.push(PendingDownload {
                    chat_id: chat_id.clone(),
                    message_id: stored.id,
                    line_message_id: incoming.line_message_id.clone(),
                    file_name: incoming.file_name.clone(),
                    msg_type: stored.msg_type,
                });
            }
        }
    }
    let mut marked_unsent = 0;
    for (chat_id, message_id) in unsends {
        if store.mark_message_unsent_by_id(chat_id, message_id)? {
            marked_unsent += 1;
        }
    }
    Ok((appended, marked_unsent, downloads))
}

fn chat_identity(source: &EventSource) -> (String, String, bool) {
    let (kind, id, label) = match source.source_type.as_str() {
        "group" => ("group", source.group_id.as_deref(), "群組"),
        "room" => ("room", source.room_id.as_deref(), "聊天室"),
        _ => ("user", source.user_id.as_deref(), "用戶"),
    };
    let id = id.unwrap_or("unknown");
    (
        format!("bot_{kind}_{id}"),
        format!("LINE {label} ({})", short_id(id)),
        kind != "user",
    )
}

fn convert_event(event: WebhookEvent) -> Option<(ChatInfo, IncomingMessage)> {
    let (msg, source) = match (event.event_type.as_str(), event.message, event.source) {
        ("message", Some(msg), Some(source)) => (msg, source),
        _ => return None,
    };
    let (chat_id, title, is_group) = chat_identity(&source);
    let sender_uid = source.user_id.as_deref().unwrap_or("line_member");
    let sender = Sender {
        id: sender_uid.to_string(),
        display_name: format!("User {}", short_id(sender_uid)),
    };
    let chat = ChatInfo {
        more: Default::default(),
        chat_id,
        title,
        is_group,
        members: vec![sender.clone()],
        line_room_mid: None,
        previous_titles: Vec::new(),
    };

    let (msg_type, text) = map_event_message(&msg);
    let is_media = matches!(
        msg_type,
        MessageType::Image | MessageType::Video | MessageType::Audio | MessageType::File
    );
    let hosted_by_line = msg
        .content_provider
        .as_ref()
        .is_none_or(|p| p.provider_type == "line");
    let record = MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: format!("line_{}", msg.id),
        chat_id: chat.chat_id.clone(),
        seq: 1,
        timestamp: Utc
            .timestamp_millis_opt(event.timestamp)
            .single()
            .unwrap_or_else(Utc::now)
            .with_timezone(&Local)
            .fixed_offset(),
        timestamp_precision: TimestampPrecision::Millisecond,
        sender,
        msg_type,
        text,
        media: None,
        reply_to: msg.quoted_message_id.map(|q| format!("line_{q}")),
        unsent: false,
        edited: false,
        reactions: Vec::new(),
        source: MessageSource::Bot,
        raw: (msg_type == MessageType::Sticker).then(
            || serde_json::json!({ "packageId": msg.package_id, "stickerId": msg.sticker_id }),
        ),
        deleted_at: None,
        readings: Vec::new(),
    };
    let incoming = IncomingMessage {
        record,
        line_message_id: msg.id,
        file_name: msg.file_name,
        has_line_content: is_media && hosted_by_line,
    };
    Some((chat, incoming))
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

async fn download_all(store: Arc<BackupStore>, token: String, downloads: Vec<PendingDownload>) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            warn!("Cannot create HTTP client for Bot media: {err}");
            return;
        }
    };
    for item in downloads {
        let id = item.line_message_id.clone();
        match download_and_attach(&store, &client, &token, item).await {
            Ok(()) => info!("Saved Bot webhook media {id}"),
            Err(err) => warn!("Failed to save Bot webhook media {id}: {err:#}"),
        }
    }
}

async fn download_and_attach(
    store: &Arc<BackupStore>,
    client: &reqwest::Client,
    token: &str,
    item: PendingDownload,
) -> Result<()> {
    let (bytes, mime) = download_bot_content(client, token, &item.line_message_id).await?;
    let filename = item.file_name.unwrap_or_else(|| {
        let ext = file_extension(mime.as_deref(), item.msg_type);
        format!("bot_{}.{ext}", item.line_message_id)
    });
    let upload = MediaUpload {
        target_id: Some(item.message_id),
        target_seq: None,
        filename,
        mime,
        bytes,
    };
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || store.attach_media_file(&item.chat_id, upload)).await??;
    Ok(())
}

fn map_event_message(msg: &EventMessage) -> (MessageType, Option<String>) {
    match msg.msg_type.as_str() {
        "text" => (MessageType::Text, msg.text.clone()),
        "image" => (MessageType::Image, Some("[圖片]".to_string())),
        "video" => (MessageType::Video, Some("[影片]".to_string())),
        "audio" => (MessageType::Audio, Some("[語音訊息]".to_string())),
        "file" => {
            let label = match (&msg.file_name, msg.file_size) {
                (Some(name), Some(sz)) => format!("{name} ({sz} B)"),
                (Some(name), None) => name.clone(),
                _ => "[檔案]".to_string(),
            };
            (MessageType::File, Some(label))
        }
        "sticker" => {
            let label = match (&msg.package_id, &msg.sticker_id) {
                (Some(pkg), Some(stk)) => format!("[貼圖 #{stk} (包 {pkg})]"),
                _ => "[貼圖]".to_string(),
            };
            (MessageType::Sticker, Some(label))
        }
        "location" => {
            let mut parts = Vec::new();
            if let Some(ref t) = msg.title {
                parts.push(t.clone());
            }
            if let Some(ref a) = msg.address {
                parts.push(a.clone());
            }
            if let (Some(lat), Some(lng)) = (msg.latitude, msg.longitude) {
                parts.push(format!("({lat:.5}, {lng:.5})"));
            }
            let text = if parts.is_empty() {
                "[位置資訊]".to_string()
            } else {
                parts.join(" — ")
            };
            (MessageType::Location, Some(text))
        }
        _ => (MessageType::Unknown, msg.text.clone()),
    }
}

/// Largest attachment kept in memory while it is downloaded. LINE itself limits files well below.
const MAX_BOT_MEDIA_BYTES: usize = 512 * 1024 * 1024;

async fn download_bot_content(
    client: &reqwest::Client,
    token: &str,
    message_id: &str,
) -> Result<(Vec<u8>, Option<String>)> {
    let url = format!("https://api-data.line.me/v2/bot/message/{message_id}/content");
    let resp = client
        .get(&url)
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?;
    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string());
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_BOT_MEDIA_BYTES as u64)
    {
        bail!("Bot media {message_id} is larger than the {MAX_BOT_MEDIA_BYTES} byte limit");
    }
    let mut resp = resp;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if bytes.len() + chunk.len() > MAX_BOT_MEDIA_BYTES {
            bail!("Bot media {message_id} is larger than the {MAX_BOT_MEDIA_BYTES} byte limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, mime))
}

fn file_extension(mime: Option<&str>, msg_type: MessageType) -> &'static str {
    mime.and_then(ext_for_mime).unwrap_or(match msg_type {
        MessageType::Image => "jpg",
        MessageType::Video => "mp4",
        MessageType::Audio => "m4a",
        _ => "bin",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glb_model::Edition;
    use tempfile::tempdir;

    #[test]
    fn verifies_hmac_sha256_line_signature() {
        let secret = "test_channel_secret_123";
        let body = br#"{"events":[{"type":"message"}]}"#;
        let sig = compute_line_signature(secret, body);
        assert!(verify_line_signature(secret, body, &sig));
        assert!(!verify_line_signature("wrong_secret", body, &sig));
        assert!(!verify_line_signature(secret, b"tampered", &sig));
    }

    #[tokio::test]
    async fn ingests_group_webhook_events_and_deduplicates_retries() {
        let dir = tempdir().unwrap();
        let store = Arc::new(
            BackupStore::open(
                dir.path().join("backup"),
                dir.path().join("index.db"),
                Edition::Server,
            )
            .unwrap(),
        );

        let cfg = BotConfig {
            channel_secret: "sec".into(),
            channel_access_token: None,
        };

        let payload = r#"{
            "destination": "Udeadbeef",
            "events": [
                { "type": "accountEvent", "mode": "active" },
                {
                    "type": "message",
                    "timestamp": 1735089600123,
                    "source": {
                        "type": "group",
                        "groupId": "C1234567890abcdef",
                        "userId": "U9876543210fedcba"
                    },
                    "message": {
                        "id": "5400001",
                        "type": "text",
                        "text": "專案群組自動備份測試"
                    }
                },
                {
                    "type": "message",
                    "timestamp": 1735089605000,
                    "source": {
                        "type": "group",
                        "groupId": "C1234567890abcdef",
                        "userId": "U9876543210fedcba"
                    },
                    "message": {
                        "id": "5400002",
                        "type": "sticker",
                        "packageId": "11537",
                        "stickerId": "52002734"
                    }
                }
            ]
        }"#
        .as_bytes();

        let summary1 = ingest_webhook_payload(Arc::clone(&store), &cfg, payload)
            .await
            .unwrap();
        assert_eq!(summary1.events_received, 3);
        assert_eq!(summary1.messages_appended, 2);

        // Webhook redelivery with identical LINE message IDs must append 0 duplicates
        let summary2 = ingest_webhook_payload(Arc::clone(&store), &cfg, payload)
            .await
            .unwrap();
        assert_eq!(summary2.messages_appended, 0);
        assert_eq!(store.stats().unwrap(), (1, 2));

        // LINE `unsend` webhook marks `line_5400001` as unsent while preserving its text:
        let unsend_payload = br#"{
            "events": [{
                "type": "unsend",
                "timestamp": 1735089610000,
                "source": { "type": "group", "groupId": "C1234567890abcdef", "userId": "U9876543210fedcba" },
                "unsend": { "messageId": "5400001" }
            }]
        }"#;
        let summary3 = ingest_webhook_payload(Arc::clone(&store), &cfg, unsend_payload)
            .await
            .unwrap();
        assert_eq!(summary3.messages_marked_unsent, 1);
        let msgs = store
            .query_messages(
                "bot_group_C1234567890abcdef",
                glb_store::MessageWindow::Latest,
                10,
            )
            .unwrap();
        assert!(msgs[0].unsent);

        // Same webhook payload containing duplicate event IDs within a single HTTP request must
        // append only 1 message (same-batch dedup + store uniqueness):
        let dup_batch_payload = br#"{
            "events": [
                {
                    "type": "message",
                    "timestamp": 1735089620000,
                    "source": { "type": "group", "groupId": "C1234567890abcdef", "userId": "U9876543210fedcba" },
                    "message": { "id": "5400099", "type": "text", "text": "same-batch duplicate" }
                },
                {
                    "type": "message",
                    "timestamp": 1735089620000,
                    "source": { "type": "group", "groupId": "C1234567890abcdef", "userId": "U9876543210fedcba" },
                    "message": { "id": "5400099", "type": "text", "text": "same-batch duplicate" }
                }
            ]
        }"#;
        let summary4 = ingest_webhook_payload(Arc::clone(&store), &cfg, dup_batch_payload)
            .await
            .unwrap();
        assert_eq!(summary4.events_received, 2);
        assert_eq!(summary4.messages_appended, 1);
        assert_eq!(store.stats().unwrap(), (1, 3));
        assert_eq!(msgs[0].text.as_deref(), Some("專案群組自動備份測試"));
    }
}
