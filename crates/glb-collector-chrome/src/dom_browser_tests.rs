//! Runs the page scripts against a synthetic LINE page in a real browser.
//!
//! `GLB_TEST_CHROME=/path/to/chrome cargo test -p glb-collector-chrome -- --ignored`

use super::*;
use crate::records::build_records;
use crate::rules::ChromeExtRulePack;
use chromiumoxide::browser::{Browser, BrowserConfig};
use futures::StreamExt;

#[tokio::test]
#[ignore = "needs GLB_TEST_CHROME"]
async fn page_scripts_work_on_fixture() {
    let chrome = std::env::var("GLB_TEST_CHROME").expect("GLB_TEST_CHROME");
    let profile = tempfile::tempdir().unwrap();
    let config = BrowserConfig::builder()
        .chrome_executable(chrome)
        .user_data_dir(profile.path())
        .new_headless_mode()
        .build()
        .unwrap();
    let (mut browser, mut handler) = Browser::launch(config).await.unwrap();
    let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });

    let page = browser.new_page("about:blank").await.unwrap();
    page.set_content(include_str!("../tests/fixtures/line_page.html"))
        .await
        .unwrap();
    let line = LinePage::new(page, &ChromeExtRulePack::builtin().selectors).unwrap();

    assert_eq!(line.login_state().await.unwrap(), LoginState::LoggedIn);
    assert_eq!(
        line.own_profile_name().await.unwrap().as_deref(),
        Some("Me")
    );

    // The list is virtualised: most entries only exist after scrolling.
    let chats = line.chat_list().await.unwrap();
    // Two of the 300 entries share the title "Chat 149": listed once, flagged as not unique.
    assert_eq!(chats.len(), 299);
    for chat in &chats {
        let expected = if chat.title == "Chat 149" { 2 } else { 1 };
        assert_eq!(chat.same_title_count, expected, "{}", chat.title);
    }
    assert_eq!(
        (chats[1].title.as_str(), chats[1].unread_count),
        ("Chat 1", 3)
    );

    assert!(!line.open_chat("No such chat").await.unwrap());
    assert!(line.open_chat("Chat 299").await.unwrap());
    let room = line.extract_room("fallback", true).await.unwrap();
    assert_eq!(room.title, "Chat 299");
    let records = build_records("c", &room.title, "Me", room.items);
    let got: Vec<_> = records
        .messages
        .iter()
        .map(|m| {
            (
                m.sender.display_name.as_str(),
                m.msg_type.as_str(),
                m.text.as_deref().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("Alice", "text", "first of Chat 299"),
            ("Alice", "image", "圖片"),
            ("System", "system", "Bob joined"),
            ("Me", "file", "a (1).pdf (12 KB)"),
        ]
    );
    let first = &records.messages[0].timestamp;
    assert_eq!(
        first.format("%Y-%m-%d %H:%M").to_string(),
        "2026-10-13 17:34"
    );
    assert_eq!(records.media.len(), 1);
    assert_eq!(records.media[0].0, 1);
    assert!(line.scroll_room_up().await.unwrap());

    // The pane never switches to this chat; its capture must be refused.
    assert!(line.open_chat("Chat 7").await.is_err());

    browser.close().await.unwrap();
    browser.wait().await.unwrap();
    handler.abort();
}
