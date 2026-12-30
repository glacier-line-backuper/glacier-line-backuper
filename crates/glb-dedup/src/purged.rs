//! Messages that were removed for good, or put away in an archive: what is kept of them is
//! enough to recognise each of them again, whichever source brings it, and tells nothing of
//! what they said.
//!
//! Every message has an entry with its fingerprint, as version 0.2.0 wrote it, and one with
//! the marks of all its readings: `<fingerprint>:<flags>,<mark>,<mark>...`. Version 0.2.0
//! goes by the first and leaves the second alone.

use crate::{People, message_fingerprint_hex};
use glb_model::{
    MessageRecord, Reading, Said, UNKNOWN_SENDER_ID, Untold, comparable_content,
    is_own_placeholder, with_one_sign_each,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};

/// A source that shows only the beginning of a message shows at least so much of it.
const BEGINNING: usize = 30;

/// So many signs are not said by two people in the same minute by chance.
const NOT_BY_CHANCE: usize = 8;

#[derive(Debug, Clone, Default)]
struct Entry {
    fingerprint: String,
    /// Empty for a message that version 0.2.0 removed.
    flags: String,
    marks: HashSet<String>,
}

/// The messages of a chat that are not to be stored again. One entry stands for one message:
/// of two that are alike the user may have removed only one.
#[derive(Debug, Clone, Default)]
pub struct Purged {
    entries: Vec<Entry>,
}

/// What one source says of a message, as marks to compare: with and without who wrote it.
struct Seen {
    exact: [String; 2],
    /// The same with one sign for every small picture in the text.
    unnamed: [String; 2],
    beginning: Option<[String; 2]>,
    /// That there was a message: a source that does not know the kind of one says no more.
    any: [String; 2],
    /// The day before, that day and the next, for a time that was not told.
    days: [String; 3],
    minute: i64,
    content: String,
    /// The user without a name.
    own: bool,
    /// The source did not tell who wrote it.
    nobody: bool,
    nameless_picture: bool,
    cut: bool,
    untold_kind: bool,
    untold_time: bool,
}

fn mark(kind: char, minute: i64, sender: &str, value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(minute.to_le_bytes());
    hasher.update(sender.trim().as_bytes());
    hasher.update(b"\0");
    hasher.update(value.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..10].iter().map(|b| format!("{b:02x}")).collect();
    format!("{kind}{hex}")
}

impl Seen {
    fn of(reading: &Reading, said: &Said) -> Self {
        let minute = said.timestamp.timestamp().div_euclid(60);
        let sender = said.sender.display_name.as_str();
        // Capital letters tell who wrote it apart from "nobody told".
        let both = |kind: char, value: &str| {
            [
                mark(kind, minute, sender, value),
                mark(kind.to_ascii_uppercase(), minute, "", value),
            ]
        };
        let content = comparable_content(said.msg_type, said.text.as_deref());
        let (unnamed, nameless_picture) = with_one_sign_each(&content);
        let beginning: String = content.chars().take(BEGINNING).collect();
        Self {
            exact: both('c', &content),
            unnamed: both('p', &unnamed),
            beginning: (beginning.chars().count() == BEGINNING).then(|| both('b', &beginning)),
            any: both('k', ""),
            days: [-1, 0, 1].map(|by| mark('d', minute.div_euclid(24 * 60) + by, sender, &content)),
            minute,
            own: is_own_placeholder(sender),
            nobody: said.sender.id == UNKNOWN_SENDER_ID,
            content,
            nameless_picture,
            cut: reading.cut,
            untold_kind: !reading.tells(Untold::Kind),
            untold_time: !reading.tells(Untold::Time),
        }
    }

    fn all_of(message: &MessageRecord) -> Vec<Self> {
        message
            .said_by_all()
            .iter()
            .map(|(reading, said)| Self::of(reading, said))
            .collect()
    }
}

impl Entry {
    fn of(message: &MessageRecord) -> Self {
        let mut flags = BTreeSet::new();
        let mut marks = HashSet::new();
        let all = Seen::all_of(message);
        // Where another source told the kind, only its words count.
        let nobody_knew_the_kind = all.iter().all(|seen| seen.untold_kind);
        for seen in all {
            marks.extend(seen.exact);
            marks.extend(seen.unnamed);
            marks.extend(seen.beginning.into_iter().flatten());
            marks.extend(seen.any);
            marks.insert(seen.days[1].clone());
            for (flag, is_set) in [
                ('o', seen.own),
                ('s', seen.nobody),
                ('n', seen.nameless_picture),
                ('c', seen.cut),
                ('u', nobody_knew_the_kind),
                ('t', seen.untold_time),
            ] {
                if is_set {
                    flags.insert(flag);
                }
            }
        }
        Self {
            fingerprint: message_fingerprint_hex(message),
            flags: flags.into_iter().collect(),
            marks,
        }
    }

    fn is_exactly(&self, fingerprint: &str, seen: &[Seen]) -> bool {
        self.fingerprint == fingerprint || seen.iter().any(|s| self.marks.contains(&s.exact[0]))
    }

    /// Whether this is the message given to somebody else: a source may be wrong about who wrote it.
    fn is_of_somebody_else(&self, seen: &[Seen]) -> bool {
        seen.iter()
            .any(|s| s.content.chars().count() >= NOT_BY_CHANCE && self.marks.contains(&s.exact[1]))
    }

    /// Whether this is the message in other words, as far as sources are known to differ.
    /// `others` are the names of the people in the chat beside the user, `name` who wrote it.
    fn is_likely(
        &self,
        seen: &[Seen],
        name: &str,
        others: &HashSet<&str>,
        people: &People,
    ) -> bool {
        let has = |marks: &[String; 2], either: bool| {
            self.marks.contains(&marks[0]) || (either && self.marks.contains(&marks[1]))
        };
        let flag = |flag: char| self.flags.contains(flag);
        seen.iter().any(|s| {
            let is_of_another = || {
                others
                    .iter()
                    .any(|name| self.marks.contains(&mark('c', s.minute, name, &s.content)))
            };
            let either = s.nobody
                || flag('s')
                || (flag('o') && !others.contains(name))
                || (s.own && !is_of_another());
            let by_another_name = || {
                people
                    .other_names(name)
                    .any(|name| self.marks.contains(&mark('c', s.minute, name, &s.content)))
            };
            has(&s.exact, either)
                || by_another_name()
                || ((s.untold_time || flag('t'))
                    && s.days.iter().any(|day| self.marks.contains(day)))
                || ((s.nameless_picture || flag('n')) && has(&s.unnamed, either))
                || ((s.cut || flag('c'))
                    && s.beginning.as_ref().is_some_and(|marks| has(marks, either)))
                || ((s.untold_kind || flag('u')) && has(&s.any, either))
        })
    }
}

impl Purged {
    /// From the strings [`Purged::to_strings`] or version 0.2.0 wrote.
    pub fn from_strings(strings: Vec<String>) -> Self {
        let (with_marks, plain): (Vec<_>, Vec<_>) =
            strings.into_iter().partition(|entry| entry.contains(':'));
        let mut with_marks: Vec<Option<Entry>> = with_marks
            .iter()
            .filter_map(|entry| {
                let (fingerprint, rest) = entry.split_once(':')?;
                let mut parts = rest.split(',').map(str::to_string);
                Some(Some(Entry {
                    fingerprint: fingerprint.to_string(),
                    flags: parts.next()?,
                    marks: parts.collect(),
                }))
            })
            .collect();
        let entries = plain
            .into_iter()
            .map(|fingerprint| {
                with_marks
                    .iter_mut()
                    .find(|entry| entry.as_ref().is_some_and(|e| e.fingerprint == fingerprint))
                    .and_then(Option::take)
                    .unwrap_or(Entry {
                        fingerprint,
                        ..Entry::default()
                    })
            })
            .collect();
        Self { entries }
    }

    pub fn to_strings(&self) -> Vec<String> {
        let mut strings: Vec<String> = Vec::with_capacity(self.entries.len() * 2);
        for entry in &self.entries {
            strings.push(entry.fingerprint.clone());
            if !entry.marks.is_empty() {
                let mut marks: Vec<&str> = entry.marks.iter().map(String::as_str).collect();
                marks.sort_unstable();
                strings.push(format!(
                    "{}:{},{}",
                    entry.fingerprint,
                    entry.flags,
                    marks.join(",")
                ));
            }
        }
        strings
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn add(&mut self, message: &MessageRecord) {
        self.entries.push(Entry::of(message));
    }

    /// Add what another list of the same chat has more.
    pub fn merge(&mut self, other: Self) {
        let mut have: HashMap<String, usize> = HashMap::new();
        for entry in &self.entries {
            *have.entry(entry.fingerprint.clone()).or_default() += 1;
        }
        for entry in other.entries {
            match have.get_mut(&entry.fingerprint) {
                Some(count) if *count > 0 => *count -= 1,
                _ => self.entries.push(entry),
            }
        }
    }

    /// Take out the entries of these messages, each once, and tell which of the messages had
    /// one. `others` are the names of the people in the chat beside the user.
    /// `people` tells which names of the source and of the chat are one person.
    pub fn take(
        &mut self,
        messages: &[&MessageRecord],
        others: &HashSet<&str>,
        people: &People,
    ) -> Vec<bool> {
        if self.entries.is_empty() {
            return vec![false; messages.len()];
        }
        // The other words of one message must not use up the entry of another that is the very
        // same: those are looked for first. Last come those given to somebody else, when the
        // entries of all who are named rightly are taken.
        let mut found = vec![false; messages.len()];
        let mut left: Vec<Option<Entry>> = self.entries.drain(..).map(Some).collect();
        let seen: Vec<(String, Vec<Seen>)> = messages
            .iter()
            .map(|m| (message_fingerprint_hex(m), Seen::all_of(m)))
            .collect();
        let mut by_mark: HashMap<&str, Vec<usize>> = HashMap::new();
        let copy = left.clone();
        for (index, entry) in copy.iter().flatten().enumerate() {
            by_mark.entry(&entry.fingerprint).or_default().push(index);
            for mark in &entry.marks {
                by_mark.entry(mark).or_default().push(index);
            }
        }
        for pass in 0..3 {
            for (index, (fingerprint, seen)) in seen.iter().enumerate() {
                if found[index] {
                    continue;
                }
                let name = messages[index].sender.display_name.trim();
                let mut candidates: Vec<usize> = std::iter::once(fingerprint)
                    .chain(seen.iter().flat_map(|s| {
                        s.exact
                            .iter()
                            .chain(&s.unnamed)
                            .chain(s.beginning.iter().flatten())
                            .chain(&s.any)
                            .chain(&s.days)
                    }))
                    .filter_map(|mark| by_mark.get(mark.as_str()))
                    .flatten()
                    .copied()
                    .collect();
                candidates.sort_unstable();
                candidates.dedup();
                let entry = candidates.into_iter().find(|&at| {
                    left[at].as_ref().is_some_and(|entry| match pass {
                        0 => entry.is_exactly(fingerprint, seen),
                        1 => entry.is_likely(seen, name, others, people),
                        _ => entry.is_of_somebody_else(seen),
                    })
                });
                if let Some(at) = entry {
                    left[at] = None;
                    found[index] = true;
                }
            }
        }
        self.entries = left.into_iter().flatten().collect();
        found
    }
}
