//! Resident Background Collector Manager (`CollectorManager`) for M2 Auto-Backup.
//!
//! Coordinates:
//! - Provisioning Chrome for Testing + unpacked LINE extension
//! - Headless (`--headless=new`) browser lifecycle + `about:blank` idle tab parking
//! - In-app QR Code & PIN verification polling
//! - Remote chat list discovery and user selection filtering
//! - Incremental DOM message + decrypted image capture into `BackupStore`
//! - Periodic background scheduler

use crate::provision::{ensure_chrome_for_testing, ensure_line_extension};
use crate::rules::{ChromeExtRulePack, is_semver_at_least};
use crate::session::{LaunchOptions, LineBrowserSession, WindowMode};
use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chromiumoxide::page::Page;
use glb_collector_txt::{derive_txt_chat_id, derive_txt_sender_id};
use glb_model::{
    BackupGap, ChatInfo, CollectorConfig, CollectorPhase, CollectorStatus, FORMAT_VERSION,
    MessageRecord, MessageSource, MessageType, RemoteChatEntry, Sender, SyncSummary,
    TimestampPrecision,
};
use glb_store::BackupStore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ChatListSnapshot {
    preview: String,
    date_label: String,
}

struct SharedState {
    phase: CollectorPhase,
    qr_data_url: Option<String>,
    pin_code: Option<String>,
    account_name: Option<String>,
    current_sync_chat: Option<String>,
    last_sync: Option<SyncSummary>,
    error_message: Option<String>,
    gaps: Vec<BackupGap>,
    config: CollectorConfig,
    cached_remote_chats: Vec<RawRemoteChat>,
    chat_snapshots: BTreeMap<String, ChatListSnapshot>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawRemoteChat {
    title: String,
    preview: String,
    date_label: String,
    unread_count: u32,
}

#[derive(Debug, Deserialize)]
struct LoginProbeResult {
    kind: String, // "logged_in" | "pin" | "qr" | "loading"
    qr_data_url: Option<String>,
    pin_code: Option<String>,
    refreshed_qr: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ExtractedDomRoom {
    title: String,
    items: Vec<ExtractedDomItem>,
}

#[derive(Debug, Deserialize)]
struct ExtractedDomItem {
    item_kind: String, // "date" | "system" | "message"
    date_text: Option<String>,
    is_self: Option<bool>,
    sender: Option<String>,
    sender_mid: Option<String>,
    server_id: Option<String>,
    created_time_ms: Option<i64>,
    reply_quote: Option<String>,
    time_text: Option<String>,
    msg_type: Option<String>,
    text: Option<String>,
    image_data_url: Option<String>,
}

pub struct CollectorManager {
    collector_dir: PathBuf,
    config_path: PathBuf,
    cookies_path: PathBuf,
    gaps_path: PathBuf,
    snapshots_path: PathBuf,
    rules_path: PathBuf,
    rules: Arc<RwLock<ChromeExtRulePack>>,
    store: Arc<BackupStore>,
    state: Arc<RwLock<SharedState>>,
    session: Arc<AsyncMutex<Option<LineBrowserSession>>>,
    op_lock: Arc<AsyncMutex<()>>,
}

impl CollectorManager {
    pub fn new(collector_dir: PathBuf, store: Arc<BackupStore>) -> Arc<Self> {
        let _ = fs::create_dir_all(&collector_dir);
        let config_path = collector_dir.join("collector_config.json");
        let cookies_path = collector_dir.join("session_cookies.json");
        let gaps_path = collector_dir.join("gaps.json");
        let snapshots_path = collector_dir.join("chat_snapshots.json");
        let config = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<CollectorConfig>(&s).ok())
            .unwrap_or_default();
        let gaps = fs::read_to_string(&gaps_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<BackupGap>>(&s).ok())
            .unwrap_or_default();
        let chat_snapshots = fs::read_to_string(&snapshots_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, ChatListSnapshot>>(&s).ok())
            .unwrap_or_default();

        let rules_path = collector_dir.join("chrome-ext.json");
        let rules = ChromeExtRulePack::load_or_builtin(Some(&rules_path))
            .unwrap_or_else(|_| ChromeExtRulePack::builtin());

        let has_saved_session = cookies_path.exists()
            || collector_dir
                .join("profile")
                .join("DevToolsActivePort")
                .exists();

        let mgr = Arc::new(Self {
            collector_dir,
            config_path,
            cookies_path,
            gaps_path,
            snapshots_path,
            rules_path,
            rules: Arc::new(RwLock::new(rules)),
            store,
            state: Arc::new(RwLock::new(SharedState {
                phase: if has_saved_session {
                    CollectorPhase::Provisioning
                } else {
                    CollectorPhase::Stopped
                },
                qr_data_url: None,
                pin_code: None,
                account_name: None,
                current_sync_chat: None,
                last_sync: None,
                error_message: None,
                gaps,
                config,
                cached_remote_chats: Vec::new(),
                chat_snapshots,
            })),
            session: Arc::new(AsyncMutex::new(None)),
            op_lock: Arc::new(AsyncMutex::new(())),
        });

        if has_saved_session {
            Self::spawn_auto_resume(Arc::clone(&mgr));
        }
        Self::spawn_scheduler(Arc::clone(&mgr));
        mgr
    }

    fn spawn_auto_resume(mgr: Arc<Self>) {
        tokio::spawn(async move {
            info!("Attempting automatic LINE session resume on startup...");
            if let Err(err) = mgr.try_resume_worker().await {
                warn!("Auto-resume on startup did not find an active session: {err:#}");
                let mut st = mgr.state.write().unwrap();
                if st.phase == CollectorPhase::Provisioning {
                    st.phase = CollectorPhase::Stopped;
                }
            }
        });
    }

    async fn try_resume_worker(&self) -> Result<()> {
        let _guard = self.op_lock.lock().await;
        let runtime_dir = self.collector_dir.join("runtime");
        let profile_dir = self.collector_dir.join("profile");

        let chrome_bin = ensure_chrome_for_testing(&runtime_dir).await?;
        let ext_dir = ensure_line_extension(&runtime_dir, false).await?;

        {
            let mut sess_guard = self.session.lock().await;
            if sess_guard.is_none() {
                let launched = LineBrowserSession::launch(LaunchOptions {
                    chrome_executable: chrome_bin,
                    extension_dir: ext_dir,
                    user_data_dir: profile_dir,
                    window_mode: WindowMode::HeadlessNew,
                })
                .await?;
                if let Err(e) = launched.restore_cookies(&self.cookies_path).await {
                    warn!("Failed to restore saved cookies: {e:#}");
                }
                *sess_guard = Some(launched);
            }
        }

        let sess_guard = self.session.lock().await;
        let sess = sess_guard.as_ref().context("Browser session missing")?;
        let page = sess.open_line_page().await?;

        if self.check_logged_in(&page).await? {
            info!("LINE session auto-resumed without QR scan!");
            let _ = sess.save_cookies(&self.cookies_path).await;
            let profile_name = self.detect_own_profile_name(&page).await.ok().flatten();
            self.switch_to_chats_tab(&page).await?;
            let chats = self.scrape_chat_list(&page).await.unwrap_or_default();
            let _ = sess.park_idle().await;

            let mut st = self.state.write().unwrap();
            st.phase = CollectorPhase::LoggedIn;
            if let Some(name) = profile_name {
                st.account_name = Some(name);
            }
            st.cached_remote_chats = chats;
        } else {
            info!("Saved LINE session is no longer authenticated on server");
            let _ = fs::remove_file(&self.cookies_path);
            let _ = sess.park_idle().await;
            let mut st = self.state.write().unwrap();
            st.phase = CollectorPhase::Stopped;
        }
        Ok(())
    }

    fn spawn_scheduler(mgr: Arc<Self>) {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            let mut last_wall = Local::now();
            loop {
                tick.tick().await;
                let now_wall = Local::now();
                let wall_jump_secs = (now_wall - last_wall).num_seconds();
                last_wall = now_wall;

                // Cross-platform sleep/wake detection: if wall-clock jumped >= 120s between
                // 30s ticks, the host likely woke from sleep. Wait briefly for Wi-Fi to reconnect.
                let woke_from_sleep = wall_jump_secs >= 120;
                if woke_from_sleep {
                    info!("System wake detected (wall-clock jump={}s); waiting 10s for network...", wall_jump_secs);
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }

                let (should_run, interval_mins, last_finished) = {
                    let mut st = mgr.state.write().unwrap();
                    let now_fixed = Local::now().fixed_offset();
                    let is_paused = if let Some(until) = st.config.paused_until {
                        if now_fixed < until {
                            true
                        } else {
                            st.config.paused_until = None;
                            let _ = fs::write(
                                &mgr.config_path,
                                serde_json::to_string_pretty(&st.config).unwrap_or_default(),
                            );
                            false
                        }
                    } else {
                        false
                    };
                    let ok = st.phase == CollectorPhase::LoggedIn
                        && st.config.schedule_enabled
                        && !is_paused;
                    (
                        ok,
                        st.config.interval_minutes.max(5),
                        st.last_sync.as_ref().map(|s| s.finished_at),
                    )
                };

                if !should_run {
                    continue;
                }

                // Randomized ±15% scheduler jitter so background sync cadence looks natural
                let jitter_pct: i64 =
                    ((Utc::now().timestamp_subsec_nanos() % 31) as i64) - 15; // -15% .. +15%
                let target_secs =
                    (i64::from(interval_mins) * 60 * (100 + jitter_pct)) / 100;

                let due = if woke_from_sleep && last_finished.is_some() {
                    true
                } else {
                    match last_finished {
                        None => false, // First sync is triggered explicitly by user
                        Some(last_ts) => {
                            let elapsed = Local::now().fixed_offset() - last_ts;
                            elapsed.num_seconds() >= target_secs
                        }
                    }
                };

                if due {
                    info!(
                        "Scheduled incremental LINE backup triggered (wake={}, interval={}m, jitter={}%)",
                        woke_from_sleep, interval_mins, jitter_pct
                    );
                    if let Err(err) = mgr.run_sync_with_mode(true).await {
                        warn!("Scheduled sync error: {err:#}");
                    }
                }
            }
        });
    }

    pub fn status(&self) -> CollectorStatus {
        let st = self.state.read().unwrap();
        CollectorStatus {
            phase: st.phase,
            qr_data_url: st.qr_data_url.clone(),
            pin_code: st.pin_code.clone(),
            account_name: st.account_name.clone(),
            current_sync_chat: st.current_sync_chat.clone(),
            last_sync: st.last_sync.clone(),
            error_message: st.error_message.clone(),
            gaps: st.gaps.clone(),
            config: st.config.clone(),
        }
    }

    /// Set or clear temporary backup pause (`paused_until`).
    pub fn set_paused_until(
        &self,
        until: Option<chrono::DateTime<FixedOffset>>,
    ) -> Result<CollectorConfig> {
        let mut cfg = self.state.read().unwrap().config.clone();
        cfg.paused_until = until;
        self.update_config(cfg)
    }

    pub fn current_rules(&self) -> ChromeExtRulePack {
        self.rules.read().unwrap().clone()
    }

    fn selectors_json(&self) -> Result<String> {
        let guard = self.rules.read().unwrap();
        Ok(serde_json::to_string(&guard.selectors)?)
    }

    /// Fetch, validate, persist, and hot-reload a newer DOM selector rule pack from an HTTPS URL.
    pub async fn update_rules_from_url(&self, url: &str) -> Result<ChromeExtRulePack> {
        let trimmed = url.trim();
        let allowed_scheme = trimmed.starts_with("https://")
            || trimmed.starts_with("http://127.0.0.1")
            || trimmed.starts_with("http://localhost");
        if !allowed_scheme {
            anyhow::bail!("規則包網址必須使用 HTTPS");
        }

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?;
        let body = client
            .get(trimmed)
            .send()
            .await
            .with_context(|| format!("無法下載規則包: {trimmed}"))?
            .error_for_status()?
            .text()
            .await?;

        let parsed: ChromeExtRulePack =
            serde_json::from_str(&body).context("規則包 JSON 格式無效")?;

        let cur_ver = self.rules.read().unwrap().rule_version;
        if parsed.rule_version < cur_ver {
            anyhow::bail!(
                "遠端規則包版本 (v{}) 舊於目前版本 (v{})，已略過",
                parsed.rule_version,
                cur_ver
            );
        }
        let app_ver = env!("CARGO_PKG_VERSION");
        if !is_semver_at_least(app_ver, &parsed.min_app_version) {
            anyhow::bail!(
                "此規則包需要 Glacier v{} 以上版本（目前為 v{}），請先更新主程式",
                parsed.min_app_version,
                app_ver
            );
        }

        let tmp_path = self.rules_path.with_extension("json.tmp");
        fs::write(&tmp_path, serde_json::to_string_pretty(&parsed)?)?;
        fs::rename(&tmp_path, &self.rules_path)?;

        *self.rules.write().unwrap() = parsed.clone();
        info!(
            "Hot-reloaded DOM rule pack v{} (target LINE ext {})",
            parsed.rule_version, parsed.target_extension_version
        );
        Ok(parsed)
    }

    pub fn update_config(&self, next_cfg: CollectorConfig) -> Result<CollectorConfig> {
        fs::write(&self.config_path, serde_json::to_string_pretty(&next_cfg)?)?;
        let mut st = self.state.write().unwrap();
        st.config = next_cfg.clone();
        Ok(next_cfg)
    }

    /// Return cached or live remote chat list decorated with user's `selected` state.
    pub async fn list_remote_chats(&self, refresh: bool) -> Result<Vec<RemoteChatEntry>> {
        if refresh {
            let _guard = self.op_lock.lock().await;
            let sess_guard = self.session.lock().await;
            if let Some(sess) = sess_guard.as_ref() {
                let page = sess.open_line_page().await?;
                if self.check_logged_in(&page).await? {
                    self.switch_to_chats_tab(&page).await?;
                    let raw = self.scrape_chat_list(&page).await?;
                    {
                        let mut st = self.state.write().unwrap();
                        st.cached_remote_chats = raw;
                    }
                    let _ = sess.park_idle().await;
                } else {
                    self.mark_session_expired();
                    drop(sess_guard);
                }
            }
        }

        let st = self.state.read().unwrap();
        Ok(st
            .cached_remote_chats
            .iter()
            .map(|c| RemoteChatEntry {
                title: c.title.clone(),
                preview: c.preview.clone(),
                date_label: c.date_label.clone(),
                unread_count: c.unread_count,
                selected: is_chat_selected(&st.config, &c.title),
            })
            .collect())
    }

    /// Start background provisioning + headless Chromium + QR login polling.
    pub fn start_login_flow(self: &Arc<Self>) {
        {
            let mut st = self.state.write().unwrap();
            if matches!(
                st.phase,
                CollectorPhase::Provisioning
                    | CollectorPhase::WaitingForQr
                    | CollectorPhase::WaitingForPin
                    | CollectorPhase::Syncing
            ) {
                return;
            }
            st.phase = CollectorPhase::Provisioning;
            st.error_message = None;
            st.qr_data_url = None;
            st.pin_code = None;
        }

        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(err) = mgr.login_worker().await {
                warn!("Login flow failed: {err:#}");
                let mut st = mgr.state.write().unwrap();
                st.phase = CollectorPhase::Error;
                st.error_message = Some(format!("{err:#}"));
            }
        });
    }

    async fn login_worker(&self) -> Result<()> {
        let _guard = self.op_lock.lock().await;
        let runtime_dir = self.collector_dir.join("runtime");
        let profile_dir = self.collector_dir.join("profile");

        let chrome_bin = ensure_chrome_for_testing(&runtime_dir).await?;
        let ext_dir = ensure_line_extension(&runtime_dir, false).await?;

        {
            let mut sess_guard = self.session.lock().await;
            if sess_guard.is_none() {
                let launched = LineBrowserSession::launch(LaunchOptions {
                    chrome_executable: chrome_bin,
                    extension_dir: ext_dir,
                    user_data_dir: profile_dir,
                    window_mode: WindowMode::HeadlessNew,
                })
                .await?;
                let _ = launched.restore_cookies(&self.cookies_path).await;
                *sess_guard = Some(launched);
            }
        }

        let sess_guard = self.session.lock().await;
        let sess = sess_guard.as_ref().context("Browser session missing")?;
        let page = sess.open_line_page().await?;

        // Poll login UI up to 5 minutes (200 * 1.5s)
        for _ in 0..200 {
            // Stop if user clicked logout/cancel
            if self.state.read().unwrap().phase == CollectorPhase::Stopped {
                return Ok(());
            }

            let probe = self.probe_login_dom(&page).await?;
            match probe.kind.as_str() {
                "logged_in" => {
                    info!("LINE Chrome extension login confirmed!");
                    let _ = sess.save_cookies(&self.cookies_path).await;
                    let profile_name = self.detect_own_profile_name(&page).await.ok().flatten();
                    self.switch_to_chats_tab(&page).await?;
                    let chats = self.scrape_chat_list(&page).await.unwrap_or_default();
                    let _ = sess.park_idle().await;

                    let mut st = self.state.write().unwrap();
                    st.phase = CollectorPhase::LoggedIn;
                    st.qr_data_url = None;
                    st.pin_code = None;
                    // Close any open BackupGap interval upon re-login
                    let now_fixed = Local::now().fixed_offset();
                    let mut closed_gap = false;
                    for g in &mut st.gaps {
                        if g.resumed_at.is_none() {
                            g.resumed_at = Some(now_fixed);
                            closed_gap = true;
                        }
                    }
                    if closed_gap {
                        let _ = fs::write(
                            &self.gaps_path,
                            serde_json::to_string_pretty(&st.gaps).unwrap_or_default(),
                        );
                    }
                    if let Some(ref name) = profile_name {
                        st.account_name = Some(name.clone());
                        if st.config.self_display_name.is_none() {
                            st.config.self_display_name = Some(name.clone());
                            let _ = fs::write(
                                &self.config_path,
                                serde_json::to_string_pretty(&st.config).unwrap_or_default(),
                            );
                        }
                    }
                    st.cached_remote_chats = chats;
                    return Ok(());
                }
                "pin" => {
                    let mut st = self.state.write().unwrap();
                    st.phase = CollectorPhase::WaitingForPin;
                    st.pin_code = probe.pin_code;
                }
                "qr" => {
                    if probe.refreshed_qr == Some(true) {
                        info!("Auto-refreshed expired LINE QR code");
                    }
                    let mut st = self.state.write().unwrap();
                    st.phase = CollectorPhase::WaitingForQr;
                    st.pin_code = None;
                    if probe.qr_data_url.is_some() {
                        st.qr_data_url = probe.qr_data_url;
                    }
                }
                _ => {}
            }

            tokio::time::sleep(Duration::from_millis(1500)).await;
        }

        anyhow::bail!("登入等待逾時（5 分鐘），請點擊重新產生 QR Code")
    }

    /// Explicit user sign-out: deletes persisted session cookies and closes headless Chrome.
    pub async fn logout_and_stop(&self) -> Result<()> {
        let _ = fs::remove_file(&self.cookies_path);
        {
            let mut st = self.state.write().unwrap();
            st.phase = CollectorPhase::Stopped;
            st.qr_data_url = None;
            st.pin_code = None;
            st.account_name = None;
            st.current_sync_chat = None;
        }
        let mut sess_guard = self.session.lock().await;
        if let Some(sess) = sess_guard.take() {
            let _ = sess.close().await;
        }
        Ok(())
    }

    /// Graceful app exit (`結束 Glacier`): saves session cookies before closing headless Chrome
    /// so reopening the app automatically resumes the logged-in session without QR scan.
    pub async fn shutdown_preserve_session(&self) -> Result<()> {
        let is_logged_in = matches!(
            self.state.read().unwrap().phase,
            CollectorPhase::LoggedIn | CollectorPhase::Syncing
        );
        let mut sess_guard = self.session.lock().await;
        if let Some(sess) = sess_guard.take() {
            if is_logged_in {
                let _ = sess.save_cookies(&self.cookies_path).await;
            }
            let _ = sess.close().await;
        }
        Ok(())
    }

    /// Execute a manual incremental backup pass across selected chat rooms right now
    /// (`is_scheduled = false`, so unread chats are also backed up immediately).
    pub async fn run_sync_now(&self) -> Result<SyncSummary> {
        self.run_sync_with_mode(false).await
    }

    pub async fn run_sync_with_mode(&self, is_scheduled: bool) -> Result<SyncSummary> {
        let _guard = self.op_lock.lock().await;
        {
            let mut st = self.state.write().unwrap();
            if st.phase != CollectorPhase::LoggedIn {
                anyhow::bail!("請先掃碼登入 LINE 才能執行自動備份");
            }
            st.phase = CollectorPhase::Syncing;
            st.error_message = None;
            st.current_sync_chat = None;
        }

        let res = self.sync_worker_inner(is_scheduled).await;
        match res {
            Ok(summary) => {
                let mut st = self.state.write().unwrap();
                if st.phase == CollectorPhase::Syncing {
                    st.phase = CollectorPhase::LoggedIn;
                }
                st.current_sync_chat = None;
                st.last_sync = Some(summary.clone());
                Ok(summary)
            }
            Err(err) => {
                let mut st = self.state.write().unwrap();
                st.current_sync_chat = None;
                if st.phase != CollectorPhase::SessionExpired {
                    st.phase = CollectorPhase::LoggedIn;
                    st.error_message = Some(format!("{err:#}"));
                }
                Err(err)
            }
        }
    }

    async fn sync_worker_inner(&self, is_scheduled: bool) -> Result<SyncSummary> {
        let sess_guard = self.session.lock().await;
        let sess = sess_guard
            .as_ref()
            .context("背景瀏覽器未啟動，請重新登入")?;

        let page = sess.open_line_page().await?;
        if !self.check_logged_in(&page).await? {
            let _ = sess.park_idle().await;
            self.mark_session_expired();
            anyhow::bail!("LINE 工作階段已登出，請重新掃碼登入");
        }

        self.switch_to_chats_tab(&page).await?;
        let raw_chats = self.scrape_chat_list(&page).await?;

        let (cfg, self_name, mut snapshots) = {
            let mut st = self.state.write().unwrap();
            st.cached_remote_chats = raw_chats.clone();
            let self_name = st
                .config
                .self_display_name
                .clone()
                .or_else(|| st.account_name.clone())
                .unwrap_or_else(|| "本人".to_string());
            (
                st.config.clone(),
                self_name,
                st.chat_snapshots.clone(),
            )
        };

        let tmp_dl_dir = self.collector_dir.join("tmp_downloads");
        if cfg.auto_download_media {
            let _ = sess.configure_download_dir(&tmp_dl_dir).await;
        }

        let existing_store_chats = self.store.list_chats().unwrap_or_default();

        let target_chats: Vec<RawRemoteChat> = raw_chats
            .into_iter()
            .filter(|c| is_chat_selected(&cfg, &c.title))
            .collect();

        let mut chats_synced = 0usize;
        let mut chats_skipped_unchanged = 0usize;
        let mut chats_deferred_unread = 0usize;
        let mut messages_appended = 0usize;
        let mut images_saved = 0usize;
        let mut unsent_detected = 0usize;
        let mut snapshots_dirty = false;

        for remote_chat in target_chats {
            let title = remote_chat.title.clone();

            // 1. Optional Unread Red-Dot Protection during scheduled background passes:
            //    Leave unread chats untouched so the user's phone keeps its unread notification badge!
            if is_scheduled && cfg.preserve_unread_badge && remote_chat.unread_count > 0 {
                chats_deferred_unread += 1;
                continue;
            }

            let existing_summary = existing_store_chats
                .iter()
                .find(|c| c.title.trim() == title.trim());
            let candidate_id = existing_summary
                .map(|c| c.chat_id.clone())
                .unwrap_or_else(|| derive_txt_chat_id(&title));

            // Check whether recent messages have any unattached media placeholders needing backfill
            let recent_tail = self
                .store
                .query_messages(&candidate_id, None, None, 15)
                .unwrap_or_default();
            let needs_media_backfill = cfg.auto_download_media
                && recent_tail.iter().any(|m| {
                    m.media.is_none()
                        && matches!(
                            m.msg_type,
                            MessageType::Image
                                | MessageType::Sticker
                                | MessageType::Video
                                | MessageType::Audio
                                | MessageType::File
                        )
                });

            // 2. Smart Incremental Diff Skip:
            //    If the chat already exists in BackupStore, has 0 unread messages, no missing media
            //    needing backfill, and its chat-list (preview, date_label) matches our last snapshot,
            //    skip clicking into it completely (0 DOM clicks, 10x faster sync)!
            let current_snap = ChatListSnapshot {
                preview: remote_chat.preview.clone(),
                date_label: remote_chat.date_label.clone(),
            };
            if existing_summary.is_some()
                && remote_chat.unread_count == 0
                && !needs_media_backfill
                && snapshots.get(&title) == Some(&current_snap)
            {
                chats_skipped_unchanged += 1;
                continue;
            }

            {
                let mut st = self.state.write().unwrap();
                st.current_sync_chat = Some(title.clone());
            }

            if !self.click_chat_by_title(&page, &title).await? {
                continue;
            }
            // Human-paced jittered wait (1150..1500 ms) for messages + blob images to finish rendering
            let render_wait_ms = 1150 + (Utc::now().timestamp_subsec_millis() as u64 % 350);
            tokio::time::sleep(Duration::from_millis(render_wait_ms)).await;

            let existing_msgs = self
                .store
                .read_messages_jsonl_on_disk(&candidate_id)
                .unwrap_or_default();

            let mut extracted = match self
                .extract_current_chatroom(&page, &title, cfg.auto_download_media)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    warn!("Failed to extract chat '{title}': {e:#}");
                    continue;
                }
            };

            if extracted.items.is_empty() {
                snapshots.insert(title, current_snap);
                snapshots_dirty = true;
                continue;
            }

            let resolved_title = if extracted.title.trim().is_empty() {
                title.clone()
            } else {
                extracted.title.trim().to_string()
            };
            let chat_id = existing_store_chats
                .iter()
                .find(|c| c.title.trim() == resolved_title)
                .map(|c| c.chat_id.clone())
                .unwrap_or_else(|| derive_txt_chat_id(&resolved_title));

            let (mut chat_info, mut records, mut pending_images) =
                build_records_from_dom(&chat_id, &resolved_title, &self_name, extracted.items);

            // Auto-scroll upward (up to 6 pages) if existing history has not yet overlapped anchor!
            if !existing_msgs.is_empty() && !records.is_empty() {
                let existing_last_ts = existing_msgs.last().unwrap().timestamp;
                for page_step in 0..6 {
                    if glb_dedup::has_anchor_overlap(&existing_msgs, &records) {
                        break;
                    }
                    if records.first().unwrap().timestamp <= existing_last_ts {
                        break;
                    }
                    let prev_count = records.len();
                    if !self.scroll_chatroom_upward(&page).await.unwrap_or(false) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(950)).await;
                    let Ok(next_ext) = self
                        .extract_current_chatroom(&page, &title, cfg.auto_download_media)
                        .await
                    else {
                        break;
                    };
                    extracted = next_ext;
                    let (ci, recs, imgs) = build_records_from_dom(
                        &chat_id,
                        &resolved_title,
                        &self_name,
                        extracted.items,
                    );
                    chat_info = ci;
                    records = recs;
                    pending_images = imgs;
                    info!(
                        "Scrolled upward in '{}' (step {}), visible messages: {} -> {}",
                        resolved_title,
                        page_step + 1,
                        prev_count,
                        records.len()
                    );
                    if records.len() <= prev_count {
                        break;
                    }
                }
            }

            if records.is_empty() {
                continue;
            }

            let parsed_total = records.len();
            let dom_records_snapshot = records.clone();
            let ingest_res = self.store.ingest_chat_messages(chat_info, records)?;
            messages_appended += ingest_res.appended_count;
            unsent_detected += ingest_res.unsent_count;
            chats_synced += 1;

            // Attach newly downloaded images AND backfill any unattached recent media placeholders!
            if cfg.auto_download_media && (ingest_res.appended_count > 0 || needs_media_backfill) {
                let latest_msgs = self.store.read_messages_jsonl_on_disk(&chat_id)?;
                let new_start_offset = parsed_total.saturating_sub(ingest_res.appended_count);
                let appended_slice =
                    &latest_msgs[latest_msgs.len().saturating_sub(ingest_res.appended_count)..];
                let mut attached_seqs = std::collections::HashSet::new();

                for (dom_msg_idx, data_url) in pending_images {
                    let target_saved = if dom_msg_idx >= new_start_offset {
                        let rel_idx = dom_msg_idx - new_start_offset;
                        appended_slice.get(rel_idx)
                    } else if needs_media_backfill
                        && let Some(dom_rec) = dom_records_snapshot.get(dom_msg_idx)
                    {
                        // Match an earlier unattached placeholder in the recent tail by minute + sender + type
                        let dom_min = dom_rec.timestamp.format("%Y-%m-%dT%H:%M").to_string();
                        let tail_start = latest_msgs.len().saturating_sub(35);
                        latest_msgs[tail_start..].iter().find(|m| {
                            m.media.is_none()
                                && !attached_seqs.contains(&m.seq)
                                && m.msg_type == dom_rec.msg_type
                                && m.sender.display_name.trim()
                                    == dom_rec.sender.display_name.trim()
                                && m.timestamp.format("%Y-%m-%dT%H:%M").to_string() == dom_min
                        })
                    } else {
                        None
                    };

                    if let Some(saved_msg) = target_saved
                        && saved_msg.media.is_none()
                        && let Some((mime, bytes)) = decode_data_url(&data_url)
                    {
                        let ext = ext_for_mime(&mime);
                        let prefix = match saved_msg.msg_type {
                            MessageType::Sticker => "line_sticker",
                            MessageType::Video => "line_video",
                            MessageType::Audio => "line_audio",
                            MessageType::Gif => "line_gif",
                            _ => "line_img",
                        };
                        let fname = format!("{prefix}_{}.{ext}", saved_msg.seq);
                        if self
                            .store
                            .attach_media_file(
                                &chat_id,
                                Some(saved_msg.seq),
                                &fname,
                                Some(mime),
                                &bytes,
                            )
                            .is_ok()
                        {
                            attached_seqs.insert(saved_msg.seq);
                            images_saved += 1;
                        }
                    }
                }

                // Auto-download newly appended or unattached recent File attachments (.pdf, .zip, etc.)
                let file_scan_start = latest_msgs
                    .len()
                    .saturating_sub(ingest_res.appended_count.max(15));
                for saved_msg in &latest_msgs[file_scan_start..] {
                    if saved_msg.msg_type == MessageType::File && saved_msg.media.is_none() {
                        let label = saved_msg.text.as_deref().unwrap_or("");
                        let clean_name = label.split(" (").next().unwrap_or(label).trim();
                        if !clean_name.is_empty()
                            && let Ok(Some((dl_name, dl_bytes))) =
                                self.download_file_from_dom(&page, &tmp_dl_dir, clean_name).await
                            && self
                                .store
                                .attach_media_file(
                                    &chat_id,
                                    Some(saved_msg.seq),
                                    &dl_name,
                                    None,
                                    &dl_bytes,
                                )
                                .is_ok()
                        {
                            images_saved += 1;
                        }
                    }
                }
            }

            snapshots.insert(title, current_snap);
            snapshots_dirty = true;

            // Human-paced jittered pause (600..950 ms) between chat rooms to respect rate limits
            let gap_ms = 600 + (Utc::now().timestamp_subsec_millis() as u64 % 350);
            tokio::time::sleep(Duration::from_millis(gap_ms)).await;
        }

        if snapshots_dirty {
            let _ = fs::write(
                &self.snapshots_path,
                serde_json::to_string_pretty(&snapshots).unwrap_or_default(),
            );
            let mut st = self.state.write().unwrap();
            st.chat_snapshots = snapshots;
        }

        let _ = sess.save_cookies(&self.cookies_path).await;
        let _ = sess.park_idle().await;

        Ok(SyncSummary {
            finished_at: Local::now().fixed_offset(),
            chats_synced,
            chats_skipped_unchanged,
            chats_deferred_unread,
            messages_appended,
            images_saved,
            unsent_detected,
        })
    }

    fn mark_session_expired(&self) {
        let _ = fs::remove_file(&self.cookies_path);
        let mut st = self.state.write().unwrap();
        st.phase = CollectorPhase::SessionExpired;
        st.qr_data_url = None;
        st.pin_code = None;
        st.error_message = Some("LINE 已登出，請重新掃碼登入".to_string());
        if !st.gaps.iter().any(|g| g.resumed_at.is_none()) {
            st.gaps.push(BackupGap {
                detected_at: Local::now().fixed_offset(),
                resumed_at: None,
            });
            let _ = fs::write(
                &self.gaps_path,
                serde_json::to_string_pretty(&st.gaps).unwrap_or_default(),
            );
        }
    }

    /// Scroll `.message_list` upward toward older messages so LINE loads the previous page.
    async fn scroll_chatroom_upward(&self, page: &Page) -> Result<bool> {
        let sel_json = self.selectors_json()?;
        let js = format!(
            r#"(() => {{
                const S = {sel_json};
                const room = document.querySelector(S.chatroom_root) || document.body;
                const listEl = room.querySelector('.message_list');
                const rows = Array.from(room.querySelectorAll(S.message_row));
                if (rows.length === 0) return false;
                // Find visually topmost message row and scroll it into view
                let topmost = rows[0];
                let minTop = topmost.getBoundingClientRect().top;
                for (const r of rows) {{
                    const t = r.getBoundingClientRect().top;
                    if (t < minTop) {{
                        minTop = t;
                        topmost = r;
                    }}
                }}
                topmost.scrollIntoView({{ block: 'start' }});
                if (listEl) {{
                    if (getComputedStyle(listEl).flexDirection === 'column-reverse') {{
                        listEl.scrollTop -= Math.max(480, listEl.clientHeight * 0.9);
                    }} else {{
                        listEl.scrollTop = 0;
                    }}
                }}
                return true;
            }})()"#
        );
        Ok(page.evaluate(js).await?.into_value().unwrap_or(false))
    }

    /// Click the download button on a file message matching `target_filename` and capture the
    /// downloaded file bytes from `tmp_dl_dir`.
    async fn download_file_from_dom(
        &self,
        page: &Page,
        tmp_dl_dir: &PathBuf,
        target_filename: &str,
    ) -> Result<Option<(String, Vec<u8>)>> {
        // Clean tmp_dl_dir before triggering download
        if tmp_dl_dir.exists() {
            for entry in fs::read_dir(tmp_dl_dir)?.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        } else {
            fs::create_dir_all(tmp_dl_dir)?;
        }

        let sel_json = self.selectors_json()?;
        let target_json = serde_json::to_string(target_filename)?;
        let js = format!(
            r#"(() => {{
                const S = {sel_json};
                const target = {target_json};
                const rows = Array.from(document.querySelectorAll(S.message_row));
                for (let i = rows.length - 1; i >= 0; i--) {{
                    const nameEl = rows[i].querySelector(S.file_name);
                    if (nameEl && nameEl.innerText.trim() === target) {{
                        const btn = rows[i].querySelector('[class*="fileMessageContent-module__button_download__"]') || nameEl;
                        btn.click();
                        return true;
                    }}
                }}
                return false;
            }})()"#
        );
        let clicked: bool = page.evaluate(js).await?.into_value().unwrap_or(false);
        if !clicked {
            return Ok(None);
        }

        // Poll up to 10 seconds for download completion (non-.crdownload file with stable non-zero size)
        let mut last_seen_size: Option<u64> = None;
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let mut candidate: Option<PathBuf> = None;
            let mut in_progress = false;
            for entry in fs::read_dir(tmp_dl_dir)?.flatten() {
                let p = entry.path();
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                if name.ends_with(".crdownload") || name.ends_with(".tmp") || name.starts_with('.') {
                    in_progress = true;
                } else if p.is_file() {
                    candidate = Some(p);
                }
            }
            if !in_progress
                && let Some(p) = candidate
                && let Ok(meta) = fs::metadata(&p)
                && meta.len() > 0
            {
                if last_seen_size == Some(meta.len()) {
                    let fname = p
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let bytes = fs::read(&p)?;
                    let _ = fs::remove_file(&p);
                    return Ok(Some((fname, bytes)));
                }
                last_seen_size = Some(meta.len());
            }
        }
        Ok(None)
    }

    async fn probe_login_dom(&self, page: &Page) -> Result<LoginProbeResult> {
        let sel_json = self.selectors_json()?;
        let js = format!(
            r#"(() => {{
                const S = {sel_json};
                if (document.querySelector(S.gnb_root)) {{
                    return {{ kind: "logged_in" }};
                }}
                const pinEl = document.querySelector(S.pin_code);
                if (pinEl && pinEl.innerText && pinEl.innerText.trim().length > 0) {{
                    return {{ kind: "pin", pin_code: pinEl.innerText.trim() }};
                }}
                if (document.querySelector(S.login_page)) {{
                    let refreshed = false;
                    const refreshBtn = document.querySelector(S.qr_refresh_button);
                    if (refreshBtn && refreshBtn.offsetParent !== null) {{
                        refreshBtn.click();
                        refreshed = true;
                    }}
                    const canvas = document.querySelector(S.qr_canvas);
                    let qr = null;
                    if (canvas && typeof canvas.toDataURL === 'function' && canvas.width > 20) {{
                        try {{ qr = canvas.toDataURL('image/png'); }} catch (_) {{}}
                    }}
                    return {{ kind: "qr", qr_data_url: qr, refreshed_qr: refreshed }};
                }}
                return {{ kind: "loading" }};
            }})()"#
        );

        let val = page.evaluate(js).await?.into_value()?;
        Ok(val)
    }

    async fn check_logged_in(&self, page: &Page) -> Result<bool> {
        for _ in 0..8 {
            let probe = self.probe_login_dom(page).await?;
            if probe.kind == "logged_in" {
                return Ok(true);
            }
            if probe.kind == "qr" {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(false)
    }

    async fn detect_own_profile_name(&self, page: &Page) -> Result<Option<String>> {
        let sel_json = self.selectors_json()?;
        let js = format!(
            r#"(() => {{
                const S = {sel_json};
                const navs = document.querySelectorAll(S.gnb_nav_buttons);
                if (navs.length >= 1) navs[0].click();
                const el = document.querySelector(S.friend_item_name);
                return el && el.innerText ? el.innerText.trim() : null;
            }})()"#
        );
        let name: Option<String> = page.evaluate(js).await?.into_value().unwrap_or(None);
        Ok(name.filter(|s| !s.is_empty()))
    }

    async fn switch_to_chats_tab(&self, page: &Page) -> Result<()> {
        let sel_json = self.selectors_json()?;
        let js = format!(
            r#"(() => {{
                const S = {sel_json};
                const navs = document.querySelectorAll(S.gnb_nav_buttons);
                if (navs.length >= 2) {{
                    navs[1].click();
                    return true;
                }}
                return false;
            }})()"#
        );
        let _ = page.evaluate(js).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
        Ok(())
    }

    async fn scrape_chat_list(&self, page: &Page) -> Result<Vec<RawRemoteChat>> {
        let sel_json = self.selectors_json()?;
        let js = format!(
            r#"(async () => {{
                const S = {sel_json};
                const scroller = document.querySelector(S.chatlist_scroll);
                const out = [];
                const seen = new Set();

                function collectVisible() {{
                    let added = 0;
                    const items = Array.from(document.querySelectorAll(S.chatlist_item));
                    for (const item of items) {{
                        const titleEl = item.querySelector(S.chatlist_item_title);
                        const title = titleEl ? titleEl.innerText.trim() : '';
                        if (!title || seen.has(title)) continue;
                        seen.add(title);
                        const prevEl = item.querySelector(S.chatlist_item_preview);
                        const dateEl = item.querySelector(S.chatlist_item_date);
                        const unreadEl = item.querySelector(S.chatlist_item_unread);
                        const unreadRaw = unreadEl ? parseInt(unreadEl.innerText.replace(/[^0-9]/g, ''), 10) : 0;
                        out.push({{
                            title,
                            preview: prevEl ? prevEl.innerText.trim() : '',
                            date_label: dateEl ? dateEl.innerText.trim() : '',
                            unread_count: Number.isFinite(unreadRaw) ? unreadRaw : 0,
                        }});
                        added++;
                    }}
                    return added;
                }}

                if (scroller) {{
                    scroller.scrollTop = 0;
                    await new Promise((r) => setTimeout(r, 150));
                }}
                collectVisible();

                if (scroller) {{
                    let staleSteps = 0;
                    for (let step = 0; step < 24; step++) {{
                        const prevTop = scroller.scrollTop;
                        scroller.scrollTop = prevTop + Math.max(360, scroller.clientHeight * 0.85);
                        await new Promise((r) => setTimeout(r, 220));
                        const added = collectVisible();
                        if (scroller.scrollTop === prevTop || added === 0) {{
                            staleSteps++;
                            if (staleSteps >= 2) break;
                        }} else {{
                            staleSteps = 0;
                        }}
                    }}
                    scroller.scrollTop = 0;
                }}

                return out;
            }})()"#
        );
        let list: Vec<RawRemoteChat> = page.evaluate(js).await?.into_value()?;
        Ok(list)
    }

    async fn click_chat_by_title(&self, page: &Page, target_title: &str) -> Result<bool> {
        let sel_json = self.selectors_json()?;
        let target_json = serde_json::to_string(target_title)?;
        let js = format!(
            r#"(async () => {{
                const S = {sel_json};
                const target = {target_json};
                const scroller = document.querySelector(S.chatlist_scroll);

                function tryClickVisible() {{
                    const items = Array.from(document.querySelectorAll(S.chatlist_item));
                    for (const item of items) {{
                        const titleEl = item.querySelector(S.chatlist_item_title);
                        if (titleEl && titleEl.innerText.trim() === target) {{
                            const btn = item.querySelector(S.chatlist_item_button) || titleEl;
                            btn.click();
                            return true;
                        }}
                    }}
                    return false;
                }}

                if (tryClickVisible()) return true;
                if (!scroller) return false;

                scroller.scrollTop = 0;
                await new Promise((r) => setTimeout(r, 120));
                if (tryClickVisible()) return true;

                for (let step = 0; step < 30; step++) {{
                    const prevTop = scroller.scrollTop;
                    scroller.scrollTop = prevTop + Math.max(360, scroller.clientHeight * 0.85);
                    await new Promise((r) => setTimeout(r, 180));
                    if (tryClickVisible()) return true;
                    if (scroller.scrollTop === prevTop) break;
                }}
                return false;
            }})()"#
        );
        let clicked: bool = page.evaluate(js).await?.into_value().unwrap_or(false);
        Ok(clicked)
    }

    async fn extract_current_chatroom(
        &self,
        page: &Page,
        fallback_title: &str,
        auto_download_media: bool,
    ) -> Result<ExtractedDomRoom> {
        let sel_json = self.selectors_json()?;
        let fallback_json = serde_json::to_string(fallback_title)?;
        let img_budget = if auto_download_media { 40 } else { 0 };
        let js = format!(
            r#"(async () => {{
                const S = {sel_json};
                const room = document.querySelector(S.chatroom_root) || document.body;
                const headerEl = document.querySelector(S.chatroom_header_title);
                const title = (headerEl && headerEl.innerText.trim()) || {fallback_json};

                async function fetchBlobWithTimeout(url, maxBytes, timeoutMs = 6000) {{
                    const ctrl = new AbortController();
                    const timer = setTimeout(() => ctrl.abort(), timeoutMs);
                    try {{
                        const resp = await fetch(url, {{ signal: ctrl.signal }});
                        const blob = await resp.blob();
                        if (blob.size > maxBytes) return null;
                        return await new Promise((resolve) => {{
                            const reader = new FileReader();
                            reader.onloadend = () => resolve(typeof reader.result === 'string' ? reader.result : null);
                            reader.onerror = () => resolve(null);
                            reader.readAsDataURL(blob);
                        }});
                    }} finally {{
                        clearTimeout(timer);
                    }}
                }}

                async function imgToDataUrl(img) {{
                    if (!img || !img.src) return null;
                    if (img.src.startsWith('data:image/')) return img.src;
                    try {{
                        return await fetchBlobWithTimeout(img.src, 15 * 1024 * 1024);
                    }} catch (_) {{
                        try {{
                            if (img.naturalWidth > 0 && img.naturalHeight > 0) {{
                                const c = document.createElement('canvas');
                                c.width = img.naturalWidth;
                                c.height = img.naturalHeight;
                                c.getContext('2d').drawImage(img, 0, 0);
                                return c.toDataURL('image/png');
                            }}
                        }} catch (_) {{}}
                        return null;
                    }}
                }}

                // Query date dividers, system notices, and message rows in DOM document order
                const combinedSelector = `${{S.date_divider}}, ${{S.system_message}}, ${{S.message_row}}`;
                const rawNodes = Array.from(room.querySelectorAll(combinedSelector));

                // Filter out nested matches (keep outermost matched message_row)
                const filtered = rawNodes.filter((el) => {{
                    for (let p = el.parentElement; p && p !== room; p = p.parentElement) {{
                        if (p.matches && p.matches(S.message_row)) return false;
                    }}
                    return true;
                }});

                // LINE Chrome extension renders `.message_list` with `flex-direction: column-reverse`
                // (newest node first in DOM, oldest last). Sort strictly by visual top-to-bottom
                // Y coordinate (`getBoundingClientRect().top`) so we ALWAYS emit oldest -> newest
                // with every date divider preceding its day's messages!
                const listEl = room.querySelector('.message_list') || room;
                const isColReverse = getComputedStyle(listEl).flexDirection === 'column-reverse';
                const nodes = filtered
                    .map((el, domIdx) => ({{ el, domIdx, top: el.getBoundingClientRect().top }}))
                    .sort((a, b) => {{
                        if (Math.abs(a.top - b.top) > 0.5) return a.top - b.top;
                        return isColReverse ? (b.domIdx - a.domIdx) : (a.domIdx - b.domIdx);
                    }})
                    .map((x) => x.el);

                const items = [];
                let imgBudget = {img_budget};
                const imgStartIdx = Math.max(0, nodes.length - 35);

                function extractFiberMeta(el) {{
                    try {{
                        let node = el;
                        for (let d = 0; d < 4 && node; d++, node = node.parentElement) {{
                            const fk = Object.keys(node).find(
                                (k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$')
                            );
                            if (!fk) continue;
                            let fiber = node[fk];
                            for (let hop = 0; hop < 14 && fiber; hop++, fiber = fiber.return) {{
                                const p = fiber.memoizedProps;
                                if (!p || typeof p !== 'object') continue;
                                const cand = p.message || p.msg || p.chatMessage || p.item || p;
                                if (cand && typeof cand === 'object') {{
                                    const rawId = cand.id || cand.messageId || cand.serverId;
                                    const rawTs = cand.createdTime || cand.deliveredTime || cand.timestamp;
                                    const rawFrom = cand.from || cand.fromMid || cand.senderMid;
                                    const meta = cand.contentMetadata || cand.metadata;
                                    if (
                                        rawId &&
                                        (typeof rawId === 'string' || typeof rawId === 'number') &&
                                        String(rawId).length >= 5
                                    ) {{
                                        const tsNum = Number(rawTs);
                                        return {{
                                            server_id: String(rawId),
                                            created_time_ms:
                                                Number.isFinite(tsNum) && tsNum > 1000000000000
                                                    ? Math.trunc(tsNum)
                                                    : null,
                                            sender_mid: rawFrom ? String(rawFrom) : null,
                                            sticker_id: meta && meta.STKID ? String(meta.STKID) : null,
                                        }};
                                    }}
                                }}
                            }}
                        }}
                    }} catch (_) {{}}
                    return null;
                }}

                function extractReplyQuote(el) {{
                    try {{
                        const replyWrap = el.querySelector(
                            '[class*="replyMessage-module__"], [class*="replyMessageContent-module__"], [class*="reply_message"]'
                        );
                        if (!replyWrap) return null;
                        const mainTextEl = el.querySelector(S.text_body);
                        const quoteAuthorEl = replyWrap.querySelector(
                            '[class*="name"], [class*="sender"], [class*="author"], [class*="username"]'
                        );
                        const quoteTextEl =
                            replyWrap.querySelector(
                                '[class*="description"], [class*="quote"], [class*="org_message"]'
                            ) || el.querySelector(S.reply_text);
                        const qAuthor = quoteAuthorEl ? quoteAuthorEl.innerText.trim() : '';
                        const qText = quoteTextEl ? quoteTextEl.innerText.trim() : '';
                        if (mainTextEl && quoteTextEl && mainTextEl !== quoteTextEl && qText) {{
                            return qAuthor ? `${{qAuthor}}: ${{qText}}` : qText;
                        }}
                        if (qAuthor && qText && (!mainTextEl || mainTextEl.innerText.trim() !== qText)) {{
                            return `${{qAuthor}}: ${{qText}}`;
                        }}
                    }} catch (_) {{}}
                    return null;
                }}

                for (let i = 0; i < nodes.length; i++) {{
                    const el = nodes[i];
                    if (el.matches(S.date_divider)) {{
                        items.push({{ item_kind: "date", date_text: el.innerText.trim() }});
                        continue;
                    }}
                    if (el.matches(S.system_message)) {{
                        items.push({{ item_kind: "system", text: el.innerText.trim() }});
                        continue;
                    }}

                    const isSelf = el.getAttribute('data-direction') === 'reverse';
                    const senderEl = el.querySelector(S.sender_name);
                    const timeEl = el.querySelector(S.send_time);
                    const sender = senderEl ? senderEl.innerText.trim() : null;
                    const timeText = timeEl ? timeEl.innerText.trim() : null;
                    const fmeta = extractFiberMeta(el);
                    const replyQuote = extractReplyQuote(el);
                    const baseMeta = {{
                        sender_mid: fmeta ? fmeta.sender_mid : null,
                        server_id: fmeta ? fmeta.server_id : null,
                        created_time_ms: fmeta ? fmeta.created_time_ms : null,
                        reply_quote: replyQuote,
                    }};

                    const imgs = Array.from(el.querySelectorAll(S.image_el));
                    if (imgs.length > 0) {{
                        for (let k = 0; k < imgs.length; k++) {{
                            const img = imgs[k];
                            let dataUrl = null;
                            if (i >= imgStartIdx && imgBudget > 0) {{
                                dataUrl = await imgToDataUrl(img);
                                if (dataUrl) imgBudget--;
                            }}
                            items.push({{
                                item_kind: "message",
                                is_self: isSelf,
                                sender,
                                ...baseMeta,
                                server_id:
                                    baseMeta.server_id && imgs.length > 1
                                        ? `${{baseMeta.server_id}}_${{k}}`
                                        : baseMeta.server_id,
                                time_text: timeText,
                                msg_type: "image",
                                text: "圖片",
                                image_data_url: dataUrl,
                            }});
                        }}
                        continue;
                    }}

                    const stickerImg = el.querySelector(S.sticker_el);
                    if (stickerImg) {{
                        let dataUrl = null;
                        if (i >= imgStartIdx && imgBudget > 0) {{
                            dataUrl = await imgToDataUrl(stickerImg);
                            if (!dataUrl && fmeta && fmeta.sticker_id) {{
                                try {{
                                    dataUrl = await fetchBlobWithTimeout(
                                        `https://stickershop.line-scdn.net/stickershop/v1/sticker/${{fmeta.sticker_id}}/iPhone/sticker@2x.png`,
                                        5 * 1024 * 1024
                                    );
                                }} catch (_) {{}}
                            }}
                            if (dataUrl) imgBudget--;
                        }}
                        items.push({{
                            item_kind: "message",
                            is_self: isSelf,
                            sender,
                            ...baseMeta,
                            time_text: timeText,
                            msg_type: "sticker",
                            text: "貼圖",
                            image_data_url: dataUrl,
                        }});
                        continue;
                    }}

                    const fileEl = el.querySelector(S.file_name);
                    if (fileEl) {{
                        const sizeEl = el.querySelector('[class*="fileMessageContent-module__size__"]');
                        const fname = fileEl.innerText.trim() || "檔案";
                        const fsize = sizeEl ? sizeEl.innerText.trim() : "";
                        items.push({{
                            item_kind: "message",
                            is_self: isSelf,
                            sender,
                            ...baseMeta,
                            time_text: timeText,
                            msg_type: "file",
                            text: fsize ? `${{fname}} (${{fsize}})` : fname,
                        }});
                        continue;
                    }}

                    const videoWrap = el.querySelector(S.video_wrap);
                    if (videoWrap) {{
                        let dataUrl = null;
                        if (i >= imgStartIdx && imgBudget > 0) {{
                            const vidEl = videoWrap.querySelector('video');
                            const thumbImg = videoWrap.querySelector('img');
                            if (vidEl && vidEl.src && vidEl.src.startsWith('blob:')) {{
                                try {{
                                    dataUrl = await fetchBlobWithTimeout(vidEl.src, 25 * 1024 * 1024);
                                }} catch (_) {{}}
                            }}
                            if (!dataUrl && thumbImg) {{
                                dataUrl = await imgToDataUrl(thumbImg);
                            }}
                            if (dataUrl) imgBudget--;
                        }}
                        items.push({{
                            item_kind: "message",
                            is_self: isSelf,
                            sender,
                            ...baseMeta,
                            time_text: timeText,
                            msg_type: "video",
                            text: "影片",
                            image_data_url: dataUrl,
                        }});
                        continue;
                    }}

                    const audioWrap = el.querySelector(S.audio_wrap);
                    if (audioWrap) {{
                        let dataUrl = null;
                        if (i >= imgStartIdx && imgBudget > 0) {{
                            const audEl = audioWrap.querySelector('audio');
                            if (audEl && audEl.src && audEl.src.startsWith('blob:')) {{
                                try {{
                                    dataUrl = await fetchBlobWithTimeout(audEl.src, 15 * 1024 * 1024);
                                }} catch (_) {{}}
                            }}
                            if (dataUrl) imgBudget--;
                        }}
                        items.push({{
                            item_kind: "message",
                            is_self: isSelf,
                            sender,
                            ...baseMeta,
                            time_text: timeText,
                            msg_type: "audio",
                            text: "語音訊息",
                            image_data_url: dataUrl,
                        }});
                        continue;
                    }}

                    const textEl = el.querySelector(S.text_body) || el.querySelector(S.reply_text);
                    const body = textEl ? textEl.innerText : '';
                    if (body.trim().length > 0) {{
                        items.push({{
                            item_kind: "message",
                            is_self: isSelf,
                            sender,
                            ...baseMeta,
                            time_text: timeText,
                            msg_type: "text",
                            text: body,
                        }});
                    }}
                }}

                return {{ title, items }};
            }})()"#
        );

        let room: ExtractedDomRoom = page.evaluate(js).await?.into_value()?;
        Ok(room)
    }
}

fn is_chat_selected(cfg: &CollectorConfig, title: &str) -> bool {
    let t = title.trim();
    if cfg.select_all_chats {
        !cfg.excluded_chat_titles.iter().any(|x| x.trim() == t)
    } else {
        cfg.selected_chat_titles.iter().any(|x| x.trim() == t)
    }
}

fn build_records_from_dom(
    chat_id: &str,
    chat_title: &str,
    self_name: &str,
    items: Vec<ExtractedDomItem>,
) -> (ChatInfo, Vec<MessageRecord>, Vec<(usize, String)>) {
    let tz: FixedOffset = *Local::now().fixed_offset().offset();
    let today = Local::now().date_naive();
    let mut current_date = today;
    let mut last_peer_sender = String::from("對方");
    let mut last_time = NaiveTime::from_hms_opt(0, 0, 0).unwrap();

    let mut members_map: BTreeMap<String, Sender> = BTreeMap::new();
    let mut records: Vec<MessageRecord> = Vec::new();
    let mut pending_images: Vec<(usize, String)> = Vec::new();

    for item in items {
        match item.item_kind.as_str() {
            "date" => {
                if let Some(ref dt_str) = item.date_text
                    && let Some(parsed_d) = parse_dom_date_label(dt_str, today)
                {
                    current_date = parsed_d;
                }
            }
            "system" => {
                let body = item.text.unwrap_or_default();
                if body.is_empty() {
                    continue;
                }
                let seq = (records.len() as u64) + 1;
                let ndt = NaiveDateTime::new(current_date, last_time);
                let ts = tz
                    .from_local_datetime(&ndt)
                    .single()
                    .unwrap_or_else(|| tz.from_utc_datetime(&ndt));
                records.push(MessageRecord {
                    format_version: FORMAT_VERSION,
                    id: format!("msg_dom_{chat_id}_{seq}"),
                    chat_id: chat_id.to_string(),
                    seq,
                    timestamp: ts,
                    timestamp_precision: TimestampPrecision::Minute,
                    sender: Sender {
                        id: "system".to_string(),
                        display_name: "System".to_string(),
                    },
                    msg_type: MessageType::System,
                    text: Some(body),
                    media: None,
                    reply_to: None,
                    unsent: false,
                    edited: false,
                    reactions: Vec::new(),
                    source: MessageSource::ChromeExt,
                    raw: None,
                });
            }
            "message" => {
                let is_self = item.is_self.unwrap_or(false);
                let sender_display = if is_self {
                    self_name.to_string()
                } else if let Some(s) = item.sender.filter(|s| !s.trim().is_empty()) {
                    last_peer_sender = s.clone();
                    s
                } else {
                    last_peer_sender.clone()
                };

                if let Some(ref t_str) = item.time_text
                    && let Some(parsed_t) = parse_dom_time_label(t_str)
                {
                    last_time = parsed_t;
                }

                let sender_id = item
                    .sender_mid
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| derive_txt_sender_id(&sender_display));
                let sender = Sender {
                    id: sender_id,
                    display_name: sender_display.clone(),
                };
                members_map
                    .entry(sender_display)
                    .or_insert_with(|| sender.clone());

                let msg_type = MessageType::from_db_str(item.msg_type.as_deref().unwrap_or("text"));
                let seq = (records.len() as u64) + 1;

                let (ts, precision) = if let Some(ms) = item.created_time_ms
                    && let Some(utc_dt) = Utc.timestamp_millis_opt(ms).single()
                {
                    let local_dt = utc_dt.with_timezone(&tz);
                    current_date = local_dt.date_naive();
                    last_time = local_dt.time();
                    (local_dt, TimestampPrecision::Millisecond)
                } else {
                    let ndt = NaiveDateTime::new(current_date, last_time);
                    let fallback_ts = tz
                        .from_local_datetime(&ndt)
                        .single()
                        .unwrap_or_else(|| tz.from_utc_datetime(&ndt));
                    (fallback_ts, TimestampPrecision::Minute)
                };

                let msg_idx = records.len();
                if let Some(data_url) = item.image_data_url {
                    pending_images.push((msg_idx, data_url));
                }

                let msg_id = if let Some(sid) = item.server_id.filter(|s| !s.trim().is_empty()) {
                    format!("line_{sid}")
                } else {
                    format!("msg_dom_{}_{}_{}", ts.timestamp(), seq, &sender.id)
                };

                records.push(MessageRecord {
                    format_version: FORMAT_VERSION,
                    id: msg_id,
                    chat_id: chat_id.to_string(),
                    seq,
                    timestamp: ts,
                    timestamp_precision: precision,
                    sender,
                    msg_type,
                    text: item.text,
                    media: None,
                    reply_to: item.reply_quote.filter(|s| !s.trim().is_empty()),
                    unsent: false,
                    edited: false,
                    reactions: Vec::new(),
                    source: MessageSource::ChromeExt,
                    raw: None,
                });
            }
            _ => {}
        }
    }

    let members: Vec<Sender> = members_map.into_values().collect();
    let is_group = members.len() > 2;
    let chat = ChatInfo {
        chat_id: chat_id.to_string(),
        title: chat_title.to_string(),
        is_group,
        members,
    };

    (chat, records, pending_images)
}

fn parse_dom_date_label(raw: &str, today: NaiveDate) -> Option<NaiveDate> {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if lower == "today" || s == "今天" || s == "今日" {
        return Some(today);
    }
    if lower == "yesterday" || s == "昨天" || s == "昨日" {
        return today.pred_opt();
    }

    // Extract digits sequence: either [YYYY, M, D] or [M, D]
    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<u32>().ok())
        .collect();

    if nums.len() >= 3 && nums[0] >= 2000 {
        return NaiveDate::from_ymd_opt(nums[0] as i32, nums[1], nums[2]);
    }

    // English month names ("Dec 15" or "Tue, Dec 15" or "Dec 15, 2026")
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    for (idx, m_abbr) in MONTHS.iter().enumerate() {
        if lower.contains(m_abbr) && !nums.is_empty() {
            let day = nums[0];
            let year = if nums.len() >= 2 && nums[1] >= 2000 {
                nums[1] as i32
            } else {
                today.year()
            };
            return NaiveDate::from_ymd_opt(year, (idx as u32) + 1, day);
        }
    }

    if nums.len() == 2 {
        return NaiveDate::from_ymd_opt(today.year(), nums[0], nums[1]);
    }

    None
}

fn parse_dom_time_label(raw: &str) -> Option<NaiveTime> {
    let s = raw.trim();
    let upper = s.to_uppercase();
    let is_pm = s.contains("下午") || upper.contains("PM");
    let is_am = s.contains("上午") || upper.contains("AM");

    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<u32>().ok())
        .collect();

    if nums.len() < 2 {
        return None;
    }
    let mut h = nums[0];
    let min = nums[1];
    if is_pm && h < 12 {
        h += 12;
    } else if is_am && h == 12 {
        h = 0;
    }
    NaiveTime::from_hms_opt(h, min, 0)
}

fn decode_data_url(data_url: &str) -> Option<(String, Vec<u8>)> {
    let rest = data_url.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(";base64,")?;
    let bytes = BASE64.decode(b64.trim()).ok()?;
    let mime = if meta.is_empty() {
        "image/png".to_string()
    } else {
        meta.to_string()
    };
    Some((mime, bytes))
}

fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/wav" => "wav",
        "audio/ogg" => "ogg",
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dom_dates_and_times() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        assert_eq!(parse_dom_date_label("Today", today), Some(today));
        assert_eq!(
            parse_dom_date_label("Yesterday", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );
        assert_eq!(
            parse_dom_date_label("2026.10.13 星期二", today),
            NaiveDate::from_ymd_opt(2026, 10, 13)
        );
        assert_eq!(
            parse_dom_date_label("Tue, Dec 15", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );
        assert_eq!(
            parse_dom_date_label("12月15日（二）", today),
            NaiveDate::from_ymd_opt(2026, 12, 15)
        );

        assert_eq!(
            parse_dom_time_label("5:34 PM"),
            NaiveTime::from_hms_opt(17, 34, 0)
        );
        assert_eq!(
            parse_dom_time_label("上午09:05"),
            NaiveTime::from_hms_opt(9, 5, 0)
        );
    }
}
