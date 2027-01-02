//! Standalone, offline-capable HTML static viewer exporter for a backed-up LINE chat room.
//! Supports left/right LINE-style conversation bubbles (`self_sender`), reply quote blocks,
//! unsent preservation badges, and both single-file Base64 inline media and ZIP relative media paths.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_model::{
    ChatInfo, Keepsakes, KeptItem, MediaAttachment, MessageRecord, MessageType, Reading,
    ReadingMethod, ReadingPlatform, guess_mime_from_filename,
};
use std::fmt::Write;

const MAX_INLINE_IMAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum HtmlMediaMode<'a> {
    /// Embed images <= 8 MB as `data:` URIs so a single `.html` file works standalone.
    InlineBase64 {
        read_media: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    },
    /// Link to relative `media/...` or `stickers/...` paths (used inside `.zip` archives).
    RelativePaths,
}

pub(crate) fn render_chat_html(
    chat: &ChatInfo,
    messages: &[MessageRecord],
    kept: &Keepsakes,
    self_sender: Option<&str>,
    mode: HtmlMediaMode<'_>,
) -> String {
    let mut html = String::with_capacity(16_384 + messages.len() * 380);
    let self_name = self_sender.map(str::trim).filter(|s| !s.is_empty());

    let title_esc = escape_html(&chat.title);
    let _ = write!(
        html,
        r#"<!DOCTYPE html>
<html lang="zh-Hant">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title_esc} — Glacier Line Backuper</title>
<style>
:root {{
  --bg: #e8eef5;
  --panel: #ffffff;
  --bubble: #ffffff;
  --bubble-self: #d9fdd3;
  --bubble-self-border: #bbf7d0;
  --text: #0f172a;
  --muted: #64748b;
  --border: #e2e8f0;
  --badge: #e0f2fe;
  --badge-text: #0369a1;
  --unsent-bg: #fef3c7;
  --unsent-text: #b45309;
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    --bg: #0f172a;
    --panel: #131c2e;
    --bubble: #1e293b;
    --bubble-self: #064e3b;
    --bubble-self-border: #047857;
    --text: #f1f5f9;
    --muted: #94a3b8;
    --border: #334155;
    --badge: #0c4a6e;
    --badge-text: #bae6fd;
    --unsent-bg: rgba(245, 158, 11, 0.2);
    --unsent-text: #fcd34d;
  }}
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang TC", "Noto Sans TC", sans-serif;
  background: var(--bg);
  color: var(--text);
}}
header {{
  position: sticky;
  top: 0;
  z-index: 10;
  background: var(--panel);
  border-bottom: 1px solid var(--border);
  padding: 14px 20px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}}
header h1 {{ margin: 0; font-size: 18px; }}
.meta {{ font-size: 13px; color: var(--muted); }}
#filter {{
  padding: 8px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  min-width: 240px;
  font-size: 14px;
}}
main {{
  max-width: 820px;
  margin: 0 auto;
  padding: 20px 16px 60px;
}}
.date-divider {{
  text-align: center;
  margin: 22px 0 14px;
}}
.date-divider span {{
  background: rgba(100, 116, 139, 0.18);
  color: var(--muted);
  font-size: 12px;
  padding: 4px 12px;
  border-radius: 999px;
}}
.msg {{
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  margin-bottom: 12px;
}}
.msg.self {{
  align-items: flex-end;
}}
.msg-header {{
  font-size: 12px;
  color: var(--muted);
  margin-bottom: 4px;
  display: flex;
  gap: 8px;
  align-items: baseline;
}}
.sender {{ font-weight: 600; color: var(--text); }}
.bubble {{
  display: inline-block;
  max-width: 82%;
  background: var(--bubble);
  border: 1px solid var(--border);
  border-radius: 16px;
  border-top-left-radius: 4px;
  padding: 10px 14px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  font-size: 14px;
}}
.msg.self .bubble {{
  background: var(--bubble-self);
  border-color: var(--bubble-self-border);
  border-top-left-radius: 16px;
  border-top-right-radius: 4px;
}}
.bubble img, .bubble video {{
  display: block;
  max-width: 340px;
  max-height: 380px;
  border-radius: 10px;
  margin-bottom: 6px;
}}
.reply-quote {{
  font-size: 12px;
  color: var(--muted);
  border-left: 3px solid #38bdf8;
  padding: 4px 8px;
  margin-bottom: 6px;
  background: rgba(148, 163, 184, 0.12);
  border-radius: 4px;
}}
.unsent-badge {{
  display: inline-block;
  font-size: 11px;
  padding: 1px 7px;
  border-radius: 6px;
  background: var(--unsent-bg);
  color: var(--unsent-text);
  font-weight: 600;
}}
.type-badge {{
  display: inline-block;
  font-size: 11px;
  padding: 2px 8px;
  border-radius: 6px;
  background: var(--badge);
  color: var(--badge-text);
  margin-right: 6px;
  font-weight: 600;
}}
.file-link {{
  display: inline-block;
  margin-top: 4px;
  color: #0284c7;
  text-decoration: none;
  font-weight: 600;
}}
.readings {{
  font-size: 12px;
  color: var(--muted);
  margin-top: 4px;
  max-width: 82%;
}}
.readings summary {{ cursor: pointer; }}
.readings div {{ white-space: pre-wrap; word-break: break-word; margin: 4px 0; }}
.kept {{ margin: 28px 0 12px; }}
.kept h2 {{ font-size: 16px; }}
.kept .bubble {{ max-width: 100%; }}
.kept-items {{ display: flex; flex-wrap: wrap; gap: 8px; }}
.kept-items img, .kept-items video {{ max-width: 180px; max-height: 180px; border-radius: 8px; }}
.meta a {{ color: #0284c7; }}
.system-msg {{
  align-items: center;
  text-align: center;
  font-size: 12px;
  color: var(--muted);
  margin: 10px 0;
}}
</style>
</head>
<body>
<header>
  <div>
    <h1>{title_esc}</h1>
    <div class="meta">共 {count} 則訊息 · 成員 {members} 人 · 由 Glacier Line Backuper 匯出{kept_link}</div>
  </div>
  <input id="filter" type="search" placeholder="在此對話中搜尋關鍵字..." oninput="filterMsgs(this.value)" />
</header>
<main id="chat">
"#,
        count = messages.len(),
        members = chat.members.len(),
        kept_link = if *kept == Keepsakes::default() {
            String::new()
        } else {
            let (albums, notes) = (kept.albums.len(), kept.notes.len());
            format!(r##" · <a href="#kept">相簿 {albums} 本、記事本 {notes} 則</a>"##)
        },
    );

    let by_id: std::collections::HashMap<&str, &MessageRecord> =
        messages.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut last_date = String::new();
    for m in messages {
        let d = m.timestamp.format("%Y-%m-%d").to_string();
        if d != last_date {
            let _ = writeln!(html, r#"<div class="date-divider"><span>{d}</span></div>"#);
            last_date = d;
        }

        let time_str = if !m.time_is_told() {
            // No source said when.
            "--:--".to_string()
        } else {
            match m.timestamp_precision {
                glb_model::TimestampPrecision::Minute => m.timestamp.format("%H:%M").to_string(),
                _ => m.timestamp.format("%H:%M:%S").to_string(),
            }
        };

        let body_esc = escape_html(m.text.as_deref().unwrap_or(""));

        if m.msg_type == MessageType::System {
            let _ = writeln!(
                html,
                r#"<div class="msg system-msg" data-q="{q}">{time_str} · {body_esc}</div>"#,
                q = escape_attr(&m.text.as_deref().unwrap_or("").to_lowercase()),
            );
            continue;
        }

        let trimmed_sender = m.sender.display_name.trim();
        let is_self = self_name.is_some_and(|me| me == trimmed_sender || trimmed_sender == "本人");
        let sender_esc = if m.sender_is_told() {
            escape_html(&m.sender.display_name)
        } else {
            "未知的傳送者".to_string()
        };

        let resolved_reply = m
            .reply_to
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .and_then(|r| {
                if r.starts_with("line_") {
                    by_id.get(r).map(|orig| {
                        format!(
                            "{}: {}",
                            orig.sender.display_name,
                            orig.text
                                .as_deref()
                                .unwrap_or_else(|| orig.msg_type.as_str())
                        )
                    })
                } else {
                    Some(r.to_string())
                }
            });
        let reply_html = resolved_reply
            .as_deref()
            .map(|r| format!(r#"<div class="reply-quote">↩ {}</div>"#, escape_html(r)))
            .unwrap_or_default();

        let media_html = m
            .media
            .as_ref()
            .and_then(|att| render_media_tag(mode, att, m.msg_type))
            .unwrap_or_default();

        let badge = if !media_html.is_empty() {
            ""
        } else {
            match m.msg_type {
                MessageType::Text => "",
                MessageType::Image => r#"<span class="type-badge">圖片</span>"#,
                MessageType::Video => r#"<span class="type-badge">影片</span>"#,
                MessageType::Gif => r#"<span class="type-badge">GIF</span>"#,
                MessageType::Sticker => r#"<span class="type-badge">貼圖</span>"#,
                MessageType::File => r#"<span class="type-badge">檔案</span>"#,
                MessageType::Audio => r#"<span class="type-badge">語音</span>"#,
                MessageType::Location => r#"<span class="type-badge">位置</span>"#,
                MessageType::System | MessageType::Unknown => {
                    r#"<span class="type-badge">訊息</span>"#
                }
            }
        };

        let unsent_html = if m.unsent {
            r#"<span class="unsent-badge">⚠️ 已收回（已保留原內容）</span>"#
        } else {
            ""
        };

        let readings_html = render_readings(m);
        let search_blob = format!(
            "{} {} {}",
            m.sender.display_name.to_lowercase(),
            m.text.as_deref().unwrap_or("").to_lowercase(),
            m.reply_to.as_deref().unwrap_or("").to_lowercase()
        );
        let self_cls = if is_self { " self" } else { "" };
        let header_html = if is_self {
            format!(
                r#"{unsent_html}<span>{time_str}</span><span>#{seq}</span>"#,
                seq = m.seq
            )
        } else {
            format!(
                r#"<span class="sender">{sender_esc}</span><span>{time_str}</span><span>#{seq}</span>{unsent_html}"#,
                seq = m.seq
            )
        };

        let _ = writeln!(
            html,
            r#"<div class="msg{self_cls}" data-q="{q}"><div class="msg-header">{header_html}</div><div class="bubble">{reply_html}{media_html}{badge}{body_esc}</div>{readings_html}</div>"#,
            q = escape_attr(&search_blob),
        );
    }

    render_keepsakes(&mut html, kept, mode);
    html.push_str(
        r#"</main>
<script>
function filterMsgs(q) {
  const needle = q.trim().toLowerCase();
  const nodes = document.querySelectorAll('.msg');
  for (const el of nodes) {
    if (!needle) {
      el.style.display = '';
    } else {
      const hay = el.getAttribute('data-q') || '';
      el.style.display = hay.includes(needle) ? '' : 'none';
    }
  }
}
</script>
</body>
</html>
"#,
    );

    html
}

/// The albums and notes, after the messages. In a page that stands alone an album is only named:
/// all its photos in one file would be too much for a browser.
fn render_keepsakes(html: &mut String, kept: &Keepsakes, mode: HtmlMediaMode<'_>) {
    if *kept == Keepsakes::default() {
        return;
    }
    let gone = |gone: bool| match gone {
        true => r#" <span class="unsent-badge">LINE 已不再顯示（已保留）</span>"#,
        false => "",
    };
    let items = |html: &mut String, items: &[KeptItem]| {
        html.push_str(r#"<div class="kept-items">"#);
        for item in items {
            let media = MediaAttachment {
                more: Default::default(),
                path: item.path.clone(),
                mime: item.mime.clone(),
                size: Some(item.size),
                sha256: None,
            };
            let tag = render_media_tag(mode, &media, MessageType::File).unwrap_or_default();
            let _ = write!(html, "<div>{tag}{}</div>", gone(item.gone_since.is_some()));
        }
        html.push_str("</div>");
    };
    html.push_str(r#"<section id="kept">"#);
    for album in &kept.albums {
        let _ = write!(
            html,
            r#"<div class="kept"><h2>相簿：{}{}</h2><div class="meta">{} 個項目</div>"#,
            escape_html(&album.name),
            gone(album.gone_since.is_some()),
            album.items.len()
        );
        match mode {
            HtmlMediaMode::RelativePaths => items(html, &album.items),
            HtmlMediaMode::InlineBase64 { .. } => {
                html.push_str(r#"<div class="meta">照片和影片在 ZIP 匯出裡。</div>"#);
            }
        }
        html.push_str("</div>\n");
    }
    for note in &kept.notes {
        let _ = write!(
            html,
            r#"<div class="kept"><h2>記事本：{}{}</h2><div class="meta">{}</div><div class="bubble">{}</div>"#,
            escape_html(&note.author),
            gone(note.gone_since.is_some()),
            note.at.format("%Y-%m-%d %H:%M"),
            escape_html(&note.text)
        );
        if !note.earlier_texts.is_empty() {
            html.push_str(r#"<details class="readings"><summary>修改前的內容</summary>"#);
            for text in &note.earlier_texts {
                let _ = write!(html, "<div>{}</div>", escape_html(text));
            }
            html.push_str("</details>");
        }
        items(html, &note.items);
        for comment in &note.comments {
            let _ = write!(
                html,
                r#"<div class="meta"><b>{}</b> {}</div>"#,
                escape_html(&comment.author),
                escape_html(&comment.text)
            );
        }
        html.push_str("</div>\n");
    }
    html.push_str("</section>");
}

/// The versions of a message whose sources disagree, folded away.
fn render_readings(m: &MessageRecord) -> String {
    if !m.readings_differ() {
        return String::new();
    }
    let mut html = String::from(r#"<details class="readings"><summary>各來源不同</summary>"#);
    for reading in &m.readings {
        let sender = reading.sender.as_ref().unwrap_or(&m.sender);
        let at = reading.timestamp.unwrap_or(m.timestamp);
        let text = reading
            .text
            .as_deref()
            .or(m.text.as_deref())
            .unwrap_or_default();
        let _ = write!(
            html,
            "<div><b>{}</b> {} {}\n{}</div>",
            escape_html(&source_label(reading)),
            escape_html(&sender.display_name),
            at.format("%H:%M"),
            escape_html(text)
        );
    }
    html.push_str("</details>");
    html
}

fn source_label(reading: &Reading) -> String {
    let method = match reading.source.method {
        ReadingMethod::TxtExport => "LINE 匯出檔",
        ReadingMethod::UiTree => "畫面內容",
        ReadingMethod::Recognition => "畫面辨識",
        ReadingMethod::LineFiles => "LINE 檔案",
        ReadingMethod::ChromeExt => "Chrome 擴充功能",
        ReadingMethod::Bot => "官方帳號",
        ReadingMethod::Other => "其他來源",
    };
    match reading.source.platform {
        Some(ReadingPlatform::Windows) => format!("{method}（Windows）"),
        Some(ReadingPlatform::Macos) => format!("{method}（Mac）"),
        Some(ReadingPlatform::Android) => format!("{method}（Android）"),
        Some(ReadingPlatform::Ios) => format!("{method}（iPhone）"),
        _ => method.to_string(),
    }
}

fn render_media_tag(
    mode: HtmlMediaMode<'_>,
    att: &MediaAttachment,
    msg_type: MessageType,
) -> Option<String> {
    let mime = att
        .mime
        .as_deref()
        .unwrap_or_else(|| guess_mime_from_filename(&att.path));
    let read_media = match mode {
        HtmlMediaMode::InlineBase64 { read_media } => read_media,
        // A path that leaves the archive (from a tampered backup) must not become a link.
        HtmlMediaMode::RelativePaths => {
            return crate::integrity::is_safe_relative_media_path(&att.path)
                .then(|| link_media(att, mime, msg_type));
        }
    };
    if !mime.starts_with("image/") {
        return None;
    }
    let bytes = read_media(&att.path)?;
    if bytes.len() > MAX_INLINE_IMAGE_BYTES {
        return None;
    }
    let b64 = BASE64.encode(&bytes);
    let mime = escape_attr(mime);
    Some(format!(r#"<img src="data:{mime};base64,{b64}" alt="" />"#))
}

fn link_media(att: &MediaAttachment, mime: &str, msg_type: MessageType) -> String {
    let src = encode_relative_url(&att.path);
    if mime.starts_with("image/") || msg_type == MessageType::Sticker {
        format!(r#"<img src="{src}" alt="" loading="lazy" />"#)
    } else if mime.starts_with("video/") || msg_type == MessageType::Video {
        format!(r#"<video src="{src}" controls preload="metadata"></video>"#)
    } else if mime.starts_with("audio/") || msg_type == MessageType::Audio {
        format!(r#"<audio src="{src}" controls preload="metadata"></audio>"#)
    } else {
        let fname = att.path.rsplit('/').next().unwrap_or(&att.path);
        format!(
            r#"<div><a class="file-link" href="{src}" download>📎 {}</a></div>"#,
            escape_html(fname)
        )
    }
}

/// Percent-encode everything except unreserved characters and `/`, so names containing `#`, `%`
/// or quotes still resolve.
fn encode_relative_url(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn escape_attr(s: &str) -> String {
    escape_html(s).replace('\n', " ")
}
