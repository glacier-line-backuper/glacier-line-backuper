//! The app for phones: its own reader reads LINE on the same device and leaves each chat as a file
//! in a folder of the app. Here they are taken into the backup, as chats of the reader that runs
//! on a computer are.

use super::line_app::Event;
use super::transcripts::{Folders, take_in};
use crate::{ApiError, AppState};
use axum::Json;
use axum::extract::State;
use glb_model::LineAppDevice;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(crate) struct Left {
    /// The name of the file in the folder of the app.
    file: String,
    /// How many minutes the clock of the phone is ahead of world time.
    #[serde(default)]
    utc_offset: Option<i32>,
}

#[derive(Serialize)]
pub(crate) struct TakenIn {
    messages: usize,
    files: usize,
    left_out: usize,
    /// The chat was read back to where it was read before, and none of that is in the backup:
    /// it has to be read as a whole.
    not_met: bool,
    chat_id: Option<String>,
}

pub(crate) async fn take(
    State(state): State<AppState>,
    Json(left): Json<Left>,
) -> Result<Json<TakenIn>, ApiError> {
    let Some(inbox) = state.phone_inbox.clone() else {
        return Err(ApiError::bad_request("只有手機 App 可以使用"));
    };
    let own_name = super::non_blank(state.collector().status().config.self_display_name);
    let event = Event::transcript(left.file, left.utc_offset);
    let folders = Folders {
        device: LineAppDevice::Android,
        out: &inbox,
        kept: None,
    };
    let taken = take_in(&state, folders, &event, own_name.as_deref(), &mut None).await?;
    Ok(Json(TakenIn {
        messages: taken.messages,
        files: taken.files,
        left_out: taken.left_out,
        not_met: taken.not_met,
        chat_id: taken.chat_id,
    }))
}
