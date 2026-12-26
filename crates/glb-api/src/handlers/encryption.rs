//! At-rest AES-256-GCM vault encryption lifecycle (`status`, `unlock`, `enable`, `disable`).

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::State;
use glb_model::{CollectorPhase, EncryptionStatus};
use serde::Deserialize;

pub(crate) async fn status(State(state): State<AppState>) -> Json<EncryptionStatus> {
    Json(state.store().encryption_status())
}

#[derive(Deserialize)]
pub(crate) struct PasswordRequest {
    password: String,
}

pub(crate) async fn unlock(
    State(state): State<AppState>,
    Json(req): Json<PasswordRequest>,
) -> Result<Json<EncryptionStatus>, ApiError> {
    let pw = req.password;
    let status = state
        .with_vault_password_throttle(async {
            state
                .with_store(move |store| {
                    store.unlock_encryption(&pw)?;
                    Ok(store.encryption_status())
                })
                .await
                .map_err(ApiError::into_bad_request)
        })
        .await?;
    state.collector().on_vault_unlocked();
    Ok(Json(status))
}

pub(crate) async fn enable(
    State(state): State<AppState>,
    Json(req): Json<PasswordRequest>,
) -> Result<Json<EncryptionStatus>, ApiError> {
    if state.collector().status().phase == CollectorPhase::Syncing {
        return Err(ApiError::bad_request(
            "正在執行自動備份中，請待備份完成後再轉換為加密資料庫",
        ));
    }
    let pw = req.password;
    let status = state
        .with_store(move |store| {
            store.enable_encryption(&pw)?;
            Ok(store.encryption_status())
        })
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(status))
}

pub(crate) async fn disable(
    State(state): State<AppState>,
    Json(req): Json<PasswordRequest>,
) -> Result<Json<EncryptionStatus>, ApiError> {
    if state.collector().status().phase == CollectorPhase::Syncing {
        return Err(ApiError::bad_request(
            "正在執行自動備份中，請待備份完成後再解除資料庫加密",
        ));
    }
    let pw = req.password;
    let status = state
        .with_store(move |store| {
            store.disable_encryption(&pw)?;
            Ok(store.encryption_status())
        })
        .await
        .map_err(ApiError::into_bad_request)?;
    Ok(Json(status))
}
