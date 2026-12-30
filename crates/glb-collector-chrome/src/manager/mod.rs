//! Resident background collector (`CollectorManager`).
//!
//! - `mod.rs`: shared state, configuration, persistence and the public control interface
//! - `login`: browser launch, QR login and automatic session resume
//! - `sync`: one incremental backup pass over the selected chats
//!
//! The current phase doubles as the cancellation signal: setting it to `Stopped` makes a running
//! login or sync finish at the next opportunity.

mod login;
mod sync;

use crate::dom::{LinePage, LoginState, RemoteChat};
use crate::rules::ChromeExtRulePack;
use crate::schedule::ScheduleInput;
use crate::session::LineBrowserSession;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local, Utc};
use glb_model::{
    BackupGap, CollectorConfig, CollectorPhase, CollectorStatus, HistoryGap, MessageRecord,
    RemoteChatEntry, SyncSummary,
};
use glb_store::{BackupStore, atomic_write};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);
/// Signing out at LINE must not keep the user from removing the local login.
const REMOTE_SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(30);

/// Chat list entry as of the last successful backup of that chat.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatListSnapshot {
    preview: String,
    date_label: String,
    /// How often missing media was retried while the chat itself did not change.
    #[serde(default)]
    media_attempts: u8,
}

struct SharedState {
    phase: CollectorPhase,
    logged_in_since: Option<DateTime<FixedOffset>>,
    qr_data_url: Option<String>,
    pin_code: Option<String>,
    account_name: Option<String>,
    current_sync_chat: Option<String>,
    last_sync: Option<SyncSummary>,
    last_failure: Option<(DateTime<FixedOffset>, u32)>,
    error_message: Option<String>,
    gaps: Vec<BackupGap>,
    history_gaps: Vec<HistoryGap>,
    config: CollectorConfig,
    cached_remote_chats: Vec<RemoteChat>,
    chat_snapshots: BTreeMap<String, ChatListSnapshot>,
}

/// Locations of the collector's private files.
struct CollectorPaths {
    config: PathBuf,
    cookies: PathBuf,
    gaps: PathBuf,
    history_gaps: PathBuf,
    snapshots: PathBuf,
    last_sync: PathBuf,
    rules: PathBuf,
    runtime: PathBuf,
    profile: PathBuf,
    downloads: PathBuf,
}

impl CollectorPaths {
    fn new(dir: &Path, shared_runtime: Option<PathBuf>) -> Self {
        Self {
            config: dir.join("collector_config.json"),
            cookies: dir.join("session_cookies.json"),
            gaps: dir.join("gaps.json"),
            history_gaps: dir.join("history_gaps.json"),
            snapshots: dir.join("chat_snapshots.json"),
            last_sync: dir.join("last_sync.json"),
            rules: dir.join("chrome-ext.json"),
            runtime: shared_runtime.unwrap_or_else(|| dir.join("runtime")),
            profile: dir.join("profile"),
            downloads: dir.join("tmp_downloads"),
        }
    }
}

pub struct CollectorManager {
    paths: CollectorPaths,
    rules: RwLock<ChromeExtRulePack>,
    store: Arc<BackupStore>,
    state: RwLock<SharedState>,
    session: AsyncMutex<Option<LineBrowserSession>>,
    /// When the browser was last asked for. It is closed after sitting unused for a while.
    session_used_at: std::sync::Mutex<std::time::Instant>,
    /// Held for the whole of a login, sync or refresh, so that they never overlap.
    op_lock: AsyncMutex<()>,
}

impl CollectorManager {
    /// Load persisted state and start the background tasks. Must be called within a Tokio runtime.
    pub fn new(collector_dir: PathBuf, store: Arc<BackupStore>) -> Arc<Self> {
        Self::new_with_runtime(collector_dir, None, store)
    }

    /// Create a collector manager optionally sharing `shared_runtime_dir` (`cft` + unpacked LINE
    /// extension) across multiple LINE account profiles so adding accounts requires zero extra
    /// runtime downloads.
    pub fn new_with_runtime(
        collector_dir: PathBuf,
        shared_runtime_dir: Option<PathBuf>,
        store: Arc<BackupStore>,
    ) -> Arc<Self> {
        let _ = fs::create_dir_all(&collector_dir);
        // Holds the browser profile with the LINE login; other accounts on this computer have no
        // business reading it.
        restrict_to_owner(&collector_dir);
        let paths = CollectorPaths::new(&collector_dir, shared_runtime_dir);
        let chat_snapshots: BTreeMap<String, ChatListSnapshot> =
            read_json(&paths.snapshots).unwrap_or_default();
        let last_sync = read_json(&paths.last_sync)
            .or_else(|| last_sync_from_snapshots(&paths.snapshots, chat_snapshots.len()));
        let has_saved_session =
            paths.cookies.exists() || paths.profile.join("DevToolsActivePort").exists();
        let vault_locked = store.is_locked();
        let initial_history_gaps: Vec<HistoryGap> = store
            .read_sidecar_file("history_gaps.json")
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .or_else(|| {
                (!vault_locked)
                    .then(|| read_json(&paths.history_gaps))
                    .flatten()
            })
            .unwrap_or_default();

        let mgr = Arc::new(Self {
            rules: RwLock::new(ChromeExtRulePack::load_or_builtin(&paths.rules)),
            store,
            state: RwLock::new(SharedState {
                phase: if has_saved_session && !vault_locked {
                    CollectorPhase::Provisioning
                } else {
                    CollectorPhase::Stopped
                },
                logged_in_since: None,
                qr_data_url: None,
                pin_code: None,
                account_name: None,
                current_sync_chat: None,
                last_sync,
                last_failure: None,
                error_message: None,
                gaps: read_json(&paths.gaps).unwrap_or_default(),
                history_gaps: initial_history_gaps,
                config: read_json(&paths.config).unwrap_or_default(),
                cached_remote_chats: Vec::new(),
                chat_snapshots,
            }),
            paths,
            session: AsyncMutex::new(None),
            session_used_at: std::sync::Mutex::new(std::time::Instant::now()),
            op_lock: AsyncMutex::new(()),
        });

        if has_saved_session && !vault_locked {
            tokio::spawn(Arc::clone(&mgr).auto_resume());
        }
        tokio::spawn(Arc::clone(&mgr).run_scheduler());
        mgr
    }

    /// Resume a saved LINE session and load encrypted sidecar state right after the user unlocks
    /// an encrypted backup vault.
    pub fn on_vault_unlocked(self: &Arc<Self>) {
        let next_gaps: Vec<HistoryGap> = self
            .store
            .read_sidecar_file("history_gaps.json")
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let should_resume = {
            let mut st = self.write_state();
            st.history_gaps = next_gaps;
            let has_saved = self.paths.cookies.exists()
                || self.paths.profile.join("DevToolsActivePort").exists();
            if has_saved && st.phase == CollectorPhase::Stopped {
                st.phase = CollectorPhase::Provisioning;
                true
            } else {
                false
            }
        };
        if should_resume {
            tokio::spawn(Arc::clone(self).auto_resume());
        }
    }

    fn read_state(&self) -> RwLockReadGuard<'_, SharedState> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_state(&self) -> RwLockWriteGuard<'_, SharedState> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn phase(&self) -> CollectorPhase {
        self.read_state().phase
    }

    async fn run_scheduler(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut idle_since = Utc::now();
        let mut jitter_percent = random_jitter_percent();
        loop {
            tick.tick().await;
            // The wall clock jumping ahead between two ticks means that the computer slept.
            let jump = Utc::now() - idle_since;
            let woke_from_sleep = jump.num_seconds() >= 120;
            if woke_from_sleep {
                info!(
                    "System wake detected after {}s; waiting for network",
                    jump.num_seconds()
                );
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            if self.is_backup_due(jitter_percent, woke_from_sleep) {
                info!("Scheduled incremental LINE backup (wake={woke_from_sleep})");
                if let Err(err) = self.run_sync_with_mode(true).await {
                    warn!("Scheduled sync error: {err:#}");
                }
                jitter_percent = random_jitter_percent();
            }
            self.release_idle_browser().await;
            // Measured after the backup: its own duration must not look like a sleep.
            idle_since = Utc::now();
        }
    }

    pub(super) fn touch_session(&self) {
        *self
            .session_used_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = std::time::Instant::now();
    }

    /// Close the background browser once nothing has used it for a while. It takes some
    /// hundreds of megabytes that are of no use between two backups; the next backup, or
    /// anything else that needs it, starts it again with the saved login.
    async fn release_idle_browser(&self) {
        // A login, sync or refresh is under way: it is in use.
        let (Ok(_op), Ok(mut slot)) = (self.op_lock.try_lock(), self.session.try_lock()) else {
            self.touch_session();
            return;
        };
        if slot.is_none() {
            return;
        }
        let (phase, keep_while_logged_in) = {
            let st = self.read_state();
            (
                st.phase,
                st.config.keep_browser_running
                    || (st.config.schedule_enabled
                        && st.config.interval_minutes < BROWSER_RELEASE_MIN_INTERVAL_MINUTES),
            )
        };
        let unused = self
            .session_used_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed();
        if !browser_may_be_released(phase, keep_while_logged_in, unused) {
            return;
        }
        if phase == CollectorPhase::LoggedIn {
            // The login lives in the browser: without a saved copy of it, closing would mean
            // scanning a QR code again, so then the browser stays.
            let saved = match slot.as_ref() {
                Some(sess) => sess.save_cookies(&self.paths.cookies).await,
                None => return,
            };
            match saved {
                Ok(count) if count > 0 => {
                    info!("Saved {count} cookie(s) of the LINE login before closing the browser");
                }
                Ok(_) => {
                    warn!("No LINE login to save; the idle browser is kept running");
                    self.touch_session();
                    return;
                }
                Err(err) => {
                    warn!(
                        "Could not save the LINE login; the idle browser is kept running: {err:#}"
                    );
                    self.touch_session();
                    return;
                }
            }
        }
        if let Some(sess) = slot.take() {
            sess.close().await;
            info!("Closed the idle background browser; it starts again when it is needed");
        }
    }

    fn is_backup_due(&self, jitter_percent: i64, woke_from_sleep: bool) -> bool {
        if self.store.is_locked() {
            return false;
        }
        let now = Local::now().fixed_offset();
        let pause_expired = self
            .read_state()
            .config
            .paused_until
            .is_some_and(|until| until <= now);
        if pause_expired && let Err(err) = self.set_paused_until(None) {
            warn!("Failed to end backup pause: {err:#}");
        }

        let st = self.read_state();
        let has_chat_selection =
            st.config.select_all_chats || !st.config.selected_chat_titles.is_empty();
        let baseline = st
            .last_sync
            .as_ref()
            .map(|s| s.finished_at)
            .or_else(|| has_chat_selection.then_some(st.logged_in_since).flatten());
        st.phase == CollectorPhase::LoggedIn
            && st.config.schedule_enabled
            // Not while backups are set to come from somewhere else only.
            && st.config.uses(glb_model::BackupSource::ChromeExtension)
            && has_chat_selection
            && st.config.paused_until.is_none_or(|until| until <= now)
            && ScheduleInput {
                now,
                interval_minutes: st.config.interval_minutes,
                jitter_percent,
                last_success: baseline,
                last_failure: st.last_failure,
                woke_from_sleep,
            }
            .is_due()
    }

    pub fn status(&self) -> CollectorStatus {
        let st = self.read_state();
        CollectorStatus {
            phase: st.phase,
            qr_data_url: st.qr_data_url.clone(),
            pin_code: st.pin_code.clone(),
            account_name: st.account_name.clone(),
            current_sync_chat: st.current_sync_chat.clone(),
            last_sync: st.last_sync.clone(),
            error_message: st.error_message.clone(),
            gaps: st.gaps.clone(),
            history_gaps: st.history_gaps.clone(),
            config: st.config.clone(),
        }
    }

    /// Set or clear temporary backup pause (`paused_until`).
    pub fn set_paused_until(
        &self,
        until: Option<DateTime<FixedOffset>>,
    ) -> Result<CollectorConfig> {
        self.edit_config(|cfg| cfg.paused_until = until)
    }

    pub fn update_config(&self, next: CollectorConfig) -> Result<CollectorConfig> {
        self.edit_config(|cfg| *cfg = next)
    }

    fn persist_history_gaps(&self, gaps: &[HistoryGap]) {
        if let Ok(bytes) = serde_json::to_vec_pretty(gaps)
            && let Err(err) = self.store.write_sidecar_file("history_gaps.json", &bytes)
        {
            warn!("Failed to save history_gaps.json: {err:#}");
        }
    }

    /// Forget cached chat-list snapshots after switching to a different canonical backup directory,
    /// and reload `history_gaps.json` from the newly active backup directory without deleting any
    /// previous folder's gap records.
    pub fn on_backup_dir_changed(&self) {
        let next_gaps: Vec<HistoryGap> = self
            .store
            .read_sidecar_file("history_gaps.json")
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        {
            let mut st = self.write_state();
            st.chat_snapshots.clear();
            st.history_gaps = next_gaps;
        }
        let _ = remove_if_exists(&self.paths.snapshots);
    }

    /// Record an unanchored history interval for a chat inside the active backup folder if not
    /// already tracked.
    pub fn record_history_gap(&self, gap: HistoryGap) -> bool {
        let snapshot = {
            let mut st = self.write_state();
            let exists = st.history_gaps.iter().any(|g| {
                g.chat_id == gap.chat_id
                    && g.after_timestamp.timestamp().div_euclid(60)
                        == gap.after_timestamp.timestamp().div_euclid(60)
            });
            if exists {
                return false;
            }
            st.history_gaps.push(gap);
            st.history_gaps.clone()
        };
        self.persist_history_gaps(&snapshot);
        true
    }

    /// Clear only those `HistoryGap`s for `chat_id` whose pre-gap and post-gap boundary message
    /// anchors are both matched inside `incoming` within a trusted overlap against
    /// `existing_before_merge`. Runs anchor matching outside the state lock so `status()` polls
    /// are never blocked during large `.txt` imports.
    pub fn resolve_history_gaps_verified(
        &self,
        chat_id: &str,
        existing_before_merge: &[MessageRecord],
        incoming: &[MessageRecord],
    ) -> usize {
        let candidates: Vec<HistoryGap> = self
            .read_state()
            .history_gaps
            .iter()
            .filter(|g| g.chat_id == chat_id)
            .cloned()
            .collect();
        if candidates.is_empty() {
            return 0;
        }

        let bridged: Vec<DateTime<FixedOffset>> = candidates
            .into_iter()
            .filter(|g| {
                glb_dedup::is_gap_bridged_by_slice(
                    existing_before_merge,
                    incoming,
                    g.after_timestamp,
                    g.before_timestamp,
                )
            })
            .map(|g| g.after_timestamp)
            .collect();
        if bridged.is_empty() {
            return 0;
        }

        let (removed, snapshot) = {
            let mut st = self.write_state();
            let before = st.history_gaps.len();
            st.history_gaps
                .retain(|g| !(g.chat_id == chat_id && bridged.contains(&g.after_timestamp)));
            (before - st.history_gaps.len(), st.history_gaps.clone())
        };
        if removed > 0 {
            self.persist_history_gaps(&snapshot);
        }
        removed
    }

    /// Explicitly dismiss a pending/unverified `HistoryGap` after user confirmation.
    pub fn dismiss_history_gap(
        &self,
        chat_id: &str,
        after_timestamp: Option<DateTime<FixedOffset>>,
    ) -> usize {
        let (removed, snapshot) = {
            let mut st = self.write_state();
            let before = st.history_gaps.len();
            st.history_gaps.retain(|g| {
                if g.chat_id != chat_id {
                    return true;
                }
                after_timestamp.is_some_and(|ts| g.after_timestamp != ts)
            });
            (before - st.history_gaps.len(), st.history_gaps.clone())
        };
        if removed > 0 {
            self.persist_history_gaps(&snapshot);
        }
        removed
    }

    fn edit_config(&self, edit: impl FnOnce(&mut CollectorConfig)) -> Result<CollectorConfig> {
        let mut st = self.write_state();
        let mut next = st.config.clone();
        edit(&mut next);
        write_json(&self.paths.config, &next)?;
        st.config = next.clone();
        Ok(next)
    }

    pub fn current_rules(&self) -> ChromeExtRulePack {
        self.rules
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Fetch, cryptographically verify, validate, persist, and hot-reload a newer DOM selector rule pack.
    pub async fn update_rules_from_url(&self, url: &str) -> Result<ChromeExtRulePack> {
        let pack = ChromeExtRulePack::download(url).await?;
        let min_version = self
            .current_rules()
            .rule_version
            .max(ChromeExtRulePack::builtin().rule_version);
        if pack.rule_version < min_version {
            bail!(
                "遠端規則包版本 (v{}) 舊於目前最低允許版本 (v{min_version})，拒絕降級",
                pack.rule_version
            );
        }
        write_json(&self.paths.rules, &pack)?;
        *self.rules.write().unwrap_or_else(PoisonError::into_inner) = pack.clone();
        info!(
            "Hot-reloaded verified DOM rule pack v{} (target LINE ext {})",
            pack.rule_version, pack.target_extension_version
        );
        Ok(pack)
    }

    /// Return cached or live remote chat list decorated with user's `selected` state.
    pub async fn list_remote_chats(&self, refresh: bool) -> Result<Vec<RemoteChatEntry>> {
        // While a backup is running the cached list is recent, and waiting could take minutes.
        if refresh && self.phase() == CollectorPhase::LoggedIn {
            let _op = self.op_lock.lock().await;
            if self.phase() == CollectorPhase::LoggedIn {
                let mut guard = self.session.lock().await;
                let sess = self.ensure_session(&mut guard).await?;
                let refreshed = self.refresh_chat_list(sess).await;
                let _ = sess.park_idle().await;
                self.write_state().cached_remote_chats = refreshed?;
            }
        }

        let st = self.read_state();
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

    async fn refresh_chat_list(&self, sess: &LineBrowserSession) -> Result<Vec<RemoteChat>> {
        self.open_logged_in_page(sess).await?.chat_list().await
    }

    async fn line_page(&self, sess: &LineBrowserSession) -> Result<LinePage> {
        LinePage::new(
            sess.open_line_page().await?,
            &self.current_rules().selectors,
        )
    }

    /// Open the LINE page and make sure that the session is still valid.
    async fn open_logged_in_page(&self, sess: &LineBrowserSession) -> Result<LinePage> {
        let page = self.line_page(sess).await?;
        match page.login_state().await? {
            LoginState::LoggedIn => Ok(page),
            LoginState::LoggedOut => {
                self.mark_session_expired();
                bail!("LINE 工作階段已登出，請重新掃碼登入")
            }
            LoginState::Unknown => bail!("LINE 畫面載入逾時，請確認網路連線；稍後會自動重試"),
        }
    }

    /// Explicit user sign-out: deletes persisted session cookies, closes headless Chrome and
    /// removes its profile.
    pub async fn logout_and_stop(&self) -> Result<()> {
        {
            let mut st = self.write_state();
            st.phase = CollectorPhase::Stopped;
            st.logged_in_since = None;
            st.qr_data_url = None;
            st.pin_code = None;
            st.account_name = None;
            st.current_sync_chat = None;
            st.error_message = None;
        }
        // A running sync notices the phase change and releases the session.
        let sess = {
            let mut slot = self.session.lock().await;
            // The idle browser was closed: it is needed once more, to tell LINE.
            if slot.is_none() && self.paths.cookies.exists() {
                match tokio::time::timeout(REMOTE_SIGN_OUT_TIMEOUT, self.ensure_session(&mut slot))
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => warn!("Could not start the browser to sign out: {err:#}"),
                    Err(_) => warn!("Starting the browser to sign out timed out"),
                }
            }
            slot.take()
        };
        // Tell LINE first: deleting the local login alone would leave the session valid on
        // LINE's side and this computer listed among the signed-in devices.
        match &sess {
            Some(sess) => {
                match tokio::time::timeout(REMOTE_SIGN_OUT_TIMEOUT, self.sign_out_at_line(sess))
                    .await
                {
                    Ok(Ok(true)) => info!("LINE ended the session on its side"),
                    Ok(Ok(false)) => info!("No LINE session was signed in"),
                    Ok(Err(err)) => warn!("Could not sign out at LINE: {err:#}"),
                    Err(_) => warn!("Signing out at LINE timed out"),
                }
            }
            None => warn!("No browser is running, so LINE was not told about the sign-out"),
        }
        remove_if_exists(&self.paths.cookies).context("無法刪除已儲存的 LINE 登入資訊")?;
        if let Some(sess) = sess {
            sess.close().await;
        }
        // The browser profile holds the rest of the login: the extension's local database with
        // its encryption keys and cached messages. Signing out must not leave that behind.
        if self.paths.profile.exists()
            && let Err(err) = fs::remove_dir_all(&self.paths.profile)
        {
            warn!("Could not remove the browser profile after sign-out: {err}");
        }
        info!("Signed out of LINE: saved login and browser profile removed");
        Ok(())
    }

    /// Returns whether a signed-in session was ended.
    async fn sign_out_at_line(&self, sess: &LineBrowserSession) -> Result<bool> {
        let page = self.line_page(sess).await?;
        if page.login_state().await? != LoginState::LoggedIn {
            return Ok(false);
        }
        if !page.sign_out().await? {
            bail!("LINE still shows the account as signed in");
        }
        Ok(true)
    }

    /// Graceful app exit: saves session cookies before closing headless Chrome so reopening the
    /// app resumes the session without a QR scan. Gives up after a few seconds; Chrome is then
    /// left running and picked up again on the next start.
    pub async fn shutdown_preserve_session(&self) {
        let was_logged_in = {
            let mut st = self.write_state();
            let logged_in = matches!(st.phase, CollectorPhase::LoggedIn | CollectorPhase::Syncing);
            st.phase = CollectorPhase::Stopped;
            logged_in
        };
        let shutdown = async {
            if let Some(sess) = self.session.lock().await.take() {
                if was_logged_in && let Err(err) = sess.save_cookies(&self.paths.cookies).await {
                    warn!("Failed to save LINE session: {err:#}");
                }
                sess.close().await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, shutdown)
            .await
            .is_err()
        {
            warn!("Browser shutdown timed out");
        }
    }

    fn mark_session_expired(&self) {
        let _ = remove_if_exists(&self.paths.cookies);
        let mut st = self.write_state();
        st.phase = CollectorPhase::SessionExpired;
        st.qr_data_url = None;
        st.pin_code = None;
        st.error_message = Some("LINE 已登出，請重新掃碼登入".to_string());
        if st.gaps.iter().all(|g| g.resumed_at.is_some()) {
            st.gaps.push(BackupGap {
                detected_at: Local::now().fixed_offset(),
                resumed_at: None,
            });
            persist(&self.paths.gaps, &st.gaps);
        }
    }
}

/// How long the background browser may sit unused before it is closed.
const BROWSER_IDLE_BEFORE_RELEASE: Duration = Duration::from_secs(180);
/// With backups closer together than this, starting the browser every time costs more than
/// keeping it.
const BROWSER_RELEASE_MIN_INTERVAL_MINUTES: u32 = 10;

fn browser_may_be_released(
    phase: CollectorPhase,
    keep_while_logged_in: bool,
    unused: Duration,
) -> bool {
    if unused < BROWSER_IDLE_BEFORE_RELEASE {
        return false;
    }
    match phase {
        // Somebody is looking at a QR code or a PIN, or a backup runs.
        CollectorPhase::Provisioning
        | CollectorPhase::WaitingForQr
        | CollectorPhase::WaitingForPin
        | CollectorPhase::Syncing => false,
        CollectorPhase::LoggedIn => !keep_while_logged_in,
        // Nobody is signed in: the browser has nothing to do.
        CollectorPhase::Stopped | CollectorPhase::SessionExpired | CollectorPhase::Error => true,
    }
}

fn is_chat_selected(cfg: &CollectorConfig, title: &str) -> bool {
    let listed = |titles: &[String]| titles.iter().any(|x| x.trim() == title.trim());
    if cfg.select_all_chats {
        !listed(&cfg.excluded_chat_titles)
    } else {
        listed(&cfg.selected_chat_titles)
    }
}

/// Pseudo-random percentage in `-15..=15`.
fn random_jitter_percent() -> i64 {
    i64::from(Utc::now().timestamp_subsec_nanos() / 1000 % 31) - 15
}

/// Versions before `last_sync.json` only left chat snapshots behind. Their modification time is
/// the time of the last backup; without it the schedule would wait for a manual backup.
fn last_sync_from_snapshots(path: &Path, chats: usize) -> Option<SyncSummary> {
    if chats == 0 {
        return None;
    }
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(SyncSummary {
        finished_at: DateTime::<Local>::from(modified).fixed_offset(),
        chats_synced: 0,
        chats_skipped_unchanged: 0,
        chats_deferred_unread: 0,
        chats_failed: 0,
        messages_appended: 0,
        images_saved: 0,
        unsent_detected: 0,
        history_gaps_detected: 0,
    })
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let raw = fs::read(path).ok()?;
    serde_json::from_slice(&raw)
        .inspect_err(|err| warn!("Ignoring damaged {}: {err}", path.display()))
        .ok()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, serde_json::to_string_pretty(value)?.as_bytes())
}

/// Write state that can be recreated, so failing to save it is not an error for the caller.
fn persist(path: &Path, value: &impl Serialize) {
    if let Err(err) = write_json(path, value) {
        warn!("Failed to save {}: {err:#}", path.display());
    }
}

/// Make a directory readable by its owner only. Does nothing on Windows, where the profile
/// folder is already private to the user.
fn restrict_to_owner(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = fs::set_permissions(dir, fs::Permissions::from_mode(0o700)) {
            warn!("Could not make {} private: {err}", dir.display());
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glb_model::Edition;

    fn manager(dir: &Path) -> Arc<CollectorManager> {
        let store = BackupStore::open(dir.join("backup"), dir.join("index.db"), Edition::Desktop);
        CollectorManager::new(dir.join("collector"), Arc::new(store.unwrap()))
    }

    #[tokio::test]
    async fn schedule_continues_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("collector")).unwrap();
        let summary = SyncSummary {
            finished_at: Local::now().fixed_offset() - chrono::Duration::hours(2),
            ..last_sync_from_snapshots(dir.path(), 1).unwrap()
        };
        write_json(&dir.path().join("collector/last_sync.json"), &summary).unwrap();

        let mgr = manager(dir.path());
        assert!(!mgr.is_backup_due(0, false), "not logged in yet");
        mgr.write_state().phase = CollectorPhase::LoggedIn;
        assert!(mgr.is_backup_due(0, false));

        let later = Local::now().fixed_offset() + chrono::Duration::hours(1);
        mgr.set_paused_until(Some(later)).unwrap();
        assert!(!mgr.is_backup_due(0, false));
        let past = Local::now().fixed_offset() - chrono::Duration::hours(1);
        mgr.set_paused_until(Some(past)).unwrap();
        assert!(mgr.is_backup_due(0, false));
        assert_eq!(mgr.status().config.paused_until, None);
    }

    #[test]
    fn the_idle_browser_is_released_only_when_nothing_needs_it() {
        let long = BROWSER_IDLE_BEFORE_RELEASE + Duration::from_secs(1);
        let short = Duration::from_secs(30);
        // Just used: never.
        assert!(!browser_may_be_released(
            CollectorPhase::LoggedIn,
            false,
            short
        ));
        assert!(!browser_may_be_released(
            CollectorPhase::SessionExpired,
            false,
            short
        ));
        // Unused for a while: between backups, and whenever nobody is signed in.
        assert!(browser_may_be_released(
            CollectorPhase::LoggedIn,
            false,
            long
        ));
        assert!(browser_may_be_released(
            CollectorPhase::SessionExpired,
            false,
            long
        ));
        assert!(browser_may_be_released(CollectorPhase::Stopped, true, long));
        // Backups in quick succession keep it, and so does anything under way.
        assert!(!browser_may_be_released(
            CollectorPhase::LoggedIn,
            true,
            long
        ));
        for busy in [
            CollectorPhase::Provisioning,
            CollectorPhase::WaitingForQr,
            CollectorPhase::WaitingForPin,
            CollectorPhase::Syncing,
        ] {
            assert!(!browser_may_be_released(busy, false, long));
        }
    }

    #[tokio::test]
    async fn session_expiry_records_a_single_open_gap() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path());
        mgr.mark_session_expired();
        mgr.mark_session_expired();
        assert_eq!(mgr.status().gaps.len(), 1);
        assert_eq!(mgr.phase(), CollectorPhase::SessionExpired);
        assert_eq!(manager(dir.path()).status().gaps.len(), 1);
    }

    #[tokio::test]
    async fn tracks_and_resolves_structured_history_gaps_across_restarts() {
        use glb_model::{FORMAT_VERSION, MessageSource, MessageType, Sender, TimestampPrecision};

        let mk = |seq: u64, ts: &str, text: &str, source: MessageSource| MessageRecord {
            format_version: FORMAT_VERSION,
            id: format!("msg_t_{seq}"),
            chat_id: "txt_family_123".into(),
            seq,
            timestamp: DateTime::parse_from_rfc3339(ts).unwrap(),
            timestamp_precision: TimestampPrecision::Minute,
            sender: Sender {
                id: "u_1".into(),
                display_name: "Alice".into(),
            },
            msg_type: MessageType::Text,
            text: Some(text.into()),
            media: None,
            reply_to: None,
            unsent: false,
            edited: false,
            reactions: vec![],
            source,
            raw: None,
            deleted_at: None,
            readings: Vec::new(),
        };

        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path());
        let t1 = DateTime::parse_from_rfc3339("2026-12-20T10:05:42+08:00").unwrap();
        let t2 = DateTime::parse_from_rfc3339("2026-12-25T14:00:38+08:00").unwrap();

        let existing = vec![
            mk(
                1,
                "2026-12-20T10:05:42+08:00",
                "before gap",
                MessageSource::ChromeExt,
            ),
            mk(
                2,
                "2026-12-25T14:00:38+08:00",
                "after gap",
                MessageSource::ChromeExt,
            ),
        ];

        let gap = HistoryGap {
            chat_id: "txt_family_123".into(),
            chat_title: "家庭群組".into(),
            detected_at: t2,
            after_timestamp: t1,
            before_timestamp: t2,
            unverified_overlap: false,
        };
        assert!(mgr.record_history_gap(gap.clone()));
        assert!(
            !mgr.record_history_gap(gap),
            "duplicate gap window is idempotent"
        );
        assert_eq!(mgr.status().history_gaps.len(), 1);

        // Persisted across restart:
        let reloaded = manager(dir.path());
        assert_eq!(reloaded.status().history_gaps.len(), 1);

        // 1) A TXT slice whose timestamps span 12-19 .. 12-26 WITHOUT matching boundary anchors
        //    must NOT prematurely clear the gap:
        let unanchored = vec![
            mk(
                1,
                "2026-12-19T09:00:00+08:00",
                "wrong early",
                MessageSource::TxtImport,
            ),
            mk(
                2,
                "2026-12-26T09:00:00+08:00",
                "wrong late",
                MessageSource::TxtImport,
            ),
        ];
        assert_eq!(
            reloaded.resolve_history_gaps_verified("txt_family_123", &existing, &unanchored),
            0
        );
        assert_eq!(reloaded.status().history_gaps.len(), 1);

        // 2) Minute-precision TXT import matching BOTH boundary anchors resolves the gap:
        let anchored = vec![
            mk(
                1,
                "2026-12-20T10:05:00+08:00",
                "before gap",
                MessageSource::TxtImport,
            ),
            mk(
                2,
                "2026-12-22T12:00:00+08:00",
                "filled middle",
                MessageSource::TxtImport,
            ),
            mk(
                3,
                "2026-12-25T14:00:00+08:00",
                "after gap",
                MessageSource::TxtImport,
            ),
        ];
        assert_eq!(
            reloaded.resolve_history_gaps_verified("txt_family_123", &existing, &anchored),
            1
        );
        assert!(reloaded.status().history_gaps.is_empty());
        assert!(manager(dir.path()).status().history_gaps.is_empty());
    }

    #[tokio::test]
    async fn switching_backup_folders_preserves_each_folders_history_gaps_and_cancel_resets_phase()
    {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            BackupStore::open(
                dir.path().join("backup_a"),
                dir.path().join("index.db"),
                Edition::Desktop,
            )
            .unwrap(),
        );
        let mgr = CollectorManager::new(dir.path().join("collector"), Arc::clone(&store));
        let t1 = DateTime::parse_from_rfc3339("2026-12-20T10:05:42+08:00").unwrap();
        let t2 = DateTime::parse_from_rfc3339("2026-12-25T14:00:38+08:00").unwrap();

        // Bug 6 reproduction: record a HistoryGap in Folder A, switch to Folder B, then switch back
        // to Folder A — Folder A's HistoryGap MUST still be present!
        assert!(mgr.record_history_gap(HistoryGap {
            chat_id: "chat_a".into(),
            chat_title: "Folder A Chat".into(),
            detected_at: t2,
            after_timestamp: t1,
            before_timestamp: t2,
            unverified_overlap: false,
        }));
        assert_eq!(mgr.status().history_gaps.len(), 1);

        store
            .relocate_backup_dir(dir.path().join("backup_b"))
            .unwrap();
        mgr.on_backup_dir_changed();
        assert!(
            mgr.status().history_gaps.is_empty(),
            "Folder B starts with 0 gaps"
        );

        store
            .relocate_backup_dir(dir.path().join("backup_a"))
            .unwrap();
        mgr.on_backup_dir_changed();
        assert_eq!(
            mgr.status().history_gaps.len(),
            1,
            "Switching back to Folder A restores its HistoryGap"
        );
        assert_eq!(mgr.status().history_gaps[0].chat_id, "chat_a");

        // Bug 2 reproduction: if `retry_history_gap` is cancelled/aborted mid-await (e.g. client
        // page refresh), `CollectorPhase::Syncing` must NEVER remain stuck!
        mgr.write_state().phase = CollectorPhase::LoggedIn;
        {
            // Hold `session` lock so `retry_history_gap` suspends right after setting `Syncing`:
            let _held_session = mgr.session.lock().await;
            let mgr_for_task = Arc::clone(&mgr);
            let handle = tokio::spawn(async move {
                let _ = mgr_for_task.retry_history_gap("chat_a").await;
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(mgr.phase(), CollectorPhase::Syncing);
            handle.abort();
            let _ = handle.await;
        }
        assert_eq!(
            mgr.phase(),
            CollectorPhase::LoggedIn,
            "aborted retry_history_gap must automatically restore LoggedIn via SyncPhaseGuard"
        );
        assert_eq!(mgr.status().current_sync_chat, None);
    }
}
