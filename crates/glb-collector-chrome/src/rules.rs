use anyhow::{Context, Result, bail};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::Duration;
use tracing::warn;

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
        serde_json::from_str(BUILTIN_RULES_JSON)
            .expect("builtin rules/chrome-ext.json must be valid")
    }

    /// Use the previously downloaded rule pack, unless it is unusable or this version of the app
    /// ships a newer one.
    pub fn load_or_builtin(path: &Path) -> Self {
        let builtin = Self::builtin();
        let Ok(raw) = fs::read(path) else {
            return builtin;
        };
        let downloaded = serde_json::from_slice::<Self>(&raw)
            .context("規則包 JSON 格式無效")
            .and_then(|pack| pack.ensure_supported().map(|()| pack));
        match downloaded {
            Ok(pack) if pack.rule_version >= builtin.rule_version => pack,
            Ok(_) => builtin,
            Err(err) => {
                warn!("Using builtin rule pack: {err:#}");
                builtin
            }
        }
    }

    pub(crate) fn ensure_supported(&self) -> Result<()> {
        let app_version = env!("CARGO_PKG_VERSION");
        if !is_semver_at_least(app_version, &self.min_app_version) {
            bail!(
                "此規則包需要 Glacier v{} 以上版本（目前為 v{app_version}），請先更新主程式",
                self.min_app_version
            );
        }
        Ok(())
    }

    pub(crate) async fn download(url: &str) -> Result<Self> {
        let url = parse_rules_url(url)?;
        let body = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?
            .get(url.clone())
            .send()
            .await
            .with_context(|| format!("無法下載規則包: {url}"))?
            .error_for_status()?
            .bytes()
            .await?;
        serde_json::from_slice(&body).context("規則包 JSON 格式無效")
    }
}

/// Rule packs steer the logged-in LINE page, so only accept them over HTTPS or from this machine.
fn parse_rules_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw.trim()).context("規則包網址格式無效")?;
    let is_local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    if url.scheme() == "https" || (url.scheme() == "http" && is_local) {
        Ok(url)
    } else {
        bail!("規則包網址必須使用 HTTPS")
    }
}

/// Compare two `MAJOR.MINOR.PATCH` semver strings (`true` if `current >= required`).
fn is_semver_at_least(current: &str, required: &str) -> bool {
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

    #[test]
    fn rejects_insecure_rule_urls() {
        assert!(parse_rules_url("https://example.com/rules.json").is_ok());
        assert!(parse_rules_url("http://localhost:8000/rules.json").is_ok());
        assert!(parse_rules_url("http://example.com/rules.json").is_err());
        assert!(parse_rules_url("http://localhost.evil.example/rules.json").is_err());
    }

    #[test]
    fn newer_builtin_rules_replace_an_old_download() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rules.json");
        let mut pack = ChromeExtRulePack::builtin();
        let builtin_version = pack.rule_version;
        for (version, expected) in [
            (builtin_version + 1, builtin_version + 1),
            (builtin_version - 1, builtin_version),
        ] {
            pack.rule_version = version;
            fs::write(&path, serde_json::to_vec(&pack).unwrap()).unwrap();
            assert_eq!(
                ChromeExtRulePack::load_or_builtin(&path).rule_version,
                expected
            );
        }
        fs::write(&path, "{ broken").unwrap();
        assert_eq!(
            ChromeExtRulePack::load_or_builtin(&path).rule_version,
            builtin_version
        );
    }
}
