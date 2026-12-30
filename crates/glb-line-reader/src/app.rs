//! Chats a phone read by itself: the transcripts the Android app of the aletsch reader writes
//! (`aletsch-transcript/1` and `/2`), taken over as a source of their own.

use crate::line::{Ended, FORMAT, Line, Transcript};
use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use serde::Deserialize;

const FIRST: &str = "aletsch-transcript/1";
const SECOND: &str = "aletsch-transcript/2";

#[derive(Deserialize)]
struct Told {
    format: String,
    #[serde(default)]
    source: String,
    title: String,
    #[serde(default)]
    reached_start: bool,
    ended: Option<String>,
    read_back_to: Option<NaiveDate>,
    #[serde(default)]
    gaps: usize,
    kind: Option<crate::plain::ChatKind>,
    lines: Vec<ToldLine>,
}

#[derive(Deserialize)]
struct ToldLine {
    date: NaiveDate,
    time: Option<String>,
    sender: Option<String>,
    text: String,
    seen: Option<u8>,
    #[serde(default)]
    cut: bool,
}

/// Whether this is a time as the transcripts write one.
fn a_time(time: &str) -> bool {
    time.len() == 5 && chrono::NaiveTime::parse_from_str(time, "%H:%M").is_ok()
}

/// Take a transcript over. What it does not say stays unsaid: a chat that was not read to its
/// beginning, or has places that could not be joined, is handed on as just that.
pub fn transcript(bytes: &[u8]) -> Result<Transcript> {
    // A file that went through an editor may begin with a mark of its encoding.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let told: Told =
        serde_json::from_slice(bytes).context("this is not a transcript of the Android app")?;
    let first = match told.format.as_str() {
        FIRST => true,
        SECOND => false,
        other => bail!("a transcript of the form {other:?} is not known here"),
    };
    let mut lines = Vec::with_capacity(told.lines.len());
    for (at, line) in told.lines.into_iter().enumerate() {
        // The first form gave a notice the time of the message before it: LINE shows none.
        let time = line.time.filter(|_| !(first && line.sender.is_none()));
        if time.as_deref().is_some_and(|time| !a_time(time)) {
            bail!("line {} has a time that is none", at + 1);
        }
        if line.sender.is_some() && time.is_none() {
            bail!("line {} is a message without a time", at + 1);
        }
        lines.push(Line {
            kind: crate::line::kind_of(line.sender.as_deref(), &line.text),
            date: line.date,
            time,
            sender: line.sender,
            text: line.text,
            seen: line.seen,
            cut: line.cut,
            ..Line::default()
        });
    }
    if lines.windows(2).any(|two| two[0].date > two[1].date) {
        bail!("the days of this transcript are not in order");
    }
    let ended = told
        .ended
        .and_then(|word| serde_json::from_value(word.into()).ok())
        .unwrap_or(if told.reached_start {
            Ended::Beginning
        } else {
            Ended::Unknown
        });
    // Both have to say so: a chat is not called whole on one of two words.
    let whole = told.reached_start && ended == Ended::Beginning;
    Ok(Transcript {
        format: FORMAT,
        source: match told.source.as_str() {
            "" => "line-android-app".to_string(),
            _ => told.source,
        },
        method: "app",
        title: told.title,
        reached_start: whole,
        ended: if !whole && ended == Ended::Beginning {
            Ended::Unknown
        } else {
            ended
        },
        read_back_to: if whole {
            None
        } else {
            told.read_back_to.or(lines.first().map(|line| line.date))
        },
        gaps: told.gaps,
        kind: told.kind,
        lines,
        ..Transcript::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(format: &str, head: &str, lines: &str) -> Result<Transcript> {
        transcript(
            format!(
                r#"{{"format":"{format}","source":"line-android-app","title":"讀書會",{head}"lines":[{lines}]}}"#
            )
            .as_bytes(),
        )
    }

    const TWO: &str = r#"{"date":"2026-03-13","time":"21:04","sender":"小安","text":"明天見"},
        {"date":"2026-03-13","time":"21:04","text":"小安已收回訊息"},
        {"date":"2026-03-14","time":"08:00","sender":"","text":"[貼圖]"}"#;

    #[test]
    fn the_first_form_gave_notices_a_time_line_does_not_show() {
        let read = taken(FIRST, r#""reached_start":false,"gaps":1,"#, TWO).unwrap();
        assert_eq!(read.lines[0].time.as_deref(), Some("21:04"));
        assert_eq!(read.lines[1].time, None);
        assert_eq!(read.lines[1].kind, Some("notice"));
        assert_eq!(read.lines[2].kind, Some("sticker"));
        // Why it ended the first form does not say, and nothing is made up.
        assert_eq!((read.ended, read.gaps), (Ended::Unknown, 1));
        assert_eq!(read.read_back_to, NaiveDate::from_ymd_opt(2026, 3, 13));
        assert_eq!((read.method, read.format), ("app", FORMAT));
    }

    #[test]
    fn the_second_form_says_why_it_ended() {
        let head = r#""reached_start":false,"ended":"lines","read_back_to":"2026-03-13","gaps":0,"#;
        assert_eq!(taken(SECOND, head, TWO).unwrap().ended, Ended::Lines);
        let head = r#""reached_start":true,"ended":"beginning","gaps":0,"#;
        let read = taken(SECOND, head, TWO).unwrap();
        assert!(read.reached_start && read.read_back_to.is_none());
        // A word of a later version is no reason to refuse a chat, nor to call it whole.
        let head = r#""reached_start":true,"ended":"by the moon","gaps":0,"#;
        assert_eq!(taken(SECOND, head, TWO).unwrap().ended, Ended::Beginning);
        let head = r#""reached_start":true,"ended":"left","gaps":0,"#;
        assert!(!taken(SECOND, head, TWO).unwrap().reached_start);
    }

    #[test]
    fn what_is_no_such_transcript_is_refused() {
        assert!(transcript(b"[LINE] text").is_err());
        assert!(taken("aletsch-transcript/9", "", TWO).is_err());
        let no_time = r#"{"date":"2026-03-13","sender":"A","text":"x"}"#;
        assert!(taken(SECOND, "", no_time).is_err());
        let odd = r#"{"date":"2026-03-13","time":"9 Uhr","sender":"A","text":"x"}"#;
        assert!(taken(SECOND, "", odd).is_err());
        let turned = r#"{"date":"2026-03-14","text":"b"},{"date":"2026-03-13","text":"a"}"#;
        assert!(taken(SECOND, "", turned).is_err());
    }
}
