use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const BUILTIN_RULES_JSON: &str = include_str!("../../../rules/chrome-ext.json");

fn default_min_app_version() -> String {
    "0.1.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChromeExtRulePack {
    pub rule_version: u32,
    #[serde(default = "default_min_app_version")]
    pub min_app_version: String,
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

/// Compare two `MAJOR.MINOR.PATCH` semver strings (`true` if `current >= required`).
pub fn is_semver_at_least(current: &str, required: &str) -> bool {
    let parse_triple = |s: &str| -> (u32, u32, u32) {
        let clean = s.trim().trim_start_matches('v');
        let mut parts = clean
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<u32>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse_triple(current) >= parse_triple(required)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_rule_pack_parses_and_checks_min_app_version() {
        let r = ChromeExtRulePack::builtin();
        assert!(r.rule_version >= 1);
        assert_eq!(r.min_app_version, "0.1.0");
        assert!(!r.selectors.message_row.is_empty());
        assert!(is_semver_at_least("0.1.0", "0.1.0"));
        assert!(is_semver_at_least("0.2.0", "0.1.5"));
        assert!(!is_semver_at_least("0.1.0", "0.2.0"));
    }
}
