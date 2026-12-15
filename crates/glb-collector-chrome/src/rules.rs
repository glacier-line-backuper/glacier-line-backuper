use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const BUILTIN_RULES_JSON: &str = include_str!("../../../rules/chrome-ext.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChromeExtRulePack {
    pub rule_version: u32,
    pub target_extension_version: String,
    pub selectors: RuleSelectors,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleSelectors {
    pub login_page: String,
    pub qr_canvas: String,
    pub qr_refresh_button: String,
    pub pin_code: String,
    pub gnb_root: String,
    pub gnb_nav_buttons: String,
    pub friend_item_name: String,
    pub chatlist_scroll: String,
    pub chatlist_item: String,
    pub chatlist_item_button: String,
    pub chatlist_item_title: String,
    pub chatlist_item_preview: String,
    pub chatlist_item_unread: String,
    pub chatlist_item_date: String,
    pub chatroom_root: String,
    pub chatroom_header_title: String,
    pub date_divider: String,
    pub system_message: String,
    pub message_row: String,
    pub sender_name: String,
    pub send_time: String,
    pub text_body: String,
    pub reply_text: String,
    pub image_el: String,
    pub sticker_el: String,
    pub video_wrap: String,
    pub audio_wrap: String,
    pub file_name: String,
}

impl ChromeExtRulePack {
    pub fn builtin() -> Self {
        serde_json::from_str(BUILTIN_RULES_JSON).expect("builtin rules/chrome-ext.json must be valid")
    }

    pub fn load_or_builtin(override_path: Option<&Path>) -> Result<Self> {
        if let Some(p) = override_path
            && p.exists()
        {
            let raw = fs::read_to_string(p)?;
            return Ok(serde_json::from_str(&raw)?);
        }
        Ok(Self::builtin())
    }
}
