//! Notices to the user's phone by way of ntfy: when automatic backups need them, and once a
//! week what was backed up.
//!
//! A notice tells that something is the matter and how much was backed up. It never names a
//! chat and never holds a word of one, nor what a failed run said: the topic may be kept by
//! someone else's server.

use super::line_version::Outcome;
use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Local};
use glb_model::{BackupSource, CollectorPhase};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// How many runs in a row must fail before a notice is sent: one failure passes by itself
/// more often than not.
const FAILURES_BEFORE_A_NOTICE: u32 = 2;
const WEEK: chrono::Duration = chrono::Duration::days(7);

/// What keeps automatic backups from working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// LINE is signed out, or not there to be read.
    SignedOut,
    /// Backups fail for another reason.
    Failing,
    /// LINE keeps every message it has loaded in memory, and there is hardly any left.
    LineFull,
    /// LINE was updated, and a chat that was read to try it out is not what the backup has.
    LineChanged,
}

/// One notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub title: String,
    pub text: String,
    /// Whether the phone should make itself heard for it.
    pub urgent: bool,
    /// The emoji ntfy shows with it, by its short name.
    pub tag: &'static str,
}

impl Notice {
    pub(crate) fn of(trouble: Trouble) -> Self {
        match trouble {
            Trouble::SignedOut => Self {
                title: "Glacier Line Backuper：LINE 已登出".into(),
                text:
                    "自動備份讀不到 LINE，可能已被登出或沒有開啟。請重新登入 LINE，備份會自動接續。"
                        .into(),
                urgent: true,
                tag: "warning",
            },
            Trouble::LineFull => Self {
                title: "Glacier Line Backuper：請重新啟動 LINE".into(),
                text: "LINE 的記憶體快用完了，這次備份提早結束。關閉 LINE 再打開後，備份會從停下的地方接續。"
                    .into(),
                urgent: false,
                tag: "arrows_counterclockwise",
            },
            Trouble::LineChanged => Self {
                title: "Glacier Line Backuper：LINE 更新後讀到的內容不對".into(),
                text: "LINE 更新了版本，試讀一個聊天的結果與備份不符，因此先停止從 LINE 備份，原有的備份沒有改動。請開啟 Glacier Line Backuper 查看。"
                    .into(),
                urgent: true,
                tag: "warning",
            },
            Trouble::Failing => Self {
                title: "Glacier Line Backuper：備份連續失敗".into(),
                text: "自動備份已連續失敗。請開啟 Glacier Line Backuper 查看原因。".into(),
                urgent: true,
                tag: "warning",
            },
        }
    }

    fn recovered() -> Self {
        Self {
            title: "Glacier Line Backuper：備份已恢復".into(),
            text: "自動備份恢復正常。".into(),
            urgent: false,
            tag: "white_check_mark",
        }
    }

    fn test() -> Self {
        Self {
            title: "Glacier Line Backuper：測試通知".into(),
            text: "收到這則通知，代表通知設定正確。".into(),
            urgent: false,
            tag: "bell",
        }
    }
}

/// Whether what a failed run of the reader said means that LINE is signed out or not open.
pub(crate) fn means_signed_out(error: &str) -> bool {
    let error = error.to_lowercase();
    [
        "sign in",
        "signed in",
        "signed out",
        "is not open",
        "log in",
        "logged out",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

/// The server and the topic of an ntfy address such as `https://ntfy.sh/a-name`.
pub(crate) fn topic_of(address: &str) -> Option<(reqwest::Url, String)> {
    let mut url = reqwest::Url::parse(address.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let topic = url
        .path_segments()?
        .rfind(|part| !part.is_empty())?
        .to_string();
    let parts: Vec<String> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    let folder = parts[..parts.len() - 1].join("/");
    url.set_path(&format!("/{folder}"));
    url.set_query(None);
    url.set_fragment(None);
    Some((url, topic))
}

/// Send a notice to an ntfy topic.
pub(crate) async fn send(address: &str, notice: &Notice) -> anyhow::Result<()> {
    let (server, topic) = topic_of(address).ok_or_else(|| {
        anyhow::anyhow!("The address for notices must look like https://ntfy.sh/a-name-of-your-own")
    })?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    client
        .post(server)
        .json(&serde_json::json!({
            "topic": topic,
            "title": notice.title,
            "message": notice.text,
            "priority": if notice.urgent { 4 } else { 3 },
            "tags": [notice.tag],
        }))
        .send()
        .await
        // The address is a secret of sorts: whoever knows the topic can read it.
        .map_err(|error| anyhow::anyhow!("{}", error.without_url()))?
        .error_for_status()
        .map_err(|error| anyhow::anyhow!("{}", error.without_url()))?;
    Ok(())
}

/// What the notices keep between runs of the program, next to the index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Week {
    /// When the week being counted began: when the last report was sent.
    pub since: Option<DateTime<FixedOffset>>,
    pub runs: u32,
    pub failed_runs: u32,
    pub messages: usize,
    pub files: usize,
}

impl Week {
    fn path(state: &AppState) -> PathBuf {
        state.store().index_path().with_file_name("notices.json")
    }

    fn read(state: &AppState) -> Self {
        std::fs::read(Self::path(state))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write(&self, state: &AppState) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = std::fs::write(Self::path(state), bytes);
        }
    }

    /// The report of the week, with when backups last worked.
    pub(crate) fn report(
        &self,
        last_success: Option<DateTime<FixedOffset>>,
        trouble: Option<Trouble>,
    ) -> Notice {
        let last = last_success.map_or_else(
            || "尚無".to_string(),
            |at| at.format("%m/%d %H:%M").to_string(),
        );
        let state = match trouble {
            None => "正常",
            Some(Trouble::SignedOut) => "LINE 已登出，需要重新登入",
            Some(Trouble::Failing) => "備份連續失敗，需要查看",
            Some(Trouble::LineFull) => "LINE 需要重新啟動",
            Some(Trouble::LineChanged) => "LINE 更新後讀到的內容不對，需要查看",
        };
        Notice {
            title: "Glacier Line Backuper：每週備份報告".into(),
            text: format!(
                "過去一週備份 {} 次（失敗 {} 次），新增訊息 {} 則、檔案 {} 個。\n最後成功備份：{last}\n目前狀態：{state}",
                self.runs, self.failed_runs, self.messages, self.files
            ),
            urgent: false,
            tag: "bar_chart",
        }
    }
}

/// What the watch remembers of the trouble it saw.
#[derive(Default)]
pub(crate) struct Seen {
    /// The run of the LINE app that was counted last, by when it ended.
    counted: Option<DateTime<FixedOffset>>,
    failures: u32,
    /// The trouble a notice was sent for and that is not over.
    told: Option<Trouble>,
}

impl Seen {
    /// Take in a run that ended. Whether it failed.
    pub(crate) fn count(&mut self, ended: DateTime<FixedOffset>, failed: bool) -> bool {
        if self.counted == Some(ended) {
            return false;
        }
        self.counted = Some(ended);
        self.failures = if failed { self.failures + 1 } else { 0 };
        true
    }

    /// The notice to send now that the trouble is this, if any.
    pub(crate) fn notice_for(&mut self, trouble: Option<Trouble>) -> Option<Notice> {
        if trouble == self.told {
            return None;
        }
        let before = std::mem::replace(&mut self.told, trouble);
        match trouble {
            Some(trouble) => Some(Notice::of(trouble)),
            None => before.map(|_| Notice::recovered()),
        }
    }

    /// The trouble of the LINE app, from what its last run said.
    pub(crate) fn trouble_of(&self, error: Option<&str>) -> Option<Trouble> {
        let error = error?;
        if means_signed_out(error) {
            Some(Trouble::SignedOut)
        } else {
            (self.failures >= FAILURES_BEFORE_A_NOTICE).then_some(Trouble::Failing)
        }
    }
}

/// Watch the automatic backups and send the notices they call for.
pub(crate) async fn watch(state: AppState) {
    let mut seen = Seen::default();
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let collector = state.collector().status();
        let config = collector.config;
        let now = Local::now().fixed_offset();
        let status = state.line_app.snapshot();
        let mut week = Week::read(&state);
        let mut changed = false;
        let mut trouble = None;

        if config.uses(BackupSource::LineApp) {
            if let Some(run) = status.run.as_ref().filter(|_| !status.running)
                && let Some(ended) = run.finished_at
                && seen.count(ended, run.error.is_some())
                && week.since.is_some_and(|since| ended > since)
            {
                week.runs += 1;
                week.failed_runs += u32::from(run.error.is_some());
                week.messages += run.messages_added;
                week.files += run.files_added;
                changed = true;
            }
            if !status.running {
                let changed_line = status
                    .run
                    .as_ref()
                    .and_then(|run| run.version_check.as_ref())
                    .is_some_and(|check| check.outcome == Outcome::Failed);
                trouble = seen
                    .trouble_of(status.run.as_ref().and_then(|run| run.error.as_deref()))
                    .filter(|_| !changed_line)
                    .or(changed_line.then_some(Trouble::LineChanged))
                    .or_else(|| {
                        let run = status.run.as_ref()?;
                        run.line_was_full.then_some(Trouble::LineFull)
                    });
            } else {
                trouble = seen.told;
            }
        }
        if trouble.is_none() && config.uses(BackupSource::ChromeExtension) {
            trouble = match collector.phase {
                CollectorPhase::SessionExpired => Some(Trouble::SignedOut),
                CollectorPhase::Error => Some(Trouble::Failing),
                _ => None,
            };
        }

        let address = config
            .ntfy_url
            .as_deref()
            .filter(|url| !url.trim().is_empty());
        // Only while backups are to run by themselves: one who backs up by hand sees it.
        let wanted = config.schedule_enabled && address.is_some();
        if wanted {
            if let Some(notice) = seen.notice_for(trouble)
                && let Some(address) = address
                && let Err(error) = send(address, &notice).await
            {
                tracing::warn!("A notice could not be sent: {error:#}");
            }
        } else {
            seen.told = None;
        }

        if week.since.is_none() {
            week.since = Some(now);
            changed = true;
        }
        if wanted
            && config.weekly_report
            && week.since.is_some_and(|since| now - since >= WEEK)
            && let Some(address) = address
        {
            match send(address, &week.report(status.last_success, trouble)).await {
                Ok(()) => {
                    week = Week {
                        since: Some(now),
                        ..Week::default()
                    };
                    changed = true;
                }
                Err(error) => tracing::warn!("The report of the week could not be sent: {error:#}"),
            }
        }
        if changed {
            week.write(&state);
        }
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct TestRequest {
    /// The address to try, where it is not saved yet.
    #[serde(default)]
    ntfy_url: Option<String>,
}

/// Send a notice to try the address out.
pub(crate) async fn test(
    State(state): State<AppState>,
    Json(req): Json<TestRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let address = req
        .ntfy_url
        .or(state.collector().status().config.ntfy_url)
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| {
            ApiError::from(anyhow::anyhow!("No address for notices is set")).into_bad_request()
        })?;
    send(&address, &Notice::test())
        .await
        .map_err(|error| ApiError::from(error).into_bad_request())?;
    Ok(Json(serde_json::json!({ "sent": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_gives_its_server_and_topic() {
        let (server, topic) = topic_of("https://ntfy.sh/my-backups").unwrap();
        assert_eq!(
            (server.as_str(), topic.as_str()),
            ("https://ntfy.sh/", "my-backups")
        );
        let (server, topic) = topic_of(" http://home.test:8080/ntfy/glb/ ").unwrap();
        assert_eq!(
            (server.as_str(), topic.as_str()),
            ("http://home.test:8080/ntfy", "glb")
        );
        assert!(topic_of("https://ntfy.sh/").is_none());
        assert!(topic_of("ftp://ntfy.sh/a").is_none());
        assert!(topic_of("my-backups").is_none());
    }

    #[test]
    fn a_reader_without_line_means_signed_out() {
        assert!(means_signed_out(
            "LINE's window is not open. Start LINE, sign in, and leave its window open"
        ));
        assert!(means_signed_out(
            "LINE's database of chats is not there. Is LINE signed in on the device?"
        ));
        assert!(!means_signed_out(
            "LINE did not open the chat that was asked for"
        ));
    }

    #[test]
    fn trouble_is_told_once_and_its_end_too() {
        let at = |minute| {
            DateTime::parse_from_rfc3339(&format!("2026-12-28T10:{minute:02}:00+08:00")).unwrap()
        };
        let mut seen = Seen::default();
        // One failed run is not told of, the second is, the third not again.
        assert!(seen.count(at(0), true));
        assert_eq!(seen.trouble_of(Some("something broke")), None);
        assert!(!seen.count(at(0), true), "the same run is counted once");
        seen.count(at(30), true);
        let trouble = seen.trouble_of(Some("something broke"));
        assert_eq!(trouble, Some(Trouble::Failing));
        assert_eq!(seen.notice_for(trouble), Some(Notice::of(Trouble::Failing)));
        assert_eq!(seen.notice_for(trouble), None);
        // Signed out is told of at once, in place of what was told before.
        let trouble = seen.trouble_of(Some("Is LINE signed in on the device?"));
        assert_eq!(
            seen.notice_for(trouble),
            Some(Notice::of(Trouble::SignedOut))
        );
        // A run that works ends it.
        seen.count(at(59), false);
        assert_eq!(
            seen.notice_for(seen.trouble_of(None)),
            Some(Notice::recovered())
        );
        assert_eq!(seen.notice_for(None), None);
    }

    #[test]
    fn a_report_tells_numbers_only() {
        let week = Week {
            since: None,
            runs: 12,
            failed_runs: 1,
            messages: 340,
            files: 25,
        };
        let report = week.report(None, Some(Trouble::SignedOut));
        assert!(report.text.contains("備份 12 次（失敗 1 次）"));
        assert!(report.text.contains("訊息 340 則、檔案 25 個"));
        assert!(report.text.contains("LINE 已登出"));
        assert!(!report.urgent);
    }
}
