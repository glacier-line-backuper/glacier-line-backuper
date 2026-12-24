//! LINE Official Account Messaging API Webhook Collector (`glb-collector-bot`, Collector C).
//!
//! Designed for Server Edition (`glacier-line-backuper.md` §5.3):
//! - Verifies `X-Line-Signature` (`HMAC-SHA256(channel_secret, raw_body)` base64) in constant time.
//! - Parses real-time `message` webhook events (`text`, `image`, `video`, `audio`, `file`,
//!   `sticker`, `location`) with true LINE message IDs and millisecond timestamps.
//! - Optionally downloads original media content from `https://api-data.line.me/v2/bot/message/{id}/content`
//!   when `channel_access_token` is configured.

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{FixedOffset, Local, TimeZone, Utc};
use glb_model::{
    ChatInfo, FORMAT_VERSION, MessageRecord, MessageSource, MessageType, Sender, TimestampPrecision,
};
use glb_store::BackupStore;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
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
    timestamp: i64,
    source: EventSource,
    message: Option<EventMessage>,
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

/// Parse and ingest a verified LINE Messaging API webhook JSON body into `BackupStore`.
pub async fn ingest_webhook_payload(
    store: &BackupStore,
    cfg: &BotConfig,
    raw_body: &[u8],
) -> Result<WebhookIngestSummary> {
    let payload: WebhookPayload =
        serde_json::from_slice(raw_body).context("Invalid LINE webhook JSON payload")?;
    let events_received = payload.events.len();
    let local_offset: FixedOffset = *Local::now().fixed_offset().offset();

    let http_client = cfg.channel_access_token.as_ref().and_then(|_| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .ok()
    });

    let mut messages_appended = 0usize;

    for ev in payload.events {
        if ev.event_type != "message" {
            continue;
        }
        let Some(msg) = ev.message else {
            continue;
        };

        let (chat_id, title, is_group) = match ev.source.source_type.as_str() {
            "group" => {
                let gid = ev
                    .source
                    .group_id
                    .clone()
                    .unwrap_or_else(|| "unknown_group".to_string());
                let short = &gid[..gid.len().min(8)];
                (format!("bot_group_{gid}"), format!("LINE 群組 ({short})"), true)
            }
            "room" => {
                let rid = ev
                    .source
                    .room_id
                    .clone()
                    .unwrap_or_else(|| "unknown_room".to_string());
                let short = &rid[..rid.len().min(8)];
                (format!("bot_room_{rid}"), format!("LINE 聊天室 ({short})"), true)
            }
            _ => {
                let uid = ev
                    .source
                    .user_id
                    .clone()
                    .unwrap_or_else(|| "unknown_user".to_string());
                let short = &uid[..uid.len().min(8)];
                (format!("bot_user_{uid}"), format!("LINE 用戶 ({short})"), false)
            }
        };

        let sender_uid = ev
            .source
            .user_id
            .clone()
            .unwrap_or_else(|| "line_member".to_string());
        let short_uid = &sender_uid[..sender_uid.len().min(8)];
        let sender = Sender {
            id: sender_uid.clone(),
            display_name: format!("User {short_uid}"),
        };

        let ts_utc = Utc
            .timestamp_millis_opt(ev.timestamp)
            .single()
            .unwrap_or_else(Utc::now);
        let timestamp = ts_utc.with_timezone(&local_offset);

        let (mapped_type, text) = map_event_message(&msg);
        let raw_meta: Option<Value> = if mapped_type == MessageType::Sticker {
            Some(serde_json::json!({
                "packageId": msg.package_id,
                "stickerId": msg.sticker_id,
            }))
        } else {
            None
        };

        let record = MessageRecord {
            format_version: FORMAT_VERSION,
            id: format!("line_{}", msg.id),
            chat_id: chat_id.clone(),
            seq: 1,
            timestamp,
            timestamp_precision: TimestampPrecision::Millisecond,
            sender: sender.clone(),
            msg_type: mapped_type,
            text,
            media: None,
            reply_to: msg.quoted_message_id.as_ref().map(|q| format!("line_{q}")),
            unsent: false,
            edited: false,
            reactions: Vec::new(),
            source: MessageSource::Bot,
            raw: raw_meta,
        };

        let chat_info = ChatInfo {
            chat_id: chat_id.clone(),
            title,
            is_group,
            members: vec![sender],
        };

        let import_res = store.ingest_chat_messages(chat_info, vec![record])?;
        messages_appended += import_res.appended_count;

        // Download original binary attachment via LINE Messaging Data API if token is configured
        let should_download_binary = matches!(
            mapped_type,
            MessageType::Image | MessageType::Video | MessageType::Audio | MessageType::File
        ) && msg
            .content_provider
            .as_ref()
            .map(|p| p.provider_type == "line")
            .unwrap_or(true);

        if import_res.appended_count > 0
            && should_download_binary
            && let (Some(token), Some(client)) = (&cfg.channel_access_token, &http_client)
        {
            match download_bot_content(client, token, &msg.id).await {
                Ok((bytes, content_type)) => {
                    let target_seq = store
                        .read_messages_jsonl_on_disk(&chat_id)
                        .ok()
                        .and_then(|list| {
                            let expected_id = format!("line_{}", msg.id);
                            list.into_iter().rev().find(|m| m.id == expected_id).map(|m| m.seq)
                        });
                    let fname = msg.file_name.clone().unwrap_or_else(|| {
                        let ext = ext_from_mime(content_type.as_deref(), mapped_type);
                        format!("bot_{}.{}", msg.id, ext)
                    });
                    if let Err(err) = store.attach_media_file(
                        &chat_id,
                        target_seq,
                        &fname,
                        content_type,
                        &bytes,
                    ) {
                        warn!("Failed to attach Bot webhook media for {}: {err:#}", msg.id);
                    } else {
                        info!("Saved Bot webhook media {} ({} bytes)", fname, bytes.len());
                    }
                }
                Err(err) => {
                    warn!("Failed to download LINE Data API content for {}: {err:#}", msg.id);
                }
            }
        }
    }

    Ok(WebhookIngestSummary {
        events_received,
        messages_appended,
    })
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
    let bytes = resp.bytes().await?.to_vec();
    Ok((bytes, mime))
}

fn ext_from_mime(mime: Option<&str>, fallback: MessageType) -> &'static str {
    match mime.unwrap_or("") {
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/jpeg" => "jpg",
        "video/mp4" => "mp4",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        _ => match fallback {
            MessageType::Image => "jpg",
            MessageType::Video => "mp4",
            MessageType::Audio => "m4a",
            _ => "bin",
        },
    }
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
        let store = BackupStore::open(
            dir.path().join("backup"),
            dir.path().join("index.db"),
            Edition::Server,
        )
        .unwrap();

        let cfg = BotConfig {
            channel_secret: "sec".into(),
            channel_access_token: None,
        };

        let payload = r#"{
            "destination": "Udeadbeef",
            "events": [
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

        let summary1 = ingest_webhook_payload(&store, &cfg, payload).await.unwrap();
        assert_eq!(summary1.events_received, 2);
        assert_eq!(summary1.messages_appended, 2);

        // Webhook redelivery with identical LINE message IDs must append 0 duplicates
        let summary2 = ingest_webhook_payload(&store, &cfg, payload).await.unwrap();
        assert_eq!(summary2.messages_appended, 0);
        assert_eq!(store.stats().unwrap(), (1, 2));
    }
}
