//! CDP session controller for launching Chrome for Testing with the unpacked LINE extension,
//! locating the extension's internal runtime ID (`chrome-extension://<id>/index.html`),
//! inspecting DOM / IndexedDB / storage structures, and capturing QR login or chat records.

use anyhow::{Context, Result};
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::browser::{
    SetDownloadBehaviorBehavior, SetDownloadBehaviorParams,
};
use chromiumoxide::cdp::browser_protocol::network::CookieParam;
use chromiumoxide::handler::{Handler, HandlerConfig};
use chromiumoxide::page::Page;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::{info, warn};

/// Capturing a room with many images takes longer than chromiumoxide's default of 30 seconds.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMode {
    /// Normal visible window (easiest for initial M0 visual verification).
    Headed,
    /// Chrome `--headless=new` mode (tests whether LINE extension runs cleanly without a window).
    HeadlessNew,
    /// Offscreen headed window (fallback for desktop app when headless=new is unsupported).
    Offscreen,
}

pub struct LaunchOptions {
    pub chrome_executable: PathBuf,
    pub extension_dir: PathBuf,
    pub user_data_dir: PathBuf,
    pub window_mode: WindowMode,
}

pub struct LineBrowserSession {
    pub browser: Browser,
    handler_task: JoinHandle<()>,
    pub extension_origin: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExtensionProbeReport {
    pub extension_origin: String,
    pub current_url: String,
    pub title: String,
    pub indexed_db_databases: Value,
    pub local_storage_keys: Vec<String>,
    pub dom_summary: Value,
}

impl LineBrowserSession {
    /// Launch Chrome for Testing with the unpacked LINE extension and persistent user profile.
    /// If an orphaned Chrome for Testing instance from a previous run is still alive on the same
    /// `user_data_dir`, tries to reconnect via `DevToolsActivePort` first (preserving LINE login!);
    /// otherwise terminates any stale lock holder and cleans `Singleton*` before launching fresh.
    pub async fn launch(opts: LaunchOptions) -> Result<Self> {
        fs::create_dir_all(&opts.user_data_dir)?;

        // 1. Try reconnecting to an already-running headless Chrome on this exact profile
        if let Some(reconnected) = try_reconnect_existing(&opts.user_data_dir).await {
            info!(
                "Reconnected to existing Chrome for Testing session on {}",
                opts.user_data_dir.display()
            );
            return Ok(reconnected);
        }

        // 2. Otherwise clean up any orphaned Chrome process / stale SingletonLock
        cleanup_orphaned_profile(&opts.user_data_dir).await;

        let ext_path_str = opts
            .extension_dir
            .canonicalize()
            .unwrap_or_else(|_| opts.extension_dir.clone())
            .to_string_lossy()
            .to_string();

        // The browser is driven through its debugging port, which Chromium opens on the loopback
        // address only and which refuses web pages (it checks the Origin and Host of a request).
        // Never add `remote-debugging-address` or `remote-allow-origins` here: either would let
        // other computers or any web page take over the logged-in LINE session.
        let mut builder = BrowserConfig::builder()
            .chrome_executable(&opts.chrome_executable)
            .user_data_dir(&opts.user_data_dir)
            .viewport(None)
            .request_timeout(REQUEST_TIMEOUT)
            .extension(&ext_path_str)
            .arg(format!("disable-extensions-except={ext_path_str}"))
            .arg("disable-background-timer-throttling")
            .arg("disable-backgrounding-occluded-windows")
            .arg("disable-renderer-backgrounding")
            .arg("no-first-run")
            .arg("no-default-browser-check");

        #[cfg(target_os = "linux")]
        if Path::new("/.dockerenv").exists()
            || Path::new("/run/.containerenv").exists()
            || std::env::var_os("GLB_CHROME_NO_SANDBOX").is_some()
        {
            // Unprivileged Docker containers lack user-namespace sandbox support unless granted
            // CAP_SYS_ADMIN; keep full OS sandbox on bare-metal desktops.
            builder = builder
                .no_sandbox()
                .arg("disable-dev-shm-usage")
                .arg("disable-gpu");
        }

        builder = match opts.window_mode {
            WindowMode::Headed => builder.with_head().window_size(1000, 720),
            WindowMode::HeadlessNew => builder.new_headless_mode().window_size(1000, 720),
            WindowMode::Offscreen => builder
                .with_head()
                .window_size(1000, 720)
                .arg("window-position=-32000,-32000"),
        };

        let config = builder
            .build()
            .map_err(|e| anyhow::anyhow!("Failed to build BrowserConfig: {e}"))?;

        info!(
            "Launching Chrome for Testing ({:?}) with profile {}...",
            opts.window_mode,
            opts.user_data_dir.display()
        );
        let (mut browser, handler) = Browser::launch(config)
            .await
            .context("Failed to launch Chrome for Testing via CDP")?;

        let handler_task = spawn_handler(handler);

        // Give Chrome a moment to register the unpacked extension service worker / targets
        tokio::time::sleep(Duration::from_millis(1500)).await;

        let extension_id = discover_line_extension_id(&mut browser, &opts.user_data_dir).await?;
        let extension_origin = format!("chrome-extension://{extension_id}");
        info!("Discovered active LINE extension origin: {extension_origin}");

        Ok(Self {
            browser,
            handler_task,
            extension_origin,
        })
    }

    /// Open (or reuse) the LINE extension's main UI page (`index.html`).
    pub async fn open_line_page(&self) -> Result<Page> {
        let index_url = format!("{}/index.html", self.extension_origin);

        if let Ok(pages) = self.browser.pages().await {
            for page in pages {
                if let Ok(Some(url)) = page.url().await
                    && url.starts_with(&self.extension_origin)
                {
                    info!("Reusing existing LINE extension tab: {url}");
                    return Ok(page);
                }
            }
        }

        info!("Opening LINE extension UI at {index_url} ...");
        let page = self
            .browser
            .new_page(&index_url)
            .await
            .with_context(|| format!("Failed to navigate to {index_url}"))?;

        // Wait up to 8s for LINE's React + LTSM sandbox to finish initializing and render UI
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Ok(eval) = page
                .evaluate("document.querySelectorAll('img, canvas, input, button').length")
                .await
                && let Ok(count) = eval.into_value::<u64>()
                && count > 0
            {
                // Give QR image / styles an extra moment to paint
                tokio::time::sleep(Duration::from_millis(800)).await;
                break;
            }
        }

        // Mark `isOpenedBefore: true` in chrome.storage.local so that if the user ever clicks
        // the LINE extension icon on the toolbar, `background.js` won't treat it as a legacy
        // migration and wipe IndexedDB / storage.
        let _ = page
            .evaluate(
                "if (typeof chrome !== 'undefined' && chrome.storage && chrome.storage.local) { chrome.storage.local.set({ isOpenedBefore: true }); }",
            )
            .await;

        Ok(page)
    }

    /// Capture a PNG screenshot of the LINE extension page (useful for QR code verification in M0).
    pub async fn save_screenshot(&self, page: &Page, out_path: &Path) -> Result<()> {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let png_bytes = page
            .screenshot(
                chromiumoxide::page::ScreenshotParams::builder()
                    .full_page(true)
                    .build(),
            )
            .await
            .context("Failed to take CDP screenshot of LINE extension page")?;
        fs::write(out_path, png_bytes)?;
        info!("Saved page screenshot to {}", out_path.display());
        Ok(())
    }

    /// Inspect the extension runtime state: IndexedDB databases/objectStores, localStorage keys,
    /// and top-level DOM structure (QR code presence, login form, or chat list / message nodes).
    pub async fn probe_runtime(&self, page: &Page) -> Result<ExtensionProbeReport> {
        let js = r#"
        (async () => {
            const idbInfo = [];
            if (window.indexedDB && typeof indexedDB.databases === 'function') {
                try {
                    const dbs = await indexedDB.databases();
                    for (const dbMeta of dbs) {
                        const entry = { name: dbMeta.name, version: dbMeta.version, stores: [] };
                        try {
                            const openReq = indexedDB.open(dbMeta.name);
                            const db = await new Promise((resolve, reject) => {
                                openReq.onsuccess = () => resolve(openReq.result);
                                openReq.onerror = () => reject(openReq.error);
                            });
                            entry.stores = Array.from(db.objectStoreNames);
                            db.close();
                        } catch (e) {
                            entry.error = String(e);
                        }
                        idbInfo.push(entry);
                    }
                } catch (e) {
                    idbInfo.push({ error: String(e) });
                }
            }

            const lsKeys = [];
            try {
                for (let i = 0; i < localStorage.length; i++) {
                    lsKeys.push(localStorage.key(i));
                }
            } catch (_) {}

            // Look for QR images / canvases, inputs, and data-* attributes to aid M0 selector mapping
            const imgs = Array.from(document.querySelectorAll('img, canvas')).map(el => ({
                tag: el.tagName.toLowerCase(),
                width: el.width || el.clientWidth,
                height: el.height || el.clientHeight,
                alt: el.getAttribute('alt'),
                className: el.className,
                srcPrefix: el.src ? el.src.slice(0, 48) : null,
            }));

            const dataAttrs = new Set();
            document.querySelectorAll('*').forEach(el => {
                for (const attr of el.attributes) {
                    if (attr.name.startsWith('data-')) {
                        dataAttrs.add(attr.name);
                    }
                }
            });

            return {
                current_url: location.href,
                title: document.title,
                indexed_db_databases: idbInfo,
                local_storage_keys: lsKeys,
                dom_summary: {
                    body_classes: document.body ? document.body.className : '',
                    element_count: document.querySelectorAll('*').length,
                    iframe_count: document.querySelectorAll('iframe').length,
                    visual_media: imgs.slice(0, 20),
                    data_attributes: Array.from(dataAttrs).slice(0, 50),
                    text_preview: document.body ? document.body.innerText.slice(0, 400) : '',
                }
            };
        })()
        "#;

        let eval = page
            .evaluate(js)
            .await
            .context("Failed to evaluate M0 runtime probe script on extension page")?;
        let raw: Value = eval
            .into_value()
            .context("Failed to deserialize M0 probe result")?;

        Ok(ExtensionProbeReport {
            extension_origin: self.extension_origin.clone(),
            current_url: raw["current_url"].as_str().unwrap_or_default().to_string(),
            title: raw["title"].as_str().unwrap_or_default().to_string(),
            indexed_db_databases: raw["indexed_db_databases"].clone(),
            local_storage_keys: serde_json::from_value(raw["local_storage_keys"].clone())
                .unwrap_or_default(),
            dom_summary: raw["dom_summary"].clone(),
        })
    }

    /// Dump sanitized DOM structure (tag names, classes, roles, data-* attributes, text lengths,
    /// without leaking actual personal message strings) for building selector rule packs.
    pub async fn dump_sanitized_dom(&self, page: &Page) -> Result<Value> {
        let js = r#"
        (() => {
            function walk(node, depth) {
                if (depth > 14 || !node || node.nodeType !== 1) return null;
                const attrs = {};
                for (const a of node.attributes) {
                    if (a.name === 'class' || a.name === 'role' || a.name.startsWith('data-') || a.name.startsWith('aria-')) {
                        attrs[a.name] = a.name === 'aria-label' ? `<len:${a.value.length}>` : a.value;
                    }
                }
                const directTextLen = Array.from(node.childNodes)
                    .filter(n => n.nodeType === 3)
                    .map(n => n.textContent.trim())
                    .join('').length;

                const children = [];
                for (const child of node.children) {
                    const c = walk(child, depth + 1);
                    if (c) children.push(c);
                    if (children.length >= 60) break;
                }
                return {
                    tag: node.tagName.toLowerCase(),
                    attrs,
                    text_len: directTextLen,
                    children,
                };
            }
            return walk(document.body, 0);
        })()
        "#;

        let eval = page.evaluate(js).await?;
        let val: Value = eval.into_value()?;
        Ok(val)
    }

    /// Close any open `chrome-extension://` UI tabs while keeping at least one `about:blank` tab
    /// alive so the background `--headless=new` browser preserves the `lct` session cookie with ~0% CPU.
    pub async fn park_idle(&self) -> Result<()> {
        let mut has_blank = false;
        if let Ok(pages) = self.browser.pages().await {
            for page in pages {
                if let Ok(Some(url)) = page.url().await
                    && (url == "about:blank" || url.starts_with("chrome://newtab"))
                {
                    has_blank = true;
                }
            }
        }
        if !has_blank {
            let _ = self.browser.new_page("about:blank").await;
        }
        if let Ok(pages) = self.browser.pages().await {
            for page in pages {
                if let Ok(Some(url)) = page.url().await
                    && url.starts_with(&self.extension_origin)
                {
                    let _ = page.close().await;
                }
            }
        }
        Ok(())
    }

    /// Persist LINE's own cookies (including session cookies such as `lct`) to `cookie_file`
    /// (owner-only `0600` on Unix) so login survives app and OS restarts.
    ///
    /// Cookies of other sites, which the browser picks up from link previews, are left out:
    /// they are not needed and are nobody's business to keep. A cookie's expiry time is kept, so
    /// that a saved copy does not outlive the cookie itself.
    pub async fn save_cookies(&self, cookie_file: &Path) -> Result<usize> {
        let cookies = self.browser.get_cookies().await?;
        let saved: Vec<Value> = cookies
            .into_iter()
            .filter(|c| is_line_cookie_domain(&c.domain))
            .map(|c| {
                let expires = c.expires;
                let mut p = CookieParam::new(c.name, c.value);
                p.domain = Some(c.domain);
                p.path = Some(c.path);
                p.secure = Some(c.secure);
                p.http_only = Some(c.http_only);
                p.same_site = c.same_site;
                let mut value = serde_json::to_value(&p)?;
                if expires > 0.0 {
                    value["expires"] = serde_json::json!(expires);
                }
                Ok(value)
            })
            .collect::<Result<_>>()?;
        let count = saved.len();
        write_private(cookie_file, serde_json::to_string(&saved)?.as_bytes())?;
        Ok(count)
    }

    /// Restore previously saved cookies into Chromium's cookie jar BEFORE opening `index.html`.
    pub async fn restore_cookies(&self, cookie_file: &Path) -> Result<usize> {
        if !cookie_file.exists() {
            return Ok(0);
        }
        let raw = fs::read_to_string(cookie_file)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |elapsed| elapsed.as_secs_f64());
        let params: Vec<CookieParam> = restorable_cookies(serde_json::from_str(&raw)?, now)
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()?;
        let count = params.len();
        if count > 0 {
            self.browser.set_cookies(params).await?;
        }
        Ok(count)
    }

    /// Configure Chrome via CDP to automatically save any triggered downloads (e.g. LINE File
    /// attachments) directly into `download_dir` without prompting.
    pub async fn configure_download_dir(&self, download_dir: &Path) -> Result<()> {
        fs::create_dir_all(download_dir)?;
        let abs = download_dir
            .canonicalize()
            .unwrap_or_else(|_| download_dir.to_path_buf());
        self.browser
            .execute(SetDownloadBehaviorParams {
                behavior: SetDownloadBehaviorBehavior::Allow,
                browser_context_id: None,
                download_path: Some(abs.to_string_lossy().to_string()),
                events_enabled: Some(false),
            })
            .await
            .context("Failed to set CDP download directory")?;
        Ok(())
    }

    /// Whether the browser still answers. It may have crashed or been closed by the user.
    pub async fn is_alive(&self) -> bool {
        !self.handler_task.is_finished()
            && tokio::time::timeout(Duration::from_secs(5), self.browser.version())
                .await
                .is_ok_and(|version| version.is_ok())
    }

    /// Close the browser, killing it if it does not exit in time.
    pub async fn close(mut self) {
        let graceful =
            async { self.browser.close().await.is_ok() && self.browser.wait().await.is_ok() };
        let closed = tokio::time::timeout(Duration::from_secs(5), graceful).await;
        if closed != Ok(true) {
            let _ = self.browser.kill().await;
        }
        self.handler_task.abort();
    }
}

fn spawn_handler(mut handler: Handler) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = handler.next().await {
            if let Err(err) = event {
                warn!("CDP handler stream warning: {err}");
            }
        }
    })
}

/// Sites whose cookies make up the LINE login.
const LINE_COOKIE_DOMAINS: [&str; 4] =
    ["line.me", "line-apps.com", "line.naver.jp", "linecorp.com"];

fn is_line_cookie_domain(domain: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    LINE_COOKIE_DOMAINS.iter().any(|line| {
        domain == *line
            || domain
                .strip_suffix(line)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// The saved cookies worth restoring: LINE's own (files written by older versions also hold
/// those of other sites) that have not expired at `now` (seconds since the Unix epoch).
fn restorable_cookies(saved: Vec<Value>, now: f64) -> Vec<Value> {
    saved
        .into_iter()
        .filter(|cookie| {
            let is_line = cookie["domain"].as_str().is_some_and(is_line_cookie_domain);
            let is_expired = cookie["expires"]
                .as_f64()
                .is_some_and(|at| at > 0.0 && at <= now);
            is_line && !is_expired
        })
        .collect()
}

/// Write a file that only the current user may read, from the very first byte.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Wait for the LINE extension to be running and return its ID.
///
/// The installed `manifest.json` always carries the publisher's `key`, so Chromium gives the
/// extension its official ID. Only that ID is accepted: the browser is never pointed at another
/// extension that happens to be loaded in the profile.
async fn discover_line_extension_id(
    browser: &mut Browser,
    _user_data_dir: &Path,
) -> Result<String> {
    let official = format!("chrome-extension://{}/", crate::crx::LINE_EXTENSION_ID);
    for _ in 0..10 {
        if let Ok(targets) = browser.fetch_targets().await
            && targets
                .iter()
                .any(|target| target.url.starts_with(&official))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Ok(crate::crx::LINE_EXTENSION_ID.to_string())
}

/// Attempt to reconnect to an already-running Chrome for Testing instance via its
/// `DevToolsActivePort` file so a previous logged-in LINE session is seamlessly reused.
async fn try_reconnect_existing(user_data_dir: &Path) -> Option<LineBrowserSession> {
    let port_file = user_data_dir.join("DevToolsActivePort");
    let raw = fs::read_to_string(&port_file).ok()?;
    let mut lines = raw.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let ws_path = lines.next()?.trim();
    if ws_path.is_empty() {
        return None;
    }
    let ws_url = format!("ws://127.0.0.1:{port}{ws_path}");
    let connect_fut = Browser::connect_with_config(
        ws_url,
        HandlerConfig {
            viewport: None,
            request_timeout: REQUEST_TIMEOUT,
            ..HandlerConfig::default()
        },
    );
    let (mut browser, handler) = tokio::time::timeout(Duration::from_secs(3), connect_fut)
        .await
        .ok()?
        .ok()?;

    let handler_task = spawn_handler(handler);

    let extension_id = discover_line_extension_id(&mut browser, user_data_dir)
        .await
        .ok()?;
    let extension_origin = format!("chrome-extension://{extension_id}");

    Some(LineBrowserSession {
        browser,
        handler_task,
        extension_origin,
    })
}

/// Terminate any orphaned Chrome process recorded in `SingletonLock` and remove stale lock files.
async fn cleanup_orphaned_profile(user_data_dir: &Path) {
    #[cfg(unix)]
    {
        let lock_path = user_data_dir.join("SingletonLock");
        if let Ok(target) = fs::read_link(&lock_path)
            && let Some(pid_str) = target.to_string_lossy().rsplit('-').next()
            && let Ok(pid) = pid_str.parse::<u32>()
            && is_chrome_on_profile(pid, user_data_dir)
        {
            info!("Cleaning up orphaned Chrome process (pid={pid}) holding SingletonLock...");
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
    }

    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let p = user_data_dir.join(name);
        if p.symlink_metadata().is_ok() {
            let _ = fs::remove_file(&p);
        }
    }
}

/// After a reboot the recorded process ID may belong to an unrelated program, so check that it
/// really is a browser using this profile before terminating it.
#[cfg(unix)]
fn is_chrome_on_profile(pid: u32, user_data_dir: &Path) -> bool {
    std::process::Command::new("ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).contains(&*user_data_dir.to_string_lossy())
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn stale_lock_does_not_kill_an_unrelated_process() {
        let dir = tempfile::tempdir().unwrap();
        let mut bystander = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let lock = dir.path().join("SingletonLock");
        std::os::unix::fs::symlink(format!("host-{}", bystander.id()), &lock).unwrap();

        cleanup_orphaned_profile(dir.path()).await;

        assert!(
            bystander.try_wait().unwrap().is_none(),
            "bystander was killed"
        );
        assert!(lock.symlink_metadata().is_err(), "stale lock remains");
        bystander.kill().unwrap();
        bystander.wait().unwrap();
    }

    #[test]
    fn only_unexpired_line_cookies_are_restored() {
        for domain in [
            "line-chrome-gw.line-apps.com",
            ".line.me",
            "access.line.me",
            "LINE.me",
        ] {
            assert!(is_line_cookie_domain(domain), "{domain}");
        }
        for domain in [
            ".example.com",
            "notline.me",
            "line.me.evil.example",
            "evilline-apps.com",
            "",
        ] {
            assert!(!is_line_cookie_domain(domain), "{domain}");
        }

        let saved = serde_json::json!([
            { "name": "lct", "value": "a", "domain": "line-chrome-gw.line-apps.com" },
            { "name": "tracker", "value": "b", "domain": ".example.com" },
            { "name": "old", "value": "c", "domain": ".line.me", "expires": 1000.0 },
            { "name": "fresh", "value": "d", "domain": ".line.me", "expires": 3000.0 },
        ]);
        let kept = restorable_cookies(serde_json::from_value(saved).unwrap(), 2000.0);
        let names: Vec<_> = kept.iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["lct", "fresh"]);
        // What is kept still reads back as cookies the browser accepts.
        let params: Vec<CookieParam> = kept
            .into_iter()
            .map(|c| serde_json::from_value(c).unwrap())
            .collect();
        assert_eq!(params.len(), 2);
    }

    #[test]
    fn session_files_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cookies.json");
        write_private(&path, b"secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
