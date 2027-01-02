//! Reads chats from the LINE app that is signed in on this device.
//!
//! The reader is a program of its own, outside Glacier Line Backuper: it looks at LINE's screen
//! the way a screen reader does and hands what it read to the backup as chat transcripts. So a
//! change in LINE's app needs a new reader, not a new backup program, and each kind of device
//! (Mac, Windows, Android) is one small reader behind the same [`ui::Screen`].

pub mod android;
pub mod app;
pub mod check;
pub mod control;
pub mod files;
pub mod helper;
pub mod keep;
pub mod known;
pub mod line;
pub mod links;
pub mod ocr;
#[cfg(any(windows, target_os = "macos"))]
mod pieces;
pub mod plain;
pub mod sight;
pub mod ui;
mod unread;
pub mod vlm;

#[cfg(windows)]
pub mod cover;
#[cfg(windows)]
pub mod front;
#[cfg(target_os = "macos")]
pub mod macocr;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macpanel;
#[cfg(windows)]
pub mod windows;
// The part of it that needs no Windows is tested on every system.
#[cfg(all(test, not(windows)))]
#[path = "windows/looks.rs"]
mod looks;
#[cfg(windows)]
pub mod winocr;

use anyhow::Result;

/// Which LINE app to read.
#[derive(Debug, Clone, Default)]
pub enum Device {
    /// The LINE app of this computer.
    #[default]
    Desktop,
    /// LINE on an Android device reached through `adb`; the serial number if several are
    /// connected.
    Android(Option<String>),
}

/// Connect to a LINE app; with it comes the name its transcripts are marked with.
pub fn connect(device: &Device) -> Result<(Box<dyn ui::Screen>, &'static str)> {
    match device {
        Device::Android(serial) => Ok((
            Box::new(android::AndroidLine::connect(serial.clone())?),
            "line-android",
        )),
        Device::Desktop => connect_desktop(),
    }
}

/// The LINE app of this computer, read behind other windows: a Mac only. LINE for Windows is
/// read there as it is.
pub fn connect_behind() -> Result<(Box<dyn ui::Screen>, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        Ok((Box::new(macos::MacLine::connect()?.behind()?), "line-mac"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        connect_desktop()
    }
}

/// The LINE app of this computer.
pub fn connect_desktop() -> Result<(Box<dyn ui::Screen>, &'static str)> {
    #[cfg(target_os = "macos")]
    {
        Ok((Box::new(macos::MacLine::connect()?), "line-mac"))
    }
    #[cfg(windows)]
    {
        Ok((Box::new(windows::WinLine::connect()?), "line-windows"))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        anyhow::bail!(
            "LINE has no app for this system. Read LINE on an Android device instead (--android)"
        )
    }
}

/// The version `told` is, or the last part of a path that is one (LINE for Windows is in a
/// folder of that name).
pub fn version_in(told: &str) -> Option<String> {
    told.rsplit(['/', '\\'])
        .map(str::trim)
        .find(|part| {
            part.contains('.')
                && part.starts_with(|first: char| first.is_ascii_digit())
                && part.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
        .map(str::to_string)
}

/// Text with its letters and digits replaced, so that a screen can be shown for diagnosis
/// without showing what the chats say. Punctuation stays: it is what the formats are told by.
pub fn mask(text: &str) -> String {
    let mut out = String::new();
    let mut run = (' ', 0usize);
    for ch in text.chars() {
        let masked = if ch.is_numeric() {
            '9'
        } else if ch.is_alphabetic() {
            if (ch as u32) > 0x2E80 { '字' } else { 'x' }
        } else if ch == '\n' {
            '⏎'
        } else {
            ch
        };
        if masked == run.0 && matches!(masked, 'x' | '字') {
            run.1 += 1;
            if run.1 == 5 {
                out.push('…');
            }
            if run.1 >= 5 {
                continue;
            }
        } else {
            run = (masked, 1);
        }
        out.push(masked);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_version_is_found_in_what_a_system_tells() {
        let version = |told| super::version_in(told);
        assert_eq!(version("26.20.0"), Some("26.20.0".to_string()));
        assert_eq!(
            version(r"C:\apps\LINE\bin\9.8.0.3597\LINE.exe"),
            Some("9.8.0.3597".to_string())
        );
        assert_eq!(version(r"C:\apps\LINE\bin\current\LINE.exe"), None);
        assert_eq!(version(""), None);
    }
}
