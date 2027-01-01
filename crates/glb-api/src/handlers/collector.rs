//! Control of the LINE Chrome extension collector.

use super::{line_app, non_blank};
use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Query, State};
use chrono::Local;
use glb_collector_chrome::ChromeExtRulePack;
use glb_model::{
    BackupSource, CollectorConfig, CollectorPhase, CollectorStatus, PauseMode, RemoteChatEntry,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(crate) async fn status(State(state): State<AppState>) -> Json<CollectorStatus> {
    Json(state.collector().status())
}

pub(crate) async fn login(State(state): State<AppState>) -> Json<CollectorStatus> {
    let collector = state.collector();
    collector.start_login_flow();
    Json(collector.status())
}

pub(crate) async fn logout(
    State(state): State<AppState>,
) -> Result<Json<CollectorStatus>, ApiError> {
    let collector = state.collector();
    collector.logout_and_stop().await?;
    Ok(Json(collector.status()))
}

#[derive(Deserialize)]
pub(crate) struct RemoteChatsQuery {
    #[serde(default)]
    refresh: bool,
}

pub(crate) async fn chats(
    State(state): State<AppState>,
    Query(q): Query<RemoteChatsQuery>,
) -> Result<Json<Vec<RemoteChatEntry>>, ApiError> {
    let collector = state.collector();
    let listed = collector.list_remote_chats(q.refresh).await?;
    let config = collector.status().config;
    if !config.uses(BackupSource::LineApp) {
        return Ok(Json(listed));
    }
    Ok(Json(
        line_app::with_known_chats(&state, &config, listed).await?,
    ))
}

pub(crate) async fn save_config(
    State(state): State<AppState>,
    Json(cfg): Json<CollectorConfig>,
) -> Result<Json<CollectorConfig>, ApiError> {
    Ok(Json(state.collector().update_config(cfg)?))
}

#[derive(Deserialize)]
pub(crate) struct PauseRequest {
    mode: PauseMode,
}

pub(crate) async fn pause(
    State(state): State<AppState>,
    Json(req): Json<PauseRequest>,
) -> Result<Json<CollectorStatus>, ApiError> {
    let collector = state.collector();
    collector.set_paused_until(req.mode.until(Local::now()))?;
    Ok(Json(collector.status()))
}

/// Start a backup in the background; progress is visible in the status.
pub(crate) async fn sync(State(state): State<AppState>) -> Result<Json<CollectorStatus>, ApiError> {
    let collector_mgr = state.collector();
    let status = collector_mgr.status();
    match status.phase {
        CollectorPhase::Syncing => {}
        CollectorPhase::LoggedIn => {
            if status.config.includes_no_chat() {
                return Err(ApiError::bad_request(line_app::NOTHING_CHOSEN));
            }
            let collector = Arc::clone(&collector_mgr);
            tokio::spawn(async move {
                if let Err(err) = collector.run_sync_now().await {
                    tracing::warn!("Manual collector sync failed: {err:#}");
                }
            });
        }
        _ => {
            return Err(ApiError::bad_request("請先掃碼登入 LINE 才能執行自動備份"));
        }
    }
    Ok(Json(collector_mgr.status()))
}

#[derive(Serialize)]
pub(crate) struct RulePackMeta {
    rule_version: u32,
    min_app_version: String,
    target_extension_version: String,
}

impl From<ChromeExtRulePack> for RulePackMeta {
    fn from(pack: ChromeExtRulePack) -> Self {
        Self {
            rule_version: pack.rule_version,
            min_app_version: pack.min_app_version,
            target_extension_version: pack.target_extension_version,
        }
    }
}

pub(crate) async fn rules(State(state): State<AppState>) -> Json<RulePackMeta> {
    Json(state.collector().current_rules().into())
}

#[derive(Deserialize)]
pub(crate) struct UpdateRulesRequest {
    url: Option<String>,
}

pub(crate) async fn update_rules(
    State(state): State<AppState>,
    Json(req): Json<UpdateRulesRequest>,
) -> Result<Json<RulePackMeta>, ApiError> {
    let url = non_blank(req.url)
        .or_else(|| std::env::var("GLB_RULES_URL").ok())
        .ok_or_else(|| {
            ApiError::bad_request(
                "尚未設定規則包更新網址（請於表單輸入或設定環境變數 GLB_RULES_URL）",
            )
        })?;
    let updated = state
        .collector()
        .update_rules_from_url(&url)
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(updated.into()))
}

#[derive(Deserialize)]
pub(crate) struct RetryHistoryGapRequest {
    chat_id: String,
}

#[derive(Serialize)]
pub(crate) struct RetryHistoryGapResponse {
    bridged: bool,
    backfilled_count: usize,
    status: CollectorStatus,
}

pub(crate) async fn retry_history_gap(
    State(state): State<AppState>,
    Json(req): Json<RetryHistoryGapRequest>,
) -> Result<Json<RetryHistoryGapResponse>, ApiError> {
    let chat_id = req.chat_id.trim().to_string();
    if chat_id.is_empty() {
        return Err(ApiError::bad_request("缺少 chat_id"));
    }
    // Run inside a detached task so if the browser refreshes or disconnects mid-retry, Chrome still
    // parks safely at `about:blank` and `SyncPhaseGuard` restores `CollectorPhase::LoggedIn`.
    let collector_mgr = state.collector();
    let collector = Arc::clone(&collector_mgr);
    let (bridged, backfilled_count) =
        tokio::spawn(async move { collector.retry_history_gap(&chat_id).await })
            .await
            .map_err(anyhow::Error::from)?
            .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(RetryHistoryGapResponse {
        bridged,
        backfilled_count,
        status: collector_mgr.status(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct DismissHistoryGapRequest {
    chat_id: String,
    after_timestamp: Option<chrono::DateTime<chrono::FixedOffset>>,
}

pub(crate) async fn dismiss_history_gap(
    State(state): State<AppState>,
    Json(req): Json<DismissHistoryGapRequest>,
) -> Result<Json<CollectorStatus>, ApiError> {
    let chat_id = req.chat_id.trim();
    if chat_id.is_empty() {
        return Err(ApiError::bad_request("缺少 chat_id"));
    }
    let collector = state.collector();
    collector.dismiss_history_gap(chat_id, req.after_timestamp);
    Ok(Json(collector.status()))
}
