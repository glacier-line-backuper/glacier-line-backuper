//! Collector A: official LINE Chrome extension driven through the Chrome DevTools Protocol.

mod crx;
mod dom;
mod manager;
mod provision;
mod records;
mod rules;
mod schedule;
mod session;

pub use crx::LINE_EXTENSION_ID;
pub use manager::CollectorManager;
pub use provision::{ensure_chrome_for_testing, ensure_line_extension};
pub use rules::ChromeExtRulePack;
pub use session::{ExtensionProbeReport, LaunchOptions, LineBrowserSession, WindowMode};
