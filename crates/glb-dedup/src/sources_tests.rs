//! Made-up chats, read by made-up sources that leave out, misread and rename as the real ones
//! do. Every message a source had must be in the backup once, under the right name.

use crate::merge_history_slice;
use chrono::{DateTime, Duration, FixedOffset};
use glb_model::{
    FORMAT_VERSION, MessageRecord, MessageSource, MessageType, Reading, ReadingMethod, Sender,
    TimestampPrecision, UNKNOWN_SENDER_ID, Untold,
};
use std::collections::BTreeMap;

/// A small generator of numbers, the same on every computer (SplitMix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }
    fn percent(&mut self, chance: usize) -> bool {
        self.roll(100) < chance
    }
    fn pick<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.roll(of.len())]
    }
}

#[derive(Clone)]
struct True {
    at: DateTime<FixedOffset>,
    who: usize,
    kind: MessageType,
    text: String,
}

const PEOPLE: [&str; 4] = ["王小明", "小安", "阿哲", "Mia Lin"];
const SHORT: [&str; 8] = ["好", "嗯嗯", "哈哈", "OK", "在嗎", "謝謝", "到了", "？"];
const PARTS: [&str; 12] = [
    "明天七點在捷運站",
    "我帶瓦斯爐",
    "記得多穿一件",
    "路線圖在這裡",
    "會下雨嗎",
    "下週再約",
    "晚餐吃什麼",
    "我先出發了",
    "照片晚點傳",
    "車票訂好了",
    "幫我拿吸管",
    "樓下等你",
];

fn chat(dice: &mut Dice, count: usize) -> Vec<True> {
    let mut at = DateTime::parse_from_rfc3339("2026-03-01T08:00:00+08:00").unwrap();
    let mut out: Vec<True> = Vec::new();
    while out.len() < count {
        // Talk comes in bursts: many messages of one minute.
        at += Duration::seconds(match dice.roll(10) {
            0..=6 => dice.roll(40) as i64,
            7 | 8 => dice.roll(900) as i64,
            _ => dice.roll(60_000) as i64,
        });
        let who = dice.roll(PEOPLE.len());
        let mut say = |kind, text: String| {
            out.push(True {
                at,
                who,
                kind,
                text,
            })
        };
        match dice.roll(20) {
            0 => say(MessageType::Sticker, "[貼圖]".into()),
            // Several photos sent at once.
            1 => (0..=dice.roll(4)).for_each(|_| say(MessageType::Image, "[照片]".into())),
            2 => say(MessageType::System, format!("{}已收回訊息", PEOPLE[who])),
            3..=8 => say(MessageType::Text, dice.pick(&SHORT).into()),
            9 => {
                let text = dice.pick(&SHORT).to_string();
                say(MessageType::Text, text.clone());
                say(MessageType::Text, text);
            }
            _ => {
                let text = format!("{}{}", dice.pick(&PARTS), dice.pick(&PARTS));
                say(MessageType::Text, format!("{text}{}", dice.roll(90)));
            }
        }
    }
    out
}

fn record(truth: &True, index: usize) -> MessageRecord {
    let system = truth.kind == MessageType::System;
    let name = if system { "System" } else { PEOPLE[truth.who] };
    MessageRecord {
        more: Default::default(),
        format_version: FORMAT_VERSION,
        id: format!("msg_{index}"),
        chat_id: "chat".into(),
        seq: 0,
        timestamp: truth.at - Duration::seconds(truth.at.timestamp().rem_euclid(60)),
        timestamp_precision: TimestampPrecision::Minute,
        sender: Sender {
            id: if system {
                "system".into()
            } else {
                format!("u_{name}")
            },
            display_name: name.into(),
        },
        msg_type: truth.kind,
        text: Some(truth.text.clone()),
        media: None,
        reply_to: None,
        unsent: false,
        edited: false,
        reactions: vec![],
        source: MessageSource::TxtImport,
        raw: None,
        deleted_at: None,
        readings: Vec::new(),
    }
}

type Read = Vec<(MessageRecord, usize)>;

/// LINE's own export: everything, to the minute.
fn export(chat: &[True]) -> Read {
    chat.iter()
        .enumerate()
        .map(|(i, truth)| (record(truth, i), i))
        .collect()
}

/// The window's tree: the user without a name, notices without a time, photos sent together as
/// one, some senders and kinds not told, and now and then a stretch that was scrolled past.
fn tree(chat: &[True], dice: &mut Dice) -> Read {
    let mut out: Read = Vec::new();
    let mut skip = 0;
    for (i, truth) in chat.iter().enumerate() {
        if dice.roll(150) == 0 {
            skip = dice.roll(12);
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let same_photos = truth.kind == MessageType::Image
            && i > 0
            && chat[i - 1].kind == truth.kind
            && chat[i - 1].at == truth.at;
        if same_photos {
            continue;
        }
        let mut msg = record(truth, i);
        let mut reading = Reading::new(ReadingMethod::UiTree.into(), None);
        msg.source = MessageSource::LinePc;
        if truth.kind == MessageType::System {
            reading.untold.push(Untold::Time);
            // The day is known from its divider.
            let day = |m: &MessageRecord| m.timestamp.date_naive();
            msg.timestamp = match out.last() {
                Some((before, _)) if day(before) == day(&msg) => before.timestamp,
                _ => truth.at - Duration::seconds((truth.at.timestamp() + 28_800) % 86_400),
            };
        } else if truth.who == 0 {
            msg.sender.id = "u_self".into();
            msg.sender.display_name = "本人".into();
        } else if dice.percent(3) {
            msg.sender.id = UNKNOWN_SENDER_ID.into();
            msg.sender.display_name = String::new();
            reading.untold.push(Untold::Sender);
        }
        if truth.kind == MessageType::Image && dice.percent(30) {
            msg.msg_type = MessageType::Unknown;
            msg.text = None;
            reading.untold.push(Untold::Kind);
        }
        msg.readings = vec![reading];
        out.push((msg, i));
    }
    out
}

/// Pictures of the screen: characters misread, long messages cut, times and names misread now
/// and then, some messages not seen.
fn pictures(chat: &[True], dice: &mut Dice) -> Read {
    let mut out = tree(chat, dice);
    out.retain(|_| !dice.percent(2));
    for (msg, _) in &mut out {
        let reading = &mut msg.readings[0];
        reading.source = ReadingMethod::Recognition.into();
        reading.certainty = Some(90);
        if msg.msg_type != MessageType::Text {
            continue;
        }
        let mut chars: Vec<char> = msg.text.take().unwrap().chars().collect();
        if chars.len() > 3 && dice.percent(12) {
            let at = dice.roll(chars.len());
            chars[at] = '口';
        }
        if chars.len() > 12 && dice.percent(5) {
            chars.truncate(9);
            reading.cut = true;
        }
        msg.text = Some(chars.into_iter().collect());
        if dice.percent(1) {
            msg.timestamp += Duration::minutes(3);
        }
        if msg.sender.display_name == "Mia Lin" && dice.percent(4) {
            msg.sender.display_name = "Mia Lln".into();
            msg.sender.id = "u_misread".into();
        }
    }
    out
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
struct Count {
    messages: usize,
    lost: usize,
    extra: usize,
    wrong_pair: usize,
    wrong_sender: usize,
    wrong_text: usize,
}

/// What makes a message the one it is: two that nobody could tell apart may stand for each other.
fn key(chat: &[True], i: usize) -> (i64, usize, String) {
    let t = &chat[i];
    let minute = if t.kind == MessageType::System {
        0
    } else {
        t.at.timestamp() / 60
    };
    (minute, t.who, t.text.clone())
}

/// Put the sources into an empty backup one after the other, as the store does, and count.
fn merge(chat: &[True], reads: Vec<Read>) -> Count {
    let mut kept: Vec<MessageRecord> = Vec::new();
    // For each stored message, the true messages its readings are of.
    let mut origin: Vec<Vec<usize>> = Vec::new();
    let mut had = vec![false; chat.len()];
    for read in reads {
        let from: Vec<usize> = read.iter().map(|(_, i)| *i).collect();
        from.iter().for_each(|&i| had[i] = true);
        let out = merge_history_slice(&kept, read.into_iter().map(|(m, _)| m).collect());
        assert_eq!(out.left_out, 0);
        let same = |a: &Sender, b: &Sender| out.people.is_same(a, b);
        for (msg, e) in &out.matched {
            let index: usize = msg.id[4..].parse().unwrap();
            kept[*e].add_readings_of(msg, same);
            origin[*e].push(index);
        }
        let placed = out.to_backfill.into_iter().zip(out.backfilled_from);
        for (n, ((position, msg), i)) in placed.enumerate() {
            kept.insert(position + n, msg);
            origin.insert(position + n, vec![from[i]]);
        }
        for (msg, i) in out.to_append.into_iter().zip(out.appended_from) {
            kept.push(msg);
            origin.push(vec![from[i]]);
        }
    }
    let key = |i: usize| self::key(chat, i);
    let mut count = Count {
        messages: had.iter().filter(|h| **h).count(),
        ..Count::default()
    };
    let mut balance: BTreeMap<_, isize> = BTreeMap::new();
    for i in (0..chat.len()).filter(|&i| had[i]) {
        *balance.entry(key(i)).or_default() += 1;
    }
    for (msg, from) in kept.iter().zip(&origin) {
        *balance.entry(key(from[0])).or_default() -= 1;
        if from.iter().any(|&i| key(i) != key(from[0])) {
            count.wrong_pair += 1;
        }
        let truth = &chat[from[0]];
        let exported = msg
            .all_readings()
            .iter()
            .any(|r| r.source.method == ReadingMethod::TxtExport);
        let own = truth.who == 0 && msg.sender.display_name == "本人";
        let named = truth.kind == MessageType::System
            || own
            || msg.sender.display_name == PEOPLE[truth.who];
        if exported && !named {
            count.wrong_sender += 1;
        }
        if exported && msg.text.as_deref() != Some(&truth.text) {
            count.wrong_text += 1;
        }
    }
    if std::env::var("GLB_SHOW").is_ok() {
        for (key, n) in balance.iter().filter(|(_, n)| **n != 0) {
            println!("{n} {key:?}");
            for (msg, from) in kept.iter().zip(&origin) {
                if from.iter().any(|&i| self::key(chat, i) == *key) {
                    let read: Vec<_> = msg
                        .readings
                        .iter()
                        .map(|r| (r.source.method, &r.untold))
                        .collect();
                    println!(
                        "    {from:?} {} {} {:?} {read:?}",
                        msg.timestamp, msg.sender.display_name, msg.text
                    );
                }
            }
        }
    }
    count.lost = balance.values().filter(|n| **n > 0).sum::<isize>() as usize;
    count.extra = -balance.values().filter(|n| **n < 0).sum::<isize>() as usize;
    count
}

fn total(reads: impl Fn(&[True], &mut Dice) -> Vec<Read>) -> Count {
    let mut sum = Count::default();
    // More of them on request: `GLB_CHATS=40`.
    let chats = std::env::var("GLB_CHATS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(10);
    for seed in 0..chats {
        let mut dice = Dice(seed);
        let chat = chat(&mut dice, 500);
        let reads = reads(&chat, &mut dice);
        let one = merge(&chat, reads);
        sum.messages += one.messages;
        sum.lost += one.lost;
        sum.extra += one.extra;
        sum.wrong_pair += one.wrong_pair;
        sum.wrong_sender += one.wrong_sender;
        sum.wrong_text += one.wrong_text;
    }
    println!("{sum:?}");
    sum
}

fn assert_exact(sum: Count) {
    let exact = Count {
        messages: sum.messages,
        ..Count::default()
    };
    assert_eq!(sum, exact);
}

#[test]
fn the_export_and_the_window_make_one_chat() {
    assert_exact(total(|c, d| vec![export(c), tree(c, d)]));
    assert_exact(total(|c, d| vec![tree(c, d), export(c)]));
}

#[test]
fn an_export_of_a_part_between_two_readings_of_the_window() {
    let sum = total(|c, d| {
        let half = c.len() / 2;
        vec![tree(c, d), export(&c[..half]), tree(c, d)]
    });
    assert!((sum.lost + sum.extra) * 2000 <= sum.messages, "{sum:?}");
    assert_eq!((sum.wrong_sender, sum.wrong_text), (0, 0), "{sum:?}");
}

#[test]
fn pictures_beside_the_other_sources_lose_and_double_almost_nothing() {
    for sum in [
        total(|c, d| vec![export(c), pictures(c, d)]),
        total(|c, d| vec![pictures(c, d), export(c)]),
        total(|c, d| vec![tree(c, d), pictures(c, d), export(c)]),
    ] {
        let wrong = sum.lost + sum.extra + sum.wrong_pair;
        assert!(wrong * 500 <= sum.messages, "{sum:?}");
        assert!(sum.lost * 2000 <= sum.messages, "{sum:?}");
        assert_eq!((sum.wrong_sender, sum.wrong_text), (0, 0), "{sum:?}");
    }
}
