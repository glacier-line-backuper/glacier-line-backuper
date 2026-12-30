//! Who is who when two sources call one person by different names.

use glb_model::{Sender, UNKNOWN_SENDER_ID, is_own_placeholder};
use std::collections::HashMap;

/// Names of one source that stand for a name of the other, learned from the messages both have.
#[derive(Debug, Clone, Default)]
pub struct People {
    /// `(name in the backup, name in the source)`.
    same: Vec<(String, String)>,
}

impl People {
    /// Learn from pairs of names on one message. Two names are one person where most messages
    /// of either are messages of the other: one misread name among many right ones is not.
    pub(crate) fn learn<'a>(pairs: impl Iterator<Item = (&'a Sender, &'a Sender)>) -> Self {
        let mut stored_total: HashMap<&str, usize> = HashMap::new();
        let mut incoming_total: HashMap<&str, usize> = HashMap::new();
        let mut together: HashMap<(&str, &str), usize> = HashMap::new();
        for (stored, incoming) in pairs {
            if stored.id == UNKNOWN_SENDER_ID || incoming.id == UNKNOWN_SENDER_ID {
                continue;
            }
            let (a, b) = (stored.display_name.trim(), incoming.display_name.trim());
            *stored_total.entry(a).or_default() += 1;
            *incoming_total.entry(b).or_default() += 1;
            *together.entry((a, b)).or_default() += 1;
        }
        let same = together
            .into_iter()
            .filter(|((a, b), count)| {
                a != b && count * 2 >= stored_total[a] && count * 2 >= incoming_total[b]
            })
            .map(|((a, b), _)| (a.to_string(), b.to_string()))
            .collect();
        Self { same }
    }

    pub fn is_same(&self, a: &Sender, b: &Sender) -> bool {
        let (a, b) = (a.display_name.trim(), b.display_name.trim());
        a == b
            || (is_own_placeholder(a) && is_own_placeholder(b))
            || self
                .same
                .iter()
                .any(|(x, y)| (x == a && y == b) || (x == b && y == a))
    }
}
