//! Server Edition remote alert notifier (Telegram Bot API + generic JSON Webhook).
//! Fires only when user action is required (LINE session expired or collector error).

use glb_collector_chrome::CollectorManager;
use glb_model::CollectorPhase;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

#[derive(Clone, Default)]
pub struct AlertConfig {
    pub webhook_url: Option<String>,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
}

impl AlertConfig {
    pub fn from_env() -> Self {
        Self {
            webhook_url: env_non_empty("GLB_WEBHOOK_URL"),
            telegram_bot_token: env_non_empty("GLB_TELEGRAM_BOT_TOKEN"),
            telegram_chat_id: env_non_empty("GLB_TELEGRAM_CHAT_ID"),
        }
    }

    pub fn is_configured(&self) -> bool {
        self.webhook_url.is_some()
            || (self.telegram_bot_token.is_some() && self.telegram_chat_id.is_some())
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn spawn_alert_observer(collector: Arc<CollectorManager>, cfg: AlertConfig) {
    if !cfg.is_configured() {
        return;
    }
    info!("Server remote alert notifier enabled");

    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();

        let mut prev_phase = CollectorPhase::Stopped;
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            let st = collector.status();
            if st.phase == prev_phase {
                continue;
            }
            prev_phase = st.phase;

            let alert = match st.phase {
                CollectorPhase::SessionExpired => Some((
                    "session_expired",
                    "Glacier LINE Backuper：需要重新登入",
                    "LINE 工作階段已登出，請開啟網頁管理端重新掃碼登入以繼續自動備份。".to_string(),
                )),
                CollectorPhase::Error => Some((
                    "collector_error",
                    "Glacier LINE Backuper：備份異常",
                    st.error_message
                        .unwrap_or_else(|| "背景採集器發生未知錯誤".to_string()),
                )),
                _ => None,
            };

            if let Some((event, title, message)) = alert {
                send_alerts(&client, &cfg, event, title, &message).await;
            }
        }
    });
}

async fn send_alerts(
    client: &reqwest::Client,
    cfg: &AlertConfig,
    event: &str,
    title: &str,
    message: &str,
) {
    if let Some(ref url) = cfg.webhook_url {
        let payload = serde_json::json!({
            "event": event,
            "title": title,
            "message": message,
            "content": format!("**{title}**\n{message}"),
            "text": format!("{title}\n{message}"),
        });
        if let Err(err) = post_json(client, url, &payload).await {
            // The URL may contain a secret.
            warn!("Webhook alert delivery failed: {}", err.without_url());
        }
    }

    if let (Some(token), Some(chat_id)) = (&cfg.telegram_bot_token, &cfg.telegram_chat_id) {
        let tg_url = format!("https://api.telegram.org/bot{token}/sendMessage");
        let payload = serde_json::json!({
            "chat_id": chat_id,
            "text": format!("{title}\n\n{message}"),
        });
        if let Err(err) = post_json(client, &tg_url, &payload).await {
            warn!("Telegram alert delivery failed: {}", err.without_url());
        }
    }
}

async fn post_json(
    client: &reqwest::Client,
    url: &str,
    payload: &serde_json::Value,
) -> reqwest::Result<()> {
    client
        .post(url)
        .json(payload)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
