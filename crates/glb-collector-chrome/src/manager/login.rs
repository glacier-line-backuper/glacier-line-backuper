//! Browser launch, QR login and automatic session resume.

use super::{CollectorManager, persist};
use crate::dom::{LinePage, LoginProbe, LoginState};
use crate::provision::{ensure_chrome_for_testing, ensure_line_extension};
use crate::session::{LaunchOptions, LineBrowserSession, WindowMode};
use anyhow::{Result, bail};
use chrono::Local;
use glb_model::CollectorPhase;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;
use tracing::{info, warn};

const LOGIN_POLL_INTERVAL: Duration = Duration::from_millis(1500);
/// Five minutes at [`LOGIN_POLL_INTERVAL`].
const LOGIN_POLL_LIMIT: u32 = 200;
const RESUME_RETRY_DELAYS_SECS: [u64; 4] = [30, 120, 300, 900];

impl CollectorManager {
    /// Return the running browser, launching it if necessary or replacing it after a crash.
    pub(super) async fn ensure_session<'a>(
        &self,
        slot: &'a mut Option<LineBrowserSession>,
    ) -> Result<&'a LineBrowserSession> {
        self.touch_session();
        if let Some(sess) = slot.take() {
            if sess.is_alive().await {
                return Ok(slot.insert(sess));
            }
            warn!("Headless Chrome is no longer responding; restarting it");
            sess.close().await;
        }
        let launched = LineBrowserSession::launch(LaunchOptions {
            chrome_executable: ensure_chrome_for_testing(&self.paths.runtime).await?,
            extension_dir: ensure_line_extension(&self.paths.runtime, false).await?,
            user_data_dir: self.paths.profile.clone(),
            window_mode: WindowMode::HeadlessNew,
        })
        .await?;
        match launched.restore_cookies(&self.paths.cookies).await {
            Ok(0) => {}
            Ok(count) => info!("Restored {count} cookie(s) of the saved LINE login"),
            Err(err) => warn!("Failed to restore saved cookies: {err:#}"),
        }
        Ok(slot.insert(launched))
    }

    /// Resume the saved session after an app start. The network is often not available yet right
    /// after booting, so failures other than a logout are retried until the user steps in.
    pub(super) async fn auto_resume(self: Arc<Self>) {
        for attempt in 0usize.. {
            let result = self.try_resume().await;
            {
                let mut st = self.write_state();
                if st.phase != CollectorPhase::Provisioning {
                    return;
                }
                st.phase = CollectorPhase::Stopped;
                match result {
                    Ok(()) => return,
                    Err(err) => {
                        warn!("Session resume failed: {err:#}");
                        st.error_message = Some(format!("{err:#}"));
                    }
                }
            }
            let delay = RESUME_RETRY_DELAYS_SECS[attempt.min(RESUME_RETRY_DELAYS_SECS.len() - 1)];
            sleep(Duration::from_secs(delay)).await;

            let mut st = self.write_state();
            if st.phase != CollectorPhase::Stopped || !self.paths.cookies.exists() {
                return;
            }
            st.phase = CollectorPhase::Provisioning;
        }
    }

    async fn try_resume(&self) -> Result<()> {
        let _op = self.op_lock.lock().await;
        let mut guard = self.session.lock().await;
        let sess = self.ensure_session(&mut guard).await?;
        let result = self.resume_on_page(sess).await;
        let _ = sess.park_idle().await;
        result
    }

    async fn resume_on_page(&self, sess: &LineBrowserSession) -> Result<()> {
        let page = self.line_page(sess).await?;
        match page.login_state().await? {
            LoginState::LoggedIn => {
                info!("LINE session resumed without QR scan");
                self.complete_login(sess, &page).await;
                Ok(())
            }
            LoginState::LoggedOut => {
                info!("Saved LINE session is no longer valid");
                // Without cookies there never was a completed login to expire.
                if self.paths.cookies.exists() {
                    self.mark_session_expired();
                }
                Ok(())
            }
            LoginState::Unknown => bail!("LINE 畫面載入逾時，請確認網路連線；稍後會自動重試"),
        }
    }

    /// Start background provisioning + headless Chromium + QR login polling.
    pub fn start_login_flow(self: &Arc<Self>) {
        {
            let mut st = self.write_state();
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
            if let Err(err) = mgr.run_login().await {
                warn!("Login flow failed: {err:#}");
                let mut st = mgr.write_state();
                if st.phase != CollectorPhase::Stopped {
                    st.phase = CollectorPhase::Error;
                    st.error_message = Some(format!("{err:#}"));
                }
            }
        });
    }

    async fn run_login(&self) -> Result<()> {
        let _op = self.op_lock.lock().await;
        let mut guard = self.session.lock().await;
        let sess = self.ensure_session(&mut guard).await?;
        let result = self.wait_for_login(sess).await;
        let _ = sess.park_idle().await;
        result
    }

    async fn wait_for_login(&self, sess: &LineBrowserSession) -> Result<()> {
        let page = self.line_page(sess).await?;
        for _ in 0..LOGIN_POLL_LIMIT {
            let probe = page.probe_login().await?;
            if matches!(probe, LoginProbe::LoggedIn) {
                info!("LINE Chrome extension login confirmed");
                self.complete_login(sess, &page).await;
                return Ok(());
            }
            {
                let mut st = self.write_state();
                if st.phase == CollectorPhase::Stopped {
                    return Ok(()); // cancelled by the user
                }
                match probe {
                    LoginProbe::Pin { pin_code } => {
                        st.phase = CollectorPhase::WaitingForPin;
                        st.pin_code = Some(pin_code);
                    }
                    LoginProbe::Qr {
                        qr_data_url,
                        refreshed_qr,
                    } => {
                        if refreshed_qr {
                            info!("Refreshed expired LINE QR code");
                        }
                        st.phase = CollectorPhase::WaitingForQr;
                        st.pin_code = None;
                        st.qr_data_url = qr_data_url.or(st.qr_data_url.take());
                    }
                    LoginProbe::LoggedIn | LoginProbe::Loading => {}
                }
            }
            sleep(LOGIN_POLL_INTERVAL).await;
        }
        bail!("登入等待逾時（5 分鐘），請點擊重新產生 QR Code")
    }

    /// Read profile and chat list, then enter `LoggedIn` unless the user cancelled meanwhile.
    async fn complete_login(&self, sess: &LineBrowserSession, page: &LinePage) {
        let profile_name = page.own_profile_name().await.ok().flatten();
        let chats = page.chat_list().await.unwrap_or_default();
        if self.phase() == CollectorPhase::Stopped {
            return;
        }
        if let Err(err) = sess.save_cookies(&self.paths.cookies).await {
            warn!("Failed to save LINE session: {err:#}");
        }

        let mut st = self.write_state();
        st.phase = CollectorPhase::LoggedIn;
        st.logged_in_since
            .get_or_insert_with(|| Local::now().fixed_offset());
        st.qr_data_url = None;
        st.pin_code = None;
        st.error_message = None;
        st.last_failure = None;
        st.cached_remote_chats = chats;
        if st.gaps.iter().any(|g| g.resumed_at.is_none()) {
            let now = Local::now().fixed_offset();
            for gap in &mut st.gaps {
                gap.resumed_at.get_or_insert(now);
            }
            persist(&self.paths.gaps, &st.gaps);
        }
        if let Some(name) = profile_name {
            if st.config.self_display_name.is_none() {
                st.config.self_display_name = Some(name.clone());
                persist(&self.paths.config, &st.config);
            }
            st.account_name = Some(name);
        }
    }
}
