use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::Url;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::Duration;
use tracing::warn;

const BUILTIN_RULES_JSON: &str = include_str!("../../../rules/chrome-ext.json");
/// Hard cap on remote DOM selector rule-pack JSON size (64 KiB) to prevent memory exhaustion.
pub const MAX_RULE_PACK_BYTES: usize = 64 * 1024;
const MAX_SELECTOR_LEN: usize = 512;
const RULE_PACK_SIGNING_DOMAIN: &[u8] = b"GLB-RULEPACK-V1\n";

/// Default pinned Ed25519 public key (32-byte RFC 8410 curve point, Base64) for official Glacier
/// rule-pack releases. Self-hosted deployments can override via `GLB_RULES_PUBLIC_KEY`.
const DEFAULT_RULES_ED25519_PUBKEY_B64: &str = "mBwxRJLzAzFIqcXW32xo+FklawDVflbxmAzZcM3aoas=";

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
    /// Detached/embedded Base64 Ed25519 signature over `canonical_signing_bytes()`.
    /// Required for all downloaded or disk-overridden rule packs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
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

#[derive(Serialize)]
struct CanonicalRulePackPayload<'a> {
    rule_version: u32,
    min_app_version: &'a str,
    target_extension_version: &'a str,
    selectors: &'a RuleSelectors,
}

impl RuleSelectors {
    fn all_fields(&self) -> [(&'static str, &str); 28] {
        [
            ("login_page", &self.login_page),
            ("qr_canvas", &self.qr_canvas),
            ("qr_refresh_button", &self.qr_refresh_button),
            ("pin_code", &self.pin_code),
            ("gnb_root", &self.gnb_root),
            ("gnb_nav_buttons", &self.gnb_nav_buttons),
            ("friend_item_name", &self.friend_item_name),
            ("chatlist_scroll", &self.chatlist_scroll),
            ("chatlist_item", &self.chatlist_item),
            ("chatlist_item_button", &self.chatlist_item_button),
            ("chatlist_item_title", &self.chatlist_item_title),
            ("chatlist_item_preview", &self.chatlist_item_preview),
            ("chatlist_item_unread", &self.chatlist_item_unread),
            ("chatlist_item_date", &self.chatlist_item_date),
            ("chatroom_root", &self.chatroom_root),
            ("chatroom_header_title", &self.chatroom_header_title),
            ("date_divider", &self.date_divider),
            ("system_message", &self.system_message),
            ("message_row", &self.message_row),
            ("sender_name", &self.sender_name),
            ("send_time", &self.send_time),
            ("text_body", &self.text_body),
            ("reply_text", &self.reply_text),
            ("image_el", &self.image_el),
            ("sticker_el", &self.sticker_el),
            ("video_wrap", &self.video_wrap),
            ("audio_wrap", &self.audio_wrap),
            ("file_name", &self.file_name),
        ]
    }
}

pub fn trusted_rules_public_key() -> Result<[u8; 32]> {
    let b64 = std::env::var("GLB_RULES_PUBLIC_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RULES_ED25519_PUBKEY_B64.to_string());
    decode_ed25519_pubkey(&b64)
}

fn decode_ed25519_pubkey(b64: &str) -> Result<[u8; 32]> {
    let raw = BASE64
        .decode(b64.trim())
        .context("規則包 Ed25519 公鑰 Base64 格式無效")?;
    raw.try_into()
        .map_err(|_| anyhow::anyhow!("規則包 Ed25519 公鑰長度必須為 32 bytes"))
}

impl ChromeExtRulePack {
    pub fn builtin() -> Self {
        serde_json::from_str(BUILTIN_RULES_JSON)
            .expect("builtin rules/chrome-ext.json must be valid")
    }

    /// Deterministic byte sequence signed by the Ed25519 rule-pack signature, independent of
    /// whitespace or JSON formatting on disk / HTTP.
    pub fn canonical_signing_bytes(&self) -> Result<Vec<u8>> {
        let payload = CanonicalRulePackPayload {
            rule_version: self.rule_version,
            min_app_version: &self.min_app_version,
            target_extension_version: &self.target_extension_version,
            selectors: &self.selectors,
        };
        let json = serde_json::to_vec(&payload)?;
        let mut out = Vec::with_capacity(RULE_PACK_SIGNING_DOMAIN.len() + json.len());
        out.extend_from_slice(RULE_PACK_SIGNING_DOMAIN);
        out.extend_from_slice(&json);
        Ok(out)
    }

    pub fn verify_signature_with_key(&self, pubkey_32: &[u8; 32]) -> Result<()> {
        let sig_b64 = self
            .signature
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("遠端規則包缺少 Ed25519 數位簽章（signature 欄位）")?;
        let sig_bytes = BASE64
            .decode(sig_b64)
            .context("規則包數位簽章 Base64 解碼失敗")?;
        if sig_bytes.len() != 64 {
            bail!(
                "規則包 Ed25519 數位簽章長度無效（{} bytes）",
                sig_bytes.len()
            );
        }
        let msg = self.canonical_signing_bytes()?;
        UnparsedPublicKey::new(&ED25519, pubkey_32)
            .verify(&msg, &sig_bytes)
            .map_err(|_| {
                anyhow::anyhow!("規則包 Ed25519 數位簽章驗證失敗，拒絕套用可能遭竄改的規則")
            })
    }

    /// Use the previously downloaded signed rule pack, unless it is unsigned, tampered,
    /// unsupported by this binary, or older than the compiled-in builtin rule pack.
    pub fn load_or_builtin(path: &Path) -> Self {
        let pubkey = match trusted_rules_public_key() {
            Ok(pk) => pk,
            Err(err) => {
                warn!("Invalid GLB_RULES_PUBLIC_KEY, falling back to builtin rules: {err:#}");
                return Self::builtin();
            }
        };
        Self::load_or_builtin_with_key(path, &pubkey)
    }

    pub fn load_or_builtin_with_key(path: &Path, pubkey_32: &[u8; 32]) -> Self {
        let builtin = Self::builtin();
        let Ok(raw) = fs::read(path) else {
            return builtin;
        };
        if raw.len() > MAX_RULE_PACK_BYTES {
            warn!("Persisted rule pack exceeds {MAX_RULE_PACK_BYTES} bytes; using builtin");
            return builtin;
        }
        let verified = serde_json::from_slice::<Self>(&raw)
            .context("規則包 JSON 格式無效")
            .and_then(|pack| {
                pack.ensure_supported()?;
                pack.verify_signature_with_key(pubkey_32)?;
                Ok(pack)
            });
        match verified {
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
        let ext_ver = self.target_extension_version.trim();
        if ext_ver.is_empty() || ext_ver.len() > 32 {
            bail!("規則包 target_extension_version 無效");
        }
        for (name, sel) in self.selectors.all_fields() {
            let trimmed = sel.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_SELECTOR_LEN {
                bail!("規則包選擇器欄位 `{name}` 為空或超過長度上限");
            }
        }
        Ok(())
    }

    pub(crate) async fn download(url: &str) -> Result<Self> {
        let pubkey = trusted_rules_public_key()?;
        Self::download_with_key(url, &pubkey).await
    }

    pub(crate) async fn download_with_key(url: &str, pubkey_32: &[u8; 32]) -> Result<Self> {
        let url = parse_rules_url(url)?;
        // A redirect must not lead from HTTPS to a plain-HTTP address (for example an internal one).
        let mut resp = reqwest::Client::builder()
            .https_only(url.scheme() == "https")
            .timeout(Duration::from_secs(15))
            .build()?
            .get(url.clone())
            .send()
            .await
            .with_context(|| format!("無法下載規則包: {url}"))?
            .error_for_status()?;

        if let Some(len) = resp.content_length()
            && len > MAX_RULE_PACK_BYTES as u64
        {
            bail!("遠端規則包大小 ({len} bytes) 超過安全上限 ({MAX_RULE_PACK_BYTES} bytes)");
        }

        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.context("讀取規則包回應失敗")? {
            if body.len() + chunk.len() > MAX_RULE_PACK_BYTES {
                bail!("遠端規則包內容超過 {MAX_RULE_PACK_BYTES} bytes 安全上限，已中止下載");
            }
            body.extend_from_slice(&chunk);
        }

        let pack: Self = serde_json::from_slice(&body).context("規則包 JSON 格式無效")?;
        pack.ensure_supported()?;
        pack.verify_signature_with_key(pubkey_32)?;
        Ok(pack)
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
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sign_pack(pack: &mut ChromeExtRulePack, keypair: &Ed25519KeyPair) {
        let msg = pack.canonical_signing_bytes().unwrap();
        let sig = keypair.sign(&msg);
        pack.signature = Some(BASE64.encode(sig.as_ref()));
    }

    async fn serve_once(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(header.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://127.0.0.1:{}/chrome-ext.json", addr.port())
    }

    #[test]
    fn builtin_rule_pack_parses_and_checks_min_app_version() {
        let r = ChromeExtRulePack::builtin();
        assert!(r.rule_version >= 1);
        assert_eq!(r.min_app_version, "0.1.0");
        assert!(r.ensure_supported().is_ok());
        // Verify that the default pinned Ed25519 public key is a valid curve point and verifies
        // the builtin rule pack's Ed25519 signature end-to-end:
        let default_pk = decode_ed25519_pubkey(DEFAULT_RULES_ED25519_PUBKEY_B64).unwrap();
        r.verify_signature_with_key(&default_pk).unwrap();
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
    fn persisted_rules_require_valid_ed25519_signature_and_no_rollback() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey: [u8; 32] = keypair.public_key().as_ref().try_into().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rules.json");
        let builtin_version = ChromeExtRulePack::builtin().rule_version;

        // 1) Properly signed newer version is accepted:
        let mut pack = ChromeExtRulePack::builtin();
        pack.rule_version = builtin_version + 2;
        sign_pack(&mut pack, &keypair);
        fs::write(&path, serde_json::to_vec_pretty(&pack).unwrap()).unwrap();
        assert_eq!(
            ChromeExtRulePack::load_or_builtin_with_key(&path, &pubkey).rule_version,
            builtin_version + 2
        );

        // 2) Tampering with a single selector invalidates signature -> falls back to builtin:
        let mut tampered = pack.clone();
        tampered.selectors.message_row = "script, [data-evil]".into();
        fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert_eq!(
            ChromeExtRulePack::load_or_builtin_with_key(&path, &pubkey).rule_version,
            builtin_version
        );

        // 3) Unsigned rule pack on disk -> falls back to builtin:
        let mut unsigned = ChromeExtRulePack::builtin();
        unsigned.rule_version = builtin_version + 5;
        unsigned.signature = None;
        fs::write(&path, serde_json::to_vec(&unsigned).unwrap()).unwrap();
        assert_eq!(
            ChromeExtRulePack::load_or_builtin_with_key(&path, &pubkey).rule_version,
            builtin_version
        );

        // 4) Signed older version (< builtin) -> falls back to builtin:
        let mut older = ChromeExtRulePack::builtin();
        older.rule_version = builtin_version.saturating_sub(1);
        sign_pack(&mut older, &keypair);
        fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(
            ChromeExtRulePack::load_or_builtin_with_key(&path, &pubkey).rule_version,
            builtin_version
        );
    }

    #[tokio::test]
    async fn download_verifies_ed25519_signature_and_enforces_size_limit() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pubkey: [u8; 32] = keypair.public_key().as_ref().try_into().unwrap();

        // 1) Valid signed download succeeds:
        let mut valid = ChromeExtRulePack::builtin();
        valid.rule_version += 1;
        sign_pack(&mut valid, &keypair);
        let url_ok = serve_once(serde_json::to_vec_pretty(&valid).unwrap()).await;
        let fetched = ChromeExtRulePack::download_with_key(&url_ok, &pubkey)
            .await
            .unwrap();
        assert_eq!(fetched.rule_version, valid.rule_version);

        // 2) Unsigned download is rejected:
        let mut unsigned = valid.clone();
        unsigned.signature = None;
        let url_unsigned = serve_once(serde_json::to_vec(&unsigned).unwrap()).await;
        assert!(
            ChromeExtRulePack::download_with_key(&url_unsigned, &pubkey)
                .await
                .is_err()
        );

        // 3) Tampered selector after signing is rejected:
        let mut tampered = valid.clone();
        tampered.selectors.text_body = ".tampered".into();
        let url_tampered = serve_once(serde_json::to_vec(&tampered).unwrap()).await;
        assert!(
            ChromeExtRulePack::download_with_key(&url_tampered, &pubkey)
                .await
                .is_err()
        );

        // 4) Oversized body (> 64 KiB) is aborted before parsing:
        let url_huge = serve_once(vec![b' '; MAX_RULE_PACK_BYTES + 1024]).await;
        assert!(
            ChromeExtRulePack::download_with_key(&url_huge, &pubkey)
                .await
                .is_err()
        );
    }
}
