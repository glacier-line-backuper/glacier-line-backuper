//! Which version of LINE is there to be read. A new one may show its chats differently, so the
//! backup looks twice after LINE was updated.

use crate::Device;
use std::process::Command;

/// The version of LINE, where it can be told; reading does not depend on it.
pub fn of(device: &Device) -> Option<String> {
    match device {
        Device::Android(serial) => {
            let adb = std::env::var("GLB_ADB").unwrap_or_else(|_| "adb".to_string());
            let mut command = Command::new(adb);
            if let Some(serial) = serial {
                command.args(["-s", serial]);
            }
            command.args(["shell", "dumpsys", "package", crate::android::LINE_PACKAGE]);
            in_package(&said(&mut command)?)
        }
        Device::Desktop => of_desktop(),
    }
}

fn said(command: &mut Command) -> Option<String> {
    let out = command.stdin(std::process::Stdio::null()).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// The version in what Android tells of a package. After an update of an app that came with
/// the device the version it came with is listed too, further down.
fn in_package(told: &str) -> Option<String> {
    told.lines()
        .find_map(|line| line.trim().strip_prefix("versionName="))
        .and_then(plain)
}

/// Only what looks like a version: digits and dots, a little more at most.
fn plain(text: &str) -> Option<String> {
    let version = text.trim();
    let fine = version.len() <= 40
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    fine.then(|| version.to_string())
}

#[cfg(target_os = "macos")]
fn of_desktop() -> Option<String> {
    // The LINE that runs, wherever it lies; its usual place where none does.
    let running = said(Command::new("/bin/ps").args(["-axo", "comm="])).and_then(|all| {
        all.lines()
            .find_map(|path| path.trim().strip_suffix("/Contents/MacOS/LINE"))
            .map(str::to_string)
    });
    let app = running.unwrap_or_else(|| "/Applications/LINE.app".to_string());
    said(Command::new("/usr/bin/defaults").args([
        "read",
        &format!("{app}/Contents/Info"),
        "CFBundleShortVersionString",
    ]))
    .as_deref()
    .and_then(plain)
}

#[cfg(windows)]
fn of_desktop() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ask = "$p = (Get-Process LINE -ErrorAction SilentlyContinue | Where-Object Path | \
               Select-Object -First 1).Path; \
               if ($p) { (Get-Item $p).VersionInfo.ProductVersion }";
    said(
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", ask])
            .creation_flags(CREATE_NO_WINDOW),
    )
    .as_deref()
    .and_then(plain)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn of_desktop() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_in_use_is_the_first_one_android_lists() {
        let told = "Packages:\n  Package [app] (1a2b):\n    versionCode=261200 minSdk=28\n    \
                    versionName=26.12.0\nHidden system packages:\n    versionName=14.1.2\n";
        assert_eq!(in_package(told).as_deref(), Some("26.12.0"));
        assert_eq!(in_package("Unable to find package"), None);
        assert_eq!(plain("26.7.0\n").as_deref(), Some("26.7.0"));
        assert_eq!(plain("not found"), None);
        assert_eq!(plain("1; rm"), None);
    }
}
