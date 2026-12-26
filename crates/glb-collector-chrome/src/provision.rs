//! Provision Chrome for Testing (CfT) and the official LINE Chrome extension at runtime.
//!
//! Neither binary nor extension is bundled inside GLB installers or repository, avoiding
//! redistribution issues while ensuring deterministic automation against a tested browser build.

use crate::crx::{LINE_EXTENSION_ID, extract_crx_bytes, verify_unpacked_extension};
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

const CFT_GOOD_VERSIONS_URL: &str = "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";
const MAX_CRX_DOWNLOAD_BYTES: usize = 80 * 1024 * 1024;
/// The only place Chrome for Testing is downloaded from.
const CFT_DOWNLOAD_BASE: &str = "https://storage.googleapis.com/chrome-for-testing-public";
/// A Chrome for Testing archive is a few hundred megabytes; anything far beyond is not one.
const MAX_CFT_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
/// How long an installed LINE extension is used before a newer version is looked for.
const EXTENSION_REFRESH_AFTER: Duration = Duration::from_secs(14 * 24 * 60 * 60);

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
}

/// Build the download address from the version alone. The address in the metadata is not used:
/// whoever can alter the metadata must not be able to point the download at another server.
fn cft_download_url(version: &str, platform: &str) -> Result<String> {
    let is_version = !version.is_empty()
        && version.len() <= 32
        && version.split('.').count() == 4
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !is_version {
        bail!("Unexpected Chrome for Testing version: {version:?}");
    }
    Ok(format!(
        "{CFT_DOWNLOAD_BASE}/{version}/{platform}/chrome-{platform}.zip"
    ))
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
    let url = cft_download_url(version, platform)?;

    let zip_path = cft_dir.join(format!("chrome-{platform}-{version}.zip"));
    info!("Downloading Chrome for Testing {version} from {url} ...");
    // No redirects: the archive must come from the address above and nowhere else.
    let download_client = http_client()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .build()?;
    if let Err(err) = download_to_file(&download_client, &url, &zip_path).await {
        let _ = fs::remove_file(&zip_path);
        return Err(err);
    }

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

/// Ensure the official LINE Chrome extension is unpacked under `runtime_dir/extensions/line/`
/// and return that folder.
///
/// The signed package from the Chrome Web Store is kept next to it. Before every use the
/// signature is checked again and the folder is compared with the package file by file, so a
/// change made to the unpacked files after installation is noticed and undone. A package older
/// than two weeks is replaced by the current one; if that fails, the verified one stays in use.
pub async fn ensure_line_extension(runtime_dir: &Path, force_refresh: bool) -> Result<PathBuf> {
    let ext_dir = runtime_dir.join("extensions").join("line");
    let package_path = runtime_dir.join("extensions").join("line.crx");

    let stored = fs::read(&package_path).ok().filter(|bytes| {
        crate::crx::parse_crx(bytes, Some(LINE_EXTENSION_ID))
            .inspect_err(|err| warn!("Stored LINE extension package is not valid: {err:#}"))
            .is_ok()
    });
    let is_due = fs::metadata(&package_path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_none_or(|age| age >= EXTENSION_REFRESH_AFTER);

    let package = match stored {
        Some(bytes) if !force_refresh && !is_due => bytes,
        stored => match download_line_extension_package().await {
            Ok(bytes) => {
                write_package(&package_path, &bytes)?;
                bytes
            }
            Err(err) => {
                // Without any verified package there is nothing safe to load.
                let Some(bytes) = stored.filter(|_| !force_refresh) else {
                    return Err(err);
                };
                warn!("Could not update the LINE extension, keeping the installed one: {err:#}");
                bytes
            }
        },
    };

    match verify_unpacked_extension(&package, &ext_dir, LINE_EXTENSION_ID) {
        Ok(version) => info!(
            "LINE extension v{version} verified at {}",
            ext_dir.display()
        ),
        Err(reason) => {
            if ext_dir.exists() {
                warn!("Reinstalling the LINE extension from its signed package: {reason:#}");
            }
            let version = extract_crx_bytes(&package, &ext_dir, Some(LINE_EXTENSION_ID))?;
            info!(
                "Unpacked LINE extension v{version} to {}",
                ext_dir.display()
            );
        }
    }
    Ok(ext_dir)
}

fn write_package(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("crx.partial");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).with_context(|| {
        format!(
            "Failed to store the extension package at {}",
            path.display()
        )
    })
}

/// Download the LINE extension package from the Chrome Web Store and check its signature.
async fn download_line_extension_package() -> Result<Vec<u8>> {
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0.0.0&acceptformat=crx2,crx3&x=id%3D{LINE_EXTENSION_ID}%26installsource%3Dondemand%26uc"
    );

    info!("Downloading LINE extension ({LINE_EXTENSION_ID}) from Chrome Web Store...");
    let client = http_client()
        .https_only(true)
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
        "Downloaded CRX payload ({} bytes), verifying signature...",
        bytes.len()
    );
    crate::crx::parse_crx(&bytes, Some(LINE_EXTENSION_ID))?;
    Ok(bytes)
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
    if total.is_some_and(|len| len > MAX_CFT_DOWNLOAD_BYTES) {
        bail!("Download of {url} is larger than expected");
    }
    let mut file = fs::File::create(dest)?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_logged_mb: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;
        if downloaded > MAX_CFT_DOWNLOAD_BYTES {
            bail!("Download of {url} is larger than expected");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_download_address_comes_from_a_plain_version_only() {
        assert_eq!(
            cft_download_url("159.0.8154.112", "mac-arm64").unwrap(),
            "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/mac-arm64/chrome-mac-arm64.zip"
        );
        for version in [
            "",
            "159.0.8154",
            "159.0.8154.x",
            "1.2.3.4/../../evil",
            "1.2.3.4?x=1",
            "1..3.4",
        ] {
            assert!(cft_download_url(version, "linux64").is_err(), "{version}");
        }
    }
}
