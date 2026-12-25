//! Provision Chrome for Testing (CfT) and the official LINE Chrome extension at runtime.
//!
//! Neither binary nor extension is bundled inside GLB installers or repository, avoiding
//! redistribution issues while ensuring deterministic automation against a tested browser build.

use crate::crx::{LINE_EXTENSION_ID, extract_crx_bytes};
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::info;

const CFT_GOOD_VERSIONS_URL: &str = "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";
const MAX_CRX_DOWNLOAD_BYTES: usize = 80 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct CftResponse {
    channels: CftChannels,
}

#[derive(Debug, Deserialize)]
struct CftChannels {
    #[serde(rename = "Stable")]
    stable: CftChannel,
}

#[derive(Debug, Deserialize)]
struct CftChannel {
    version: String,
    downloads: CftDownloads,
}

#[derive(Debug, Deserialize)]
struct CftDownloads {
    chrome: Vec<CftArtifact>,
}

#[derive(Debug, Deserialize)]
struct CftArtifact {
    platform: String,
    url: String,
}

/// Detect the Chrome for Testing platform key for the current host OS and CPU architecture.
pub fn current_cft_platform() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("mac-arm64"),
        ("macos", "x86_64") => Ok("mac-x64"),
        ("windows", "x86_64") | ("windows", "aarch64") => Ok("win64"),
        ("linux", "x86_64") => Ok("linux64"),
        (os, arch) => bail!("Unsupported Chrome for Testing host platform: {os}/{arch}"),
    }
}

/// Return the expected Chrome binary path inside an extracted CfT directory.
pub fn cft_executable_path(cft_root: &Path, platform: &str) -> PathBuf {
    match platform {
        "mac-arm64" | "mac-x64" => cft_root
            .join(format!("chrome-{platform}"))
            .join("Google Chrome for Testing.app")
            .join("Contents")
            .join("MacOS")
            .join("Google Chrome for Testing"),
        "win64" => cft_root.join("chrome-win64").join("chrome.exe"),
        "linux64" => cft_root.join("chrome-linux64").join("chrome"),
        _ => cft_root.join("chrome"),
    }
}

/// Ensure Chrome for Testing is downloaded and extracted under `runtime_dir/cft/`.
/// Returns the path to the Chrome executable binary.
pub async fn ensure_chrome_for_testing(runtime_dir: &Path) -> Result<PathBuf> {
    let platform = current_cft_platform()?;
    let cft_dir = runtime_dir.join("cft");
    let exe_path = cft_executable_path(&cft_dir, platform);

    // `VERSION` is written last; without it an earlier extraction was interrupted.
    if exe_path.exists() && cft_dir.join("VERSION").exists() {
        info!(
            "Chrome for Testing already provisioned at {}",
            exe_path.display()
        );
        return Ok(exe_path);
    }

    fs::create_dir_all(&cft_dir)?;
    let client = http_client().build()?;

    info!("Querying Chrome for Testing Stable metadata for platform '{platform}'...");
    let meta: CftResponse = client
        .get(CFT_GOOD_VERSIONS_URL)
        .send()
        .await
        .context("Failed to fetch Chrome for Testing version metadata")?
        .error_for_status()?
        .json()
        .await
        .context("Failed to parse Chrome for Testing JSON metadata")?;

    let version = &meta.channels.stable.version;
    let artifact = meta
        .channels
        .stable
        .downloads
        .chrome
        .iter()
        .find(|a| a.platform == platform)
        .with_context(|| format!("No CfT download found for platform '{platform}'"))?;

    let zip_path = cft_dir.join(format!("chrome-{platform}-{version}.zip"));
    info!(
        "Downloading Chrome for Testing {version} from {} ...",
        artifact.url
    );
    download_to_file(&client, &artifact.url, &zip_path).await?;

    info!("Extracting Chrome for Testing archive...");
    extract_zip_preserving_unix_perms(&zip_path, &cft_dir)?;

    // Clean up zip archive after successful extraction
    let _ = fs::remove_file(&zip_path);

    // On macOS, clear quarantine attribute if present so Gatekeeper does not block execution
    #[cfg(target_os = "macos")]
    {
        let app_bundle = cft_dir
            .join(format!("chrome-{platform}"))
            .join("Google Chrome for Testing.app");
        let _ = std::process::Command::new("xattr")
            .args(["-cr"])
            .arg(&app_bundle)
            .status();
    }

    if !exe_path.exists() {
        bail!(
            "Chrome for Testing extraction completed, but binary not found at {}",
            exe_path.display()
        );
    }

    fs::write(cft_dir.join("VERSION"), version)?;
    info!(
        "Chrome for Testing {version} ready at {}",
        exe_path.display()
    );
    Ok(exe_path)
}

/// Ensure the official LINE Chrome extension is downloaded from Chrome Web Store and unpacked
/// under `runtime_dir/extensions/line/`. Returns the unpacked extension directory path.
pub async fn ensure_line_extension(runtime_dir: &Path, force_refresh: bool) -> Result<PathBuf> {
    let ext_dir = runtime_dir.join("extensions").join("line");
    let manifest_path = ext_dir.join("manifest.json");

    if manifest_path.exists() && !force_refresh {
        info!("LINE extension already unpacked at {}", ext_dir.display());
        return Ok(ext_dir);
    }

    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0.0.0&acceptformat=crx2,crx3&x=id%3D{LINE_EXTENSION_ID}%26installsource%3Dondemand%26uc"
    );

    info!("Downloading LINE extension ({LINE_EXTENSION_ID}) from Chrome Web Store...");
    let client = http_client()
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()?;

    let mut resp = client
        .get(&url)
        .send()
        .await
        .context("Failed to request LINE CRX from Chrome Web Store")?
        .error_for_status()
        .context("Chrome Web Store returned error status for CRX download")?;

    if let Some(len) = resp.content_length()
        && len > MAX_CRX_DOWNLOAD_BYTES as u64
    {
        bail!("CRX download size ({len} bytes) exceeds safety limit");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("Failed while streaming CRX response body")?
    {
        if bytes.len() + chunk.len() > MAX_CRX_DOWNLOAD_BYTES {
            bail!("CRX download stream exceeded {MAX_CRX_DOWNLOAD_BYTES} bytes");
        }
        bytes.extend_from_slice(&chunk);
    }
    info!(
        "Downloaded CRX payload ({} bytes), verifying signature & unpacking...",
        bytes.len()
    );

    let version = extract_crx_bytes(&bytes, &ext_dir, Some(LINE_EXTENSION_ID))?;
    info!(
        "Unpacked LINE extension v{version} to {}",
        ext_dir.display()
    );

    Ok(ext_dir)
}

/// Large downloads may take long in total, but must keep making progress.
fn http_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
}

async fn download_to_file(client: &reqwest::Client, url: &str, dest: &Path) -> Result<()> {
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?
        .error_for_status()?;

    let total = resp.content_length();
    let mut file = fs::File::create(dest)?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_logged_mb: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;
        let mb = downloaded / (1024 * 1024);
        if mb >= last_logged_mb + 25 {
            last_logged_mb = mb;
            if let Some(total_bytes) = total {
                info!(
                    "  downloaded {} MB / {} MB",
                    mb,
                    total_bytes / (1024 * 1024)
                );
            } else {
                info!("  downloaded {} MB", mb);
            }
        }
    }
    file.flush()?;
    Ok(())
}

fn extract_zip_preserving_unix_perms(zip_path: &Path, dest_dir: &Path) -> Result<()> {
    // On macOS / Linux, system `unzip` preserves symlinks inside `.app` frameworks cleanly
    // (macOS `.app` bundles rely heavily on Framework symlinks which naive zip extraction can break).
    #[cfg(unix)]
    {
        let status = std::process::Command::new("unzip")
            .args(["-q", "-o"])
            .arg(zip_path)
            .arg("-d")
            .arg(dest_dir)
            .status();
        if let Ok(s) = status
            && s.success()
        {
            return Ok(());
        }
    }

    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    archive.extract(dest_dir)?;
    Ok(())
}
