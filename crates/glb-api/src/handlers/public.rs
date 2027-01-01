//! Endpoints outside the session-token routes: LINE webhook and Prometheus metrics.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use glb_collector_bot::{
    BotConfig, WebhookIngestSummary, ingest_webhook_payload, verify_line_signature,
};
use glb_model::CollectorPhase;

pub(crate) async fn line_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Result<Json<WebhookIngestSummary>, ApiError> {
    let cfg = BotConfig::from_env().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "尚未設定 GLB_LINE_CHANNEL_SECRET 環境變數",
        )
    })?;
    let signature = headers
        .get("x-line-signature")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("缺少 X-Line-Signature 標頭"))?;
    if !verify_line_signature(&cfg.channel_secret, &raw_body, signature) {
        return Err(ApiError::unauthorized(
            "X-Line-Signature HMAC-SHA256 驗證失敗",
        ));
    }
    Ok(Json(
        ingest_webhook_payload(state.store(), &cfg, &raw_body).await?,
    ))
}

pub(crate) async fn prometheus_metrics(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, ApiError> {
    let (chats, messages) = state
        .with_store(|store| {
            if store.is_locked() {
                Ok((0, 0))
            } else {
                store.stats()
            }
        })
        .await?;
    let st = state.collector().status();
    let up = matches!(st.phase, CollectorPhase::LoggedIn | CollectorPhase::Syncing);
    // Whichever source was read last.
    let last_sync = st
        .last_sync
        .map(|s| s.finished_at)
        .max(state.line_app.snapshot().last_success)
        .map_or(0, |at| at.timestamp());

    let gauges = [
        (
            "glb_chats_total",
            "Total number of backed-up LINE chats.",
            chats as i64,
        ),
        (
            "glb_messages_total",
            "Total number of backed-up LINE messages.",
            messages as i64,
        ),
        (
            "glb_collector_up",
            "1 if background Chrome Extension collector is authenticated, 0 otherwise.",
            i64::from(up),
        ),
        (
            "glb_last_sync_timestamp_seconds",
            "Unix epoch timestamp of the last completed backup, from the Chrome extension or the LINE app.",
            last_sync,
        ),
        (
            "glb_backup_gaps_total",
            "Number of detected session-logout backup gaps.",
            st.gaps.len() as i64,
        ),
    ];
    let body: String = gauges
        .iter()
        .map(|(name, help, value)| {
            format!("# HELP {name} {help}\n# TYPE {name} gauge\n{name} {value}\n")
        })
        .collect();
    let content_type = "text/plain; version=0.0.4; charset=utf-8";
    Ok(([(header::CONTENT_TYPE, content_type)], body))
}
