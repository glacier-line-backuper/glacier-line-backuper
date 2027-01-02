//! Second look at the messages that found no exact counterpart: sources write one message
//! differently, leave out what LINE did not show them, and misread.
//!
//! Two messages are only put together on evidence (time, sender, place among their neighbours
//! and what they say). Without it both are kept: a message shown twice can be seen and deleted,
//! a lost one cannot.

use crate::fingerprint::{OccurrenceMatch, minute_key};
use glb_model::{
    MessageRecord, MessageType, ReadingMethod, UNKNOWN_SENDER_ID, Untold, comparable_content,
    without_picture_names,
};
use std::collections::{BTreeMap, HashMap};

/// How far around its place a message without a time is looked for.
const REACH: usize = 200;
/// How far beside its place such a message may stand in the backup.
const ASIDE: usize = 3;
/// Texts are compared up to this length.
const COMPARED: usize = 300;

struct Seen {
    minutes: Vec<i64>,
    day: i64,
    timeless: bool,
    recognized: bool,
    cut: bool,
    kindless: bool,
    senderless: bool,
    system: bool,
    contents: Vec<Vec<char>>,
}

impl Seen {
    fn of(msg: &MessageRecord) -> Self {
        let content = |kind, text: Option<&str>| -> Vec<char> {
            comparable_content(kind, text).chars().collect()
        };
        let mut seen = Self {
            minutes: vec![minute_key(msg)],
            day: (msg.timestamp.timestamp() + i64::from(msg.timestamp.offset().local_minus_utc()))
                .div_euclid(86_400),
            timeless: !msg.time_is_told(),
            recognized: false,
            cut: false,
            kindless: msg.msg_type == MessageType::Unknown,
            senderless: msg.sender.id == UNKNOWN_SENDER_ID,
            system: msg.msg_type == MessageType::System,
            contents: vec![content(msg.msg_type, msg.text.as_deref())],
        };
        if !msg.readings.is_empty() {
            seen.recognized = msg
                .readings
                .iter()
                .all(|r| r.source.method == ReadingMethod::Recognition);
            seen.cut = msg.readings.iter().all(|r| r.cut);
            seen.kindless |= msg.readings.iter().all(|r| !r.tells(Untold::Kind));
        }
        for reading in &msg.readings {
            if let Some(at) = reading.timestamp {
                seen.minutes.push(at.timestamp().div_euclid(60));
            }
            if reading.text.is_some() || reading.msg_type.is_some() {
                seen.contents.push(content(
                    reading.msg_type.unwrap_or(msg.msg_type),
                    reading.text.as_deref().or(msg.text.as_deref()),
                ));
            }
        }
        seen
    }

    fn not_text(content: &[char]) -> bool {
        content.first() == Some(&'\u{1}')
    }

    /// How much two messages say the same, 0 to 100.
    fn likeness(&self, other: &Self) -> u32 {
        let mut best = 0;
        for a in &self.contents {
            for b in &other.contents {
                best = best.max(self.likeness_of(other, a, b));
                if best == 100 {
                    return best;
                }
            }
        }
        best
    }

    fn likeness_of(&self, other: &Self, a: &[char], b: &[char]) -> u32 {
        if a == b {
            return 100;
        }
        if self.system != other.system {
            return 0;
        }
        match (Self::not_text(a), Self::not_text(b)) {
            (true, true) if self.system => alike(a, b),
            (true, true) if self.kindless || other.kindless => 90,
            (true, false) | (false, true) if self.kindless || other.kindless => 40,
            (false, false) => {
                let text = |chars: &[char]| chars.iter().collect::<String>();
                if let Some((a, b)) = without_picture_names(&text(a), &text(b)) {
                    if a == b {
                        return 100;
                    }
                    let (a, b): (Vec<_>, Vec<_>) = (a.chars().collect(), b.chars().collect());
                    return alike(&a, &b);
                }
                let cut = (self.cut && b.starts_with(a)) || (other.cut && a.starts_with(b));
                let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
                if cut && !short.is_empty() {
                    95
                } else if short.len() >= 6 && long.windows(short.len()).any(|w| w == short) {
                    // A link with the title of its page, a card with its caption.
                    85
                } else {
                    alike(a, b)
                }
            }
            _ => 0,
        }
    }
}

/// Share of the characters two texts have in common, in order; 100 for the same text.
fn alike(a: &[char], b: &[char]) -> u32 {
    let (a, b) = (&a[..a.len().min(COMPARED)], &b[..b.len().min(COMPARED)]);
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 100;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    ((longest - row[b.len()]) * 100 / longest) as u32
}

fn names_alike(a: &str, b: &str) -> bool {
    let chars = |s: &str| s.trim().to_lowercase().chars().collect::<Vec<_>>();
    alike(&chars(a), &chars(b)) >= 50
}

/// The matched neighbours of an incoming message: their places in the backup.
struct Slot {
    before: Option<usize>,
    after: Option<usize>,
}

pub(crate) fn pair_leftovers(
    existing: &[MessageRecord],
    incoming: &[MessageRecord],
    matches: &mut OccurrenceMatch,
) {
    let open: Vec<usize> = (0..incoming.len())
        .filter(|&i| matches.existing_for(i).is_none())
        .collect();
    if open.is_empty() {
        return;
    }
    let stored: HashMap<usize, Seen> = (0..existing.len())
        .filter(|&e| !matches.is_existing_matched(e))
        .map(|e| (e, Seen::of(&existing[e])))
        .collect();
    if stored.is_empty() {
        return;
    }
    let mut by_minute: HashMap<i64, Vec<usize>> = HashMap::new();
    for e in 0..existing.len() {
        if let Some(seen) = stored.get(&e) {
            for (n, minute) in seen.minutes.iter().enumerate() {
                if !seen.minutes[..n].contains(minute) {
                    by_minute.entry(*minute).or_default().push(e);
                }
            }
        }
    }
    let read: HashMap<usize, Seen> = open.iter().map(|&i| (i, Seen::of(&incoming[i]))).collect();

    // Messages of one minute.
    let slots = find_slots(incoming.len(), matches);
    let mut found: Vec<(u32, usize, usize)> = Vec::new();
    for &i in &open {
        let seen = &read[&i];
        if seen.timeless {
            continue;
        }
        for &e in by_minute.get(&seen.minutes[0]).into_iter().flatten() {
            if stored[&e].timeless {
                continue;
            }
            let score = same_minute_score(
                matches,
                (&existing[e], &stored[&e]),
                (&incoming[i], seen),
                between(&slots[i], e),
            );
            if score > 0 {
                found.push((score, i, e));
            }
        }
    }
    take_best(found, matches);

    // Messages a source gave no time for, and times that were misread: by what they say and
    // where they stand.
    let slots = find_slots(incoming.len(), matches);
    let mut found: Vec<(u32, usize, usize)> = Vec::new();
    for &i in &open {
        if matches.existing_for(i).is_some() {
            continue;
        }
        let seen = &read[&i];
        let slot = &slots[i];
        let from = slot.before.map_or(0, |b| b + 1);
        let to = slot.after.unwrap_or(existing.len());
        let (from, to) = match (slot.before, slot.after) {
            (None, Some(_)) => (from.max(to.saturating_sub(REACH)), to),
            _ => (from, to.min(from + REACH)),
        };
        // Something without a time may have been put a little beside its place before.
        let (from, to) = (from.saturating_sub(ASIDE), (to + ASIDE).min(existing.len()));
        for e in from..to {
            let Some(other) = stored.get(&e) else {
                continue;
            };
            if matches.is_existing_matched(e) || other.day != seen.day {
                continue;
            }
            let timeless = seen.timeless || other.timeless;
            let misread = seen.recognized || other.recognized;
            // It was sent after what stands before it and before what stands after it.
            let fits = |untold: (&[MessageRecord], usize), told: i64| {
                let (messages, at) = untold;
                let next = messages[at + 1..]
                    .iter()
                    .take(REACH)
                    .find(|m| m.time_is_told())
                    .map_or(i64::MAX, minute_key);
                (minute_key(&messages[at])..=next).contains(&told)
            };
            let possible = match (seen.timeless, other.timeless) {
                (true, false) => fits((incoming, i), other.minutes[0]),
                (false, true) => fits((existing, e), seen.minutes[0]),
                _ => true,
            };
            if !possible && !misread {
                continue;
            }
            if !timeless && !misread {
                continue;
            }
            let like = seen.likeness(other);
            let long = seen.contents[0].len() >= 4;
            let enough = if timeless {
                like >= if misread { 60 } else { 90 }
            } else {
                like >= 80
                    && slot.before.is_some()
                    && slot.after.is_some()
                    && (long || (like == 100 && between(slot, e)))
            };
            if enough
                && (seen.senderless
                    || other.senderless
                    || matches.may_be_same_sender(&existing[e], &incoming[i]))
            {
                // Of several that say the same, the one nearest to its place.
                let place = slot.before.map_or(to, |b| b + 1);
                let far = place.abs_diff(e).min(REACH) as u32;
                found.push((like * 1000 - far, i, e));
            }
        }
    }
    take_best(found, matches);
    pair_once_a_day(&stored, &read, existing, incoming, matches);
    pair_by_the_clock((existing, &stored), (incoming, &read), matches);
}

/// A card has one text in an export (what a notification says of it) and another in LINE's
/// window (what is written on it). An account that sends nothing else has not one word in common
/// in the two. Where the times of the two agree almost to the last message, those of one minute
/// and one sender are the same ones, in their order, if both have equally many.
fn pair_by_the_clock(
    (existing, stored): (&[MessageRecord], &HashMap<usize, Seen>),
    (incoming, read): (&[MessageRecord], &HashMap<usize, Seen>),
    matches: &mut OccurrenceMatch,
) {
    /// So many different minutes must agree.
    const MINUTES: usize = 8;
    let by_minute = |messages: &[MessageRecord]| {
        let mut minutes: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
        for (at, m) in messages.iter().enumerate() {
            if m.time_is_told() {
                minutes.entry(minute_key(m)).or_default().push(at);
            }
        }
        minutes
    };
    let (kept, new) = (by_minute(existing), by_minute(incoming));
    let (Some(from), Some(to)) = (
        kept.keys().next().max(new.keys().next()),
        kept.keys().next_back().min(new.keys().next_back()),
    ) else {
        return;
    };
    if kept.is_empty() || new.is_empty() || from > to {
        return;
    }
    let count = |side: &BTreeMap<i64, Vec<usize>>| -> usize {
        side.range(from..=to).map(|(_, all)| all.len()).sum()
    };
    let both: Vec<(&Vec<usize>, &Vec<usize>)> = kept
        .range(from..=to)
        .filter_map(|(minute, e)| Some((e, new.get(minute)?)))
        .collect();
    let agree: usize = both.iter().map(|(e, i)| e.len().min(i.len())).sum();
    if both.len() < MINUTES || agree * 10 < count(&kept).max(count(&new)) * 9 {
        return;
    }
    // Where something is sent every minute, the times agree whatever was sent: they say something
    // only if they would not agree as well a minute off.
    let off = (kept.range(from..=to))
        .filter(|(minute, _)| new.contains_key(&(**minute + 1)))
        .count();
    if off * 2 > both.len() {
        return;
    }
    for (e, i) in both {
        if e.len() != i.len() {
            continue;
        }
        let e = e.iter().filter(|e| !matches.is_existing_matched(**e));
        let i = i.iter().filter(|i| matches.existing_for(**i).is_none());
        let pairs: Vec<(usize, usize)> = i.copied().zip(e.copied()).collect();
        let alike = pairs.iter().all(|&(i, e)| {
            let (Some(a), Some(b)) = (read.get(&i), stored.get(&e)) else {
                return false;
            };
            // What is no text in both has nothing that could be written in two ways.
            let texts = !Seen::not_text(&a.contents[0]) || !Seen::not_text(&b.contents[0]);
            let kinds = (a.kindless || !Seen::not_text(&a.contents[0]))
                && (b.kindless || !Seen::not_text(&b.contents[0]));
            texts
                && kinds
                && a.system == b.system
                && !(a.recognized || b.recognized || a.senderless || b.senderless)
                && matches.may_be_same_sender(&existing[e], &incoming[i])
        });
        if alike {
            for (i, e) in pairs {
                matches.pair(i, e);
            }
        }
    }
}

/// What has no time and stands somewhere else than in the other source (a screen is not always
/// read in one go) is known by its words, where each side has them once that day.
fn pair_once_a_day(
    stored: &HashMap<usize, Seen>,
    read: &HashMap<usize, Seen>,
    existing: &[MessageRecord],
    incoming: &[MessageRecord],
    matches: &mut OccurrenceMatch,
) {
    /// The places of a day's equal words in the backup and in the source.
    type Sides = (Vec<usize>, Vec<usize>);
    let mut said: HashMap<(i64, &[char]), Sides> = HashMap::new();
    let tells = |seen: &Seen| seen.contents[0].len() >= 4 && (seen.system || !seen.kindless);
    for (&e, seen) in stored {
        if !matches.is_existing_matched(e) && tells(seen) {
            let sides = said.entry((seen.day, &seen.contents[0])).or_default();
            sides.0.push(e);
        }
    }
    for (&i, seen) in read {
        if matches.existing_for(i).is_none() && tells(seen) {
            let sides = said.entry((seen.day, &seen.contents[0])).or_default();
            sides.1.push(i);
        }
    }
    let mut pairs: Vec<(usize, usize)> = said
        .into_values()
        .filter_map(|(e, i)| match (&e[..], &i[..]) {
            (&[e], &[i]) if stored[&e].timeless || read[&i].timeless => Some((i, e)),
            _ => None,
        })
        .filter(|&(i, e)| matches.may_be_same_sender(&existing[e], &incoming[i]))
        .collect();
    pairs.sort_unstable();
    for (i, e) in pairs {
        matches.pair(i, e);
    }
}

fn same_minute_score(
    matches: &OccurrenceMatch,
    (stored, stored_seen): (&MessageRecord, &Seen),
    (incoming, seen): (&MessageRecord, &Seen),
    in_place: bool,
) -> u32 {
    let like = seen.likeness(stored_seen);
    let length = seen.contents[0].len().min(stored_seen.contents[0].len());
    let misread = seen.recognized || stored_seen.recognized;
    let enough = match (misread, in_place) {
        (true, true) => 0,
        (true, false) => 40,
        (false, true) => 30,
        (false, false) if length >= 12 => 50,
        (false, false) => 80,
    };
    if like < enough {
        return 0;
    }
    let unknown = seen.senderless || stored_seen.senderless;
    let sender = if stored.sender.display_name.trim() == incoming.sender.display_name.trim() {
        3
    } else if unknown {
        // Not knowing who wrote something is no licence to take anything for it.
        if like < 60 {
            return 0;
        }
        1
    } else if matches.may_be_same_sender(stored, incoming) {
        2
    } else if like >= 80
        && ((misread && names_alike(&stored.sender.display_name, &incoming.sender.display_name))
            || length >= 6)
    {
        // The same words of some length in the same minute, each missing where the other is:
        // one source has the wrong name.
        0
    } else {
        return 0;
    };
    1 + like * 10 + sender * 4 + u32::from(in_place) * 100
}

/// Give each message its best partner, the surest pairs first; of equals, the earliest.
fn take_best(mut found: Vec<(u32, usize, usize)>, matches: &mut OccurrenceMatch) {
    found.sort_by_key(|&(score, i, e)| (std::cmp::Reverse(score), i, e));
    for (_, i, e) in found {
        if matches.existing_for(i).is_none() && !matches.is_existing_matched(e) {
            matches.pair(i, e);
        }
    }
}

fn find_slots(count: usize, matches: &OccurrenceMatch) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::with_capacity(count);
    let mut before = None;
    for i in 0..count {
        slots.push(Slot {
            before,
            after: None,
        });
        before = matches.existing_for(i).or(before);
    }
    let mut after = None;
    for i in (0..count).rev() {
        slots[i].after = after;
        after = matches.existing_for(i).or(after);
    }
    slots
}

/// Whether a stored message stands between the counterparts of the neighbours.
fn between(slot: &Slot, e: usize) -> bool {
    matches!((slot.before, slot.after), (Some(b), Some(a)) if b < e && e < a && a - b <= 6)
}
