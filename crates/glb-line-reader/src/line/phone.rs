//! LINE on a phone or tablet: one screen at a time, and every element named by the app.
//!
//! The chat list and a chat are two screens, with the Back key between them. Android tells the
//! name the app gives each element (`chat_ui_row_timestamp`), so a row is taken apart by those
//! names, not by where things are or by the language of the interface.

use super::parse::{self, Item, Sender};
use super::{ChatRow, Window};
use crate::ui::{Frame, InView, Node, Role};
use chrono::NaiveDate;
use regex::Regex;
use std::sync::LazyLock;

const CHAT_LIST: &str = "chat_list_recycler_view";
const MESSAGE_LIST: &str = "chathistory_message_list";
const CHAT_TITLE: &str = "header_title";
const CHATS_TAB: &str = "bnb_chat";

/// LINE has a newer list of chats, which it turns on for one account after another, whatever its
/// version. In that one no element has a name. Its parts are told by where they stand, and given
/// the names they have in the older one, so that there is one list for whoever reads it.
pub fn name_new_chat_list(root: &mut Node) {
    let known = {
        let all = root.walk();
        let has = |id: &str| all.iter().any(|n| n.id() == id);
        !has(CHATS_TAB) || has(CHAT_LIST) || has(MESSAGE_LIST)
    };
    if known {
        return;
    }
    let wide = root.frame.width;
    let rows_of = |node: &Node| {
        (node.children.iter())
            .filter_map(|row| parts_of_row(row, wide))
            .filter(|parts| parts.iter().any(|(_, name)| *name == "date"))
            .count()
    };
    let most = root.walk().into_iter().map(rows_of).max().unwrap_or(0);
    if most == 0 {
        return;
    }
    let mut left = vec![root];
    while let Some(node) = left.pop() {
        if rows_of(node) < most {
            left.extend(&mut node.children);
            continue;
        }
        node.role = Role::List;
        node.native_role = format!("{}#{CHAT_LIST}", node.native_role);
        for row in &mut node.children {
            for (at, name) in parts_of_row(row, wide).unwrap_or_default() {
                let part = &mut row.children[at];
                // (In the place of a name of its own: one element has one name.)
                let role = part.native_role.split('#').next().unwrap_or_default();
                part.native_role = format!("{role}#{name}");
            }
        }
        return;
    }
}

/// The parts of a row of the newer list of chats, each by its place among the children of the
/// row and with its name in the older one: on the left the title, with the number of members
/// after it, over the latest message; on the right when that came, over the number of the unread
/// ones. A chat without a latest message has neither that nor a time. `None` for what is no
/// such row.
fn parts_of_row(row: &Node, wide: f64) -> Option<Vec<(usize, &'static str)>> {
    /// The one part that some versions name.
    const UNREAD_MARK: &str = "unread_count";
    static MEMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\([\d,.]+\)$").unwrap());
    if wide <= 0.0 || row.frame.width < wide * 0.9 || !row.id().is_empty() {
        return None;
    }
    let right = row.frame.x + row.frame.width;
    let texts: Vec<(usize, &Node)> = (row.children.iter().enumerate())
        .filter(|(_, n)| n.role == Role::Text && n.id().is_empty() && !n.value.is_empty())
        .collect();
    // (The day of an older chat is longer than a time: where it ends tells the column.)
    let at_right = |n: &Node| n.frame.x + n.frame.width > right - wide * 0.06;
    let when = (texts.iter().copied())
        .filter(|(_, n)| at_right(n))
        .min_by(|a, b| a.1.frame.y.total_cmp(&b.1.frame.y));
    let title = (texts.iter().copied())
        .filter(|(_, n)| !at_right(n) && n.frame.x > row.frame.x + wide * 0.1)
        .min_by(|a, b| {
            let place = |n: &Node| (n.frame.x / 8.0).round();
            (place(a.1).total_cmp(&place(b.1))).then(a.1.frame.y.total_cmp(&b.1.frame.y))
        })?;
    let mut parts = vec![(title.0, "name")];
    parts.extend(when.map(|(at, _)| (at, "date")));
    let under = when.map_or(row.frame.y, |(_, n)| n.frame.y);
    for (at, n) in row.children.iter().enumerate() {
        if parts.iter().any(|(had, _)| *had == at) {
            continue;
        }
        let is_text = n.role == Role::Text && !n.value.is_empty();
        // Whatever stands under the time is taken for the sign of something unread: a chat that
        // is left alone without need is read another time, one that is opened is marked as read.
        if n.id().ends_with(UNREAD_MARK) || at_right(n) && n.frame.y >= under {
            parts.push((at, "unread_message_count"));
        } else if is_text
            && n.frame.y < title.1.frame.bottom() - 4.0
            && MEMBERS.is_match(n.value.trim())
        {
            parts.push((at, "member_count"));
        } else if is_text && n.frame.y >= title.1.frame.bottom() - 4.0 {
            parts.push((at, "last_message"));
        }
    }
    Some(parts)
}

/// The parts of the screen, if this is LINE on a phone.
pub fn window(root: &Node) -> Option<Window<'_>> {
    let all = root.walk();
    let named = |id: &str| all.iter().copied().find(|n| n.id() == id);
    let window = Window {
        chat_list: named(CHAT_LIST),
        message_list: named(MESSAGE_LIST),
        title: named(CHAT_TITLE).map(|n| n.value.clone()),
        chats_tab: named(CHATS_TAB).map(|n| n.handle),
    };
    let known =
        window.chat_list.is_some() || window.message_list.is_some() || window.chats_tab.is_some();
    known.then_some(window)
}

/// The button that closes a notice LINE puts over the screen (what Keep Memo is, what is new),
/// when nothing else of LINE is to be seen.
pub fn notice_button(root: &Node) -> Option<usize> {
    const CLOSING: [&str; 3] = ["confirm_button", "common_dialog_ok_btn", "close_button"];
    root.walk()
        .into_iter()
        .find(|n| CLOSING.contains(&n.id()))
        .map(|n| n.handle)
}

fn value_of<'a>(all: &[&'a Node], id: &str) -> Option<&'a str> {
    all.iter()
        .find(|n| n.id() == id && !n.value.is_empty())
        .map(|n| n.value.as_str())
}

/// The chat a row of the chat list stands for.
pub fn chat_row(row: &Node, today: NaiveDate) -> Option<ChatRow> {
    let all = row.walk();
    let title = value_of(&all, "name")?.to_string();
    let members = value_of(&all, "member_count").unwrap_or("");
    let last = value_of(&all, "date")
        .and_then(|text| parse::parse_day(text, today))
        .and_then(|day| match day {
            Item::Date(date) => Some(date),
            Item::DayWithoutYear { month, day } => parse::latest_not_after(month, day, today),
            _ => None,
        });
    Some(ChatRow {
        handle: row.handle,
        label: format!("{title} {members}").trim().to_string(),
        // What the row says about the latest message, for telling whether the chat was read
        // as far as that: the title, the message, when it was written.
        fields: match (value_of(&all, "last_message"), value_of(&all, "date")) {
            (Some(message), Some(when)) => {
                vec![title.clone(), message.to_string(), when.to_string()]
            }
            _ => Vec::new(),
        },
        title: Some(title),
        unread: Some(all.iter().any(|n| n.id() == "unread_message_count")),
        last,
        cut: false,
    })
}

/// One thing a row of the message list shows: a day divider, a message or a notice.
pub struct Found {
    pub frame: Frame,
    pub item: Item,
    /// For a message: what of it is to be seen, also where only a part of its row is in
    /// view and `item` could not be made out in full.
    pub piece: Option<Piece>,
}

/// What is to be seen of a message whose row is cut off by the edge of the list: its sender
/// stands at the top of the row, its time at the bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub sender: Sender,
    /// What the message says, where the text itself is in view.
    pub said: Option<String>,
    /// What else the part shows of it: what kind of thing it is, or the words on it.
    pub text: String,
    pub time: Option<chrono::NaiveTime>,
}

/// The small pictures of the reactions under a message, whatever that message is.
const REACTION: &str = "combination_sticker_thumbnail";

/// The pictures of a row of the message list: which elements they are, and whether the element
/// is one photo that the viewer shows.
pub fn pictures(row: &Node) -> Vec<InView> {
    let all = row.walk();
    let found = all.iter().filter_map(|node| {
        let (kind, opens) = match node.id() {
            "chat_ui_row_sticker_view" => ("sticker", false),
            crate::android::PHOTO => ("image", true),
            "chathistory_row_msg_grid_image_root" => ("image", false),
            "chat_ui_row_video_thumbnail" => ("video", false),
            _ => return None,
        };
        Some(InView {
            kind,
            frame: node.frame,
            opens,
            over: Vec::new(),
        })
    });
    found.collect()
}

/// What stands in for a message without words, named as LINE's own text export names it.
fn kind_of(all: &[&Node]) -> Option<&'static str> {
    let has = |part: &str| all.iter().any(|n| n.id().contains(part));
    // Several photos sent at once are one message on screen, and a line each in LINE's export.
    if has("grid_image") {
        Some(super::pictures::SEVERAL_PHOTOS)
    } else if all
        .iter()
        .any(|n| n.id().contains("sticker") && !n.id().contains(REACTION))
    {
        Some("[貼圖]")
    } else if has("row_image") || has("image_balloon") {
        Some("[照片]")
    } else if has("video") && !has("link_preview") {
        Some("[影片]")
    } else if has("audio") || has("voice") {
        Some("[語音訊息]")
    } else if has("file") {
        Some("[檔案]")
    } else if has("sticker") {
        Some("[貼圖]")
    } else {
        None
    }
}

/// Stands in a row whose reader saw which side the message is on (the one that reads
/// pictures), where it is the user's own: in the wide window of a computer a long message
/// of one's own begins as far to the left as one of somebody else.
pub const OWN: &str = "own_message";

/// The same for a message of somebody else.
pub const THEIRS: &str = "their_message";

/// Ids whose text is about the message, not part of it.
fn about_the_message(id: &str) -> bool {
    matches!(
        id,
        "chat_ui_row_timestamp"
            | "chat_ui_row_read_count"
            | "chat_ui_row_sender"
            | "chat_ui_sender_name"
            | "chat_ui_content_text"
            | "chat_ui_reaction_count_view"
            | "count_text"
    ) || id.contains("reaction")
        || id.contains("edited")
}

/// Who sent the message of a row, as far as the row shows it.
fn sender_of(all: &[&Node], row: Frame) -> Sender {
    match value_of(all, "chat_ui_row_sender") {
        _ if all.iter().any(|n| n.id() == OWN) => Sender::Me,
        Some(name) => Sender::Named(name.to_string()),
        None => side_of(all, row),
    }
}

/// Whose a message without a name is, by which side it is on. Where nothing tells the side it
/// is nobody's: a wrong name that nobody notices is worse than none.
fn side_of(all: &[&Node], row: Frame) -> Sender {
    let has = |id: &str| all.iter().find(|n| n.id() == id);
    if has(THEIRS).is_some() || has("chat_ui_row_thumbnail").is_some() {
        return Sender::Unnamed;
    }
    // Only the user's own messages say who has read them.
    if has("chat_ui_row_read_count").is_some() {
        return Sender::Me;
    }
    let Some(bubble) = has("chat_ui_row_message_layout").map(|n| n.frame) else {
        return Sender::Unknown;
    };
    // The time stands towards the middle of the screen: before a message of the user's own,
    // after one of somebody else. A wide message begins at the left whoever wrote it.
    if let Some(time) = has("chat_ui_row_timestamp").map(|n| n.frame) {
        if time.width > 0.0 && time.x + time.width <= bubble.x {
            return Sender::Me;
        }
        if time.width > 0.0 && bubble.x + bubble.width <= time.x {
            return Sender::Unnamed;
        }
    }
    // The time is under the message or out of view: then by the side of the row it stands
    // nearer to. On a tablet the chat takes only a part of the screen, beside the list of
    // chats, so where a bubble is on the screen says nothing.
    // Exactly in the middle it is nobody's.
    let left = bubble.x - row.x;
    let right = row.x + row.width - (bubble.x + bubble.width);
    if (left - right).abs() < row.width * 0.01 {
        return Sender::Unknown;
    }
    if left < right {
        Sender::Unnamed
    } else {
        Sender::Me
    }
}

/// Every text of the row that belongs to the message itself, top to bottom.
fn words_of(all: &[&Node]) -> String {
    all.iter()
        .filter(|n| !n.value.is_empty() && !about_the_message(n.id()))
        .map(|n| n.value.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The words of a message. One of nothing but LINE's own small pictures has none on screen: the
/// pictures are shown large, and each tells all of their names, written as LINE's export writes
/// them: `(smile)(heart)`.
fn said_in(all: &[&Node]) -> Option<String> {
    static RE_NAMES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"((?:\((?:[^()]|\([^()]*\))+\))+)[.。]?\s*$").unwrap());
    if let Some(text) = value_of(all, "chat_ui_message_text") {
        return Some(text.to_string());
    }
    let picture = all.iter().find(|n| n.id().contains("sticon_image"))?;
    RE_NAMES
        .captures(&picture.label)
        .map(|names| names[1].to_string())
}

/// What the message of a row says.
fn text_of(all: &[&Node]) -> String {
    let said = said_in(all);
    match (said, kind_of(all)) {
        (Some(text), _) => text,
        (None, Some(kind)) => match words_of(all) {
            // A file is named by LINE's export as well.
            name if kind == "[檔案]" && !name.is_empty() => format!("{kind} {name}"),
            _ => kind.to_string(),
        },
        (None, None) => match words_of(all) {
            text if text.is_empty() => parse::MEDIA_PLACEHOLDER.to_string(),
            text => text,
        },
    }
}

fn message(node: &Node) -> Option<(Item, Option<Piece>)> {
    let all = node.walk();
    if let Some(text) = value_of(&all, "chat_ui_row_system_msg_text") {
        return Some((Item::Notice(text.to_string()), None));
    }
    let time = value_of(&all, "chat_ui_row_timestamp").and_then(parse::parse_clock);
    let sender = sender_of(&all, node.frame);
    // A row with the picture of its sender or a bubble is a message, whether its time is in
    // view or not.
    let of_a_message = all.iter().any(|n| {
        matches!(
            n.id(),
            "chat_ui_row_message_layout" | "chat_ui_row_thumbnail" | "chat_ui_row_timestamp"
        )
    });
    let piece = of_a_message.then(|| Piece {
        sender: sender.clone(),
        said: said_in(&all),
        text: text_of(&all),
        time,
    });
    let Some(time) = time else {
        // Not a message: a line LINE puts between them ("unread messages below"). Or one
        // whose time is out of view, which `piece` tells of.
        let text = words_of(&all);
        return (!text.is_empty() || piece.is_some()).then_some((Item::Notice(text), piece));
    };
    Some((
        Item::Message {
            sender,
            text: text_of(&all),
            time,
        },
        piece,
    ))
}

/// Whether this is a row of the phone's message list, whatever is in view of it.
pub fn is_row(row: &Node) -> bool {
    row.walk().iter().any(|n| n.id().starts_with("chat_ui_"))
}

/// A day or a time this row shows in words that are not understood: LINE writes both in the
/// language of its interface, and in the order of the region. Without the day what stands
/// under it would be put under the day before, and a message without its time be left out.
pub fn strange_words(row: &Node, today: NaiveDate) -> Option<String> {
    let all = row.walk();
    let day = all
        .iter()
        .find(|n| n.id() == "chat_ui_row_date_indicator")
        .and_then(|node| node.walk().into_iter().find(|n| !n.value.is_empty()))
        .map(|n| n.value.as_str())
        .filter(|text| parse::parse_day(text, today).is_none());
    // (Only what holds a figure is a time: a message on its way may say so there instead.)
    let time = all
        .iter()
        .filter(|n| n.id() == "chat_ui_row_timestamp")
        .map(|n| n.value.as_str())
        .find(|text| text.chars().any(char::is_numeric) && parse::parse_clock(text).is_none());
    day.or(time).map(str::to_string)
}

/// Take one row of the message list apart. A row may hold a day divider and a message.
pub fn entries(row: &Node, today: NaiveDate) -> Vec<Found> {
    let mut found = Vec::new();
    for node in row.walk() {
        match node.id() {
            "chat_ui_row_date_indicator" => {
                let text = node
                    .walk()
                    .into_iter()
                    .find(|n| !n.value.is_empty())
                    .map(|n| n.value.as_str());
                if let Some(item) = text.and_then(|text| parse::parse_day(text, today)) {
                    found.push(Found {
                        frame: node.frame,
                        item,
                        piece: None,
                    });
                }
            }
            "chat_ui_row_swipeable_framelayout" => {
                if let Some((item, piece)) = message(node) {
                    found.push(Found {
                        frame: node.frame,
                        item,
                        piece,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::android::parse_dump;

    fn node(id: &str, class: &str, text: &str, bounds: &str, inner: &str) -> String {
        format!(
            r#"<node text="{text}" resource-id="jp.naver.line.android:id/{id}" class="android.widget.{class}" content-desc="" bounds="{bounds}">{inner}</node>"#
        )
    }

    /// A message of small pictures alone says their names, one of several photos that it is photos.
    #[test]
    fn small_pictures_have_names_and_a_grid_is_photos() {
        let text = |inner: &str| {
            let parts = node(
                "chat_ui_row_message_layout",
                "FrameLayout",
                "",
                "[114,400][600,560]",
                inner,
            ) + &node(
                "chat_ui_row_timestamp",
                "TextView",
                "9:41\u{202f}PM",
                "[620,520][720,560]",
                "",
            );
            let xml = format!("<hierarchy>{}</hierarchy>", message_row(400, &parts));
            let root = parse_dump(&xml, &mut Vec::new());
            let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
            match &entries(&root, today)[0].item {
                Item::Message { text, .. } => text.clone(),
                other => format!("{other:?}"),
            }
        };
        let picture = |says: &str| {
            node(
                "chat_ui_row_first_sticon_image",
                "ImageView",
                "",
                "[114,400][270,560]",
                "",
            )
            .replace(r#"content-desc="""#, &format!(r#"content-desc="{says}""#))
        };
        assert_eq!(
            text(&picture("(smile)(heart (red))")),
            "(smile)(heart (red))"
        );
        let reply = "回覆Bob的訊息。Bob的原始訊息：(no)。回覆訊息：(smile)(heart)。";
        assert_eq!(text(&picture(reply)), "(smile)(heart)");
        assert_eq!(text(&picture("something else")), parse::MEDIA_PLACEHOLDER);
        let grid = node(
            "chathistory_row_msg_grid_image_root",
            "FrameLayout",
            "",
            "[114,400][600,560]",
            "",
        );
        assert_eq!(text(&grid), "[照片（多張）]");
        // Somebody's reaction to a photo makes no sticker of it.
        let id = |id: &str| node(id, "ImageView", "", "[114,400][600,560]", "");
        let reaction = id("combination_sticker_thumbnail");
        assert_eq!(text(&(id("chat_ui_row_image") + &reaction)), "[照片]");
        assert_eq!(
            text(&(id("chat_ui_row_sticker_view") + &reaction)),
            "[貼圖]"
        );
    }

    fn message_row(top: u32, parts: &str) -> String {
        let bounds = format!("[0,{top}][1080,{}]", top + 200);
        node(
            "",
            "FrameLayout",
            "",
            &bounds,
            &node(
                "chat_ui_row_swipeable_framelayout",
                "FrameLayout",
                "",
                &bounds,
                parts,
            ),
        )
    }

    #[test]
    fn a_chat_screen_is_taken_apart_by_the_names_of_its_elements() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let day = node(
            "chat_ui_row_date_indicator",
            "FrameLayout",
            "",
            "[0,300][1080,380]",
            &node(
                "chat_ui_date_indicator_text",
                "TextView",
                "Thu, Dec 24",
                "[400,310][700,370]",
                "",
            ),
        );
        let theirs = [
            node(
                "chat_ui_row_thumbnail",
                "ImageView",
                "",
                "[20,400][100,480]",
                "",
            ),
            node(
                "chat_ui_row_sender",
                "TextView",
                "Alice",
                "[116,400][300,440]",
                "",
            ),
            node(
                "chat_ui_row_message_layout",
                "FrameLayout",
                "",
                "[114,440][800,560]",
                &node(
                    "chat_ui_message_text",
                    "TextView",
                    "see you, at eight",
                    "[114,440][800,560]",
                    "",
                ),
            ),
            node(
                "chat_ui_row_timestamp",
                "TextView",
                "9:41\u{202f}PM",
                "[850,520][950,560]",
                "",
            ),
        ]
        .concat();
        let mine = [
            node(
                "chat_ui_row_read_count",
                "TextView",
                "Read",
                "[300,640][380,670]",
                "",
            ),
            node(
                "chat_ui_row_timestamp",
                "TextView",
                "9:42\u{202f}PM",
                "[300,670][400,700]",
                "",
            ),
            node(
                "chat_ui_row_message_layout",
                "FrameLayout",
                "",
                "[420,600][1060,760]",
                &node(
                    "chat_ui_row_sticker_view",
                    "ImageView",
                    "",
                    "[420,600][1060,760]",
                    "",
                ),
            ),
        ]
        .concat();
        let joined = node(
            "chat_ui_row_system_msg_layout",
            "FrameLayout",
            "",
            "[300,800][700,880]",
            &node(
                "chat_ui_row_system_msg_text",
                "TextView",
                "Bob joined the chat.",
                "[300,800][700,880]",
                "",
            ),
        );
        let list = node(
            MESSAGE_LIST,
            "RecyclerView",
            "",
            "[0,270][1080,2200]",
            &[
                node(
                    "",
                    "FrameLayout",
                    "",
                    "[0,300][1080,600]",
                    &[day, message_row(400, &theirs)].concat(),
                ),
                message_row(600, &mine),
                message_row(800, &joined),
            ]
            .concat(),
        );
        let title = node(
            CHAT_TITLE,
            "TextView",
            "Book club",
            "[180,160][650,230]",
            "",
        );
        let xml = format!(
            "<hierarchy>{}</hierarchy>",
            node(
                "",
                "FrameLayout",
                "",
                "[0,0][1080,2400]",
                &[title, list].concat()
            )
        );
        let root = parse_dump(&xml, &mut Vec::new());
        let window = window(&root).expect("LINE on a phone");
        assert_eq!(window.title.as_deref(), Some("Book club"));
        assert!(window.chat_list.is_none());
        let rows = &window.message_list.expect("the messages").children;
        let items: Vec<Item> = rows
            .iter()
            .flat_map(|row| entries(row, today))
            .map(|f| f.item)
            .collect();
        let at = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 0).unwrap();
        assert_eq!(
            items,
            [
                Item::DayWithoutYear { month: 12, day: 24 },
                Item::Message {
                    sender: Sender::Named("Alice".into()),
                    text: "see you, at eight".into(),
                    time: at(21, 41)
                },
                Item::Message {
                    sender: Sender::Me,
                    text: "[貼圖]".into(),
                    time: at(21, 42)
                },
                Item::Notice("Bob joined the chat.".into()),
            ]
        );
    }

    #[test]
    fn a_row_of_the_chat_list_tells_title_day_and_unread() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let row = node(
            "root",
            "FrameLayout",
            "",
            "[0,370][1080,548]",
            &[
                node("name", "TextView", "Book club", "[205,390][600,440]", ""),
                node("member_count", "TextView", "(5)", "[610,390][680,440]", ""),
                node("last_message", "TextView", "ok", "[205,440][900,520]", ""),
                node("date", "TextView", "12/30", "[900,390][1040,430]", ""),
                node(
                    "unread_message_count",
                    "TextView",
                    "3",
                    "[980,440][1040,500]",
                    "",
                ),
            ]
            .concat(),
        );
        let root = parse_dump(&format!("<hierarchy>{row}</hierarchy>"), &mut Vec::new());
        let chat = chat_row(&root.children[0], today).expect("a chat");
        assert!(chat.is_titled("Book club"));
        assert!(!chat.is_titled("Book"));
        assert!(chat.may_have_unread());
        // The 30th of December has not come yet this year: it was last year's.
        assert_eq!(chat.last_date(), NaiveDate::from_ymd_opt(2025, 12, 30));
    }

    #[test]
    fn a_chat_list_whose_parts_have_no_names_is_told_by_where_they_stand() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let text = |said: &str, bounds: &str| node("", "TextView", said, bounds, "");
        let row = |title: &str, y: i32, more: &str| {
            let at = |x: i32, top: i32, to: i32, end: i32| {
                format!("[{x},{}][{to},{}]", y + top, y + end)
            };
            node(
                "",
                "View",
                "",
                &at(0, 0, 1008, 153),
                &[
                    node("", "View", "", &at(37, 24, 145, 132), ""),
                    text(title, &at(176, 23, 480, 78)),
                    text("(1,234)", &at(480, 28, 606, 73)),
                    node("", "View", "", &at(617, 33, 653, 69), ""),
                    text("see you (5)", &at(176, 83, 865, 131)),
                    text("2026/12/20", &at(790, 39, 972, 72)),
                    more.to_string(),
                ]
                .concat(),
            )
        };
        let list = node(
            "",
            "View",
            "",
            "[0,619][1008,2079]",
            &[
                row("Book club", 619, ""),
                row(
                    "Choir",
                    772,
                    // (The number lies in the green dot, and that has a name, as LINE has it.)
                    &node(
                        "square_unread_count",
                        "View",
                        "",
                        "[928,844][972,888]",
                        &text("3", "[935,851][965,881]"),
                    ),
                ),
            ]
            .concat(),
        );
        let tab = node(CHATS_TAB, "ViewGroup", "", "[230,1999][374,2190]", "");
        let xml = |inside: &str| {
            let all = node("", "FrameLayout", "", "[0,0][1008,2244]", inside);
            format!("<hierarchy>{all}</hierarchy>")
        };
        let root = parse_dump(&xml(&[list.clone(), tab.clone()].concat()), &mut Vec::new());
        let list_found = window(&root).expect("LINE").chat_list.expect("the chats");
        assert_eq!(list_found.role, Role::List);
        let chats: Vec<ChatRow> = (list_found.children.iter())
            .filter_map(|row| chat_row(row, today))
            .collect();
        assert_eq!(chats.len(), 2);
        assert!(chats[0].is_titled("Book club") && chats[1].is_titled("Choir"));
        assert_eq!(chats[0].label, "Book club (1,234)");
        assert_eq!(chats[0].fields[1], "see you (5)");
        assert_eq!(chats[0].last_date(), NaiveDate::from_ymd_opt(2026, 12, 20));
        assert!(!chats[0].may_have_unread() && chats[1].may_have_unread());
        // The same dot without a name, and a chat that shows neither a message nor a time.
        let bare = list.replace("square_unread_count", "");
        let silent = [
            node("", "View", "", "[37,949][145,1057]", ""),
            node("", "TextView", "Quiet", "[176,974][480,1029]", ""),
        ];
        let silent = node("", "View", "", "[0,925][1008,1078]", &silent.concat());
        let end = bare.rfind("</node>").unwrap();
        let bare = format!("{}{silent}{}", &bare[..end], &bare[end..]);
        let root = parse_dump(&xml(&[bare, tab.clone()].concat()), &mut Vec::new());
        let list_found = window(&root).expect("LINE").chat_list.expect("the chats");
        let chats: Vec<ChatRow> = (list_found.children.iter())
            .filter_map(|row| chat_row(row, today))
            .collect();
        assert_eq!(chats.len(), 3);
        assert!(chats[1].may_have_unread());
        assert!(chats[2].is_titled("Quiet") && chats[2].tells_nothing());
        assert!(!chats[0].tells_nothing() && !chats[1].tells_nothing());
        // Without the tab of the chats it is some other app or screen.
        let root = parse_dump(&xml(&list), &mut Vec::new());
        assert!(window(&root).is_none());
    }

    #[test]
    fn a_wide_message_of_ones_own_is_not_somebody_elses() {
        use crate::ui::{Frame, Role};
        let at = |id: &str, value: &str| Node {
            role: Role::Other,
            native_role: format!("View#{id}"),
            label: String::new(),
            value: value.to_string(),
            frame: Frame {
                x: 168.0,
                y: 500.0,
                width: 1130.0,
                height: 64.0,
            },
            handle: 0,
            children: Vec::new(),
        };
        // In a window 1328 wide it begins at the left, yet ends still nearer to the right.
        let row = Frame {
            x: 0.0,
            y: 500.0,
            width: 1328.0,
            height: 64.0,
        };
        let mut inside = vec![
            at("chat_ui_row_message_layout", ""),
            at("chat_ui_message_text", "a long one"),
            at("chat_ui_row_timestamp", "12:18"),
        ];
        let sender = |inside: &[Node]| sender_of(&inside.iter().collect::<Vec<_>>(), row);
        assert_eq!(sender(&inside), Sender::Me);
        // The time before it says so too, and nothing at all is not taken for one's own.
        inside[2].frame.x = 60.0;
        inside[2].frame.width = 100.0;
        assert_eq!(sender(&inside), Sender::Me);
        inside[2].frame.x = 1310.0;
        assert_eq!(sender(&inside), Sender::Unnamed);
        assert_eq!(sender(&inside[1..]), Sender::Unknown);
        // The reader saw its colour: that goes before all else.
        inside.push(at(OWN, ""));
        assert_eq!(sender(&inside), Sender::Me);
        assert_eq!(text_of(&inside.iter().collect::<Vec<_>>()), "a long one");
    }

    /// A made-up row with a day over a message.
    fn a_day_and_a_message(day: &str, time: &str) -> Node {
        let parts = [
            node(
                "chat_ui_message_text",
                "TextView",
                "at 8:15 then",
                "[114,440][800,560]",
                "",
            ),
            node(
                "chat_ui_row_timestamp",
                "TextView",
                time,
                "[850,520][950,560]",
                "",
            ),
        ];
        let divider = node(
            "chat_ui_row_date_indicator",
            "FrameLayout",
            "",
            "[0,300][1080,380]",
            &node(
                "chat_ui_date_indicator_text",
                "TextView",
                day,
                "[400,310][700,370]",
                "",
            ),
        );
        let rows = [divider, message_row(400, &parts.concat())].concat();
        let xml = format!("<hierarchy>{rows}</hierarchy>");
        parse_dump(&xml, &mut Vec::new())
    }

    #[test]
    fn a_day_or_a_time_in_words_that_are_not_understood_is_said() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let strange = |day, time| strange_words(&a_day_and_a_message(day, time), today);
        assert_eq!(strange("Yesterday", "9:41 PM"), None);
        assert_eq!(strange("12月24日(木)", "21:41"), None);
        // Without this the day would be passed over, and the message put under the one before.
        assert_eq!(strange("xyz 24", "21:41").as_deref(), Some("xyz 24"));
        assert_eq!(strange("Today", "ab 9:41").as_deref(), Some("ab 9:41"));
        // A message on its way has words there and no time.
        assert_eq!(strange("Today", "Sending"), None);
    }

    #[test]
    fn the_side_of_a_message_is_told_by_its_row_wherever_the_chat_is_on_the_screen() {
        // On a tablet the chat has the right half of the screen, beside the list of chats.
        let row = |bubble: &str, time: Option<&str>| {
            let time = time.map_or(String::new(), |bounds| {
                node("chat_ui_row_timestamp", "TextView", "9:41 PM", bounds, "")
            });
            let bubble = node(
                "chat_ui_row_message_layout",
                "FrameLayout",
                "",
                bubble,
                &node("chat_ui_message_text", "TextView", "hello", bubble, ""),
            );
            let row = node(
                "chat_ui_row_swipeable_framelayout",
                "FrameLayout",
                "",
                "[800,100][1600,200]",
                &[bubble, time].concat(),
            );
            let root = parse_dump(&format!("<hierarchy>{row}</hierarchy>"), &mut Vec::new());
            let node = root
                .walk()
                .into_iter()
                .find(|n| n.id().ends_with("framelayout"));
            let (_, piece) = message(node.unwrap()).unwrap();
            piece.unwrap().sender
        };
        // One's own message, short and as long as one gets; the time on its left.
        let own = [
            ("[1412,100][1584,200]", "[1329,160][1402,190]"),
            ("[1048,100][1584,200]", "[965,160][1038,190]"),
            ("[890,100][1584,200]", "[807,160][880,190]"),
        ];
        for (bubble, time) in own {
            assert_eq!(row(bubble, Some(time)), Sender::Me);
            assert_eq!(row(bubble, None), Sender::Me);
        }
        // One of somebody whose name and picture stand by a message before it.
        assert_eq!(
            row("[886,100][1178,200]", Some("[1188,160][1272,190]")),
            Sender::Unnamed
        );
        assert_eq!(row("[886,100][1422,200]", None), Sender::Unnamed);
        // As far from one side as from the other: nothing tells whose it is.
        assert_eq!(row("[880,100][1520,200]", None), Sender::Unknown);
        // A card as wide as the chat, its time under it.
        assert_eq!(
            row("[886,100][1500,180]", Some("[1420,182][1500,200]")),
            Sender::Unnamed
        );
    }
}
