//! What of reading LINE's window in bulk needs no Windows: how large a part is asked for at
//! once, and whether two readings of the same window told the same.

use crate::ui::{Node, Role};
use std::time::Duration;

/// The longest LINE's window may be held by one question. LINE answers where it also draws,
/// so while it answers it does not move.
const LONGEST: Duration = Duration::from_millis(1000);

/// How a list is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grasp {
    /// The list with everything in it, in one question.
    List,
    /// The rows first, then each row with everything in it.
    Rows,
    /// Every element on its own, each of its properties one question.
    Single,
}

/// Chooses the [`Grasp`]: the largest one that LINE answered well so far.
#[derive(Debug, Default)]
pub struct Pace {
    by_rows: bool,
    failures: u8,
    never: bool,
}

impl Pace {
    /// Ask for every element on its own from the beginning.
    pub fn single() -> Self {
        Self {
            never: true,
            ..Self::default()
        }
    }

    pub fn grasp(&self) -> Grasp {
        if self.never || self.failures >= 2 {
            Grasp::Single
        } else if self.by_rows {
            Grasp::Rows
        } else {
            Grasp::List
        }
    }

    /// A whole list took so long in one question.
    pub fn took(&mut self, time: Duration) {
        self.by_rows |= time > LONGEST;
    }

    /// The rows were told: what failed before was a moment's matter.
    pub fn answered(&mut self) {
        self.failures = 0;
    }

    /// A question was not answered. Smaller ones are asked next, then single ones.
    pub fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.by_rows = true;
    }
}

/// How far two readings of the same part of a window tell different things.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Unlike {
    /// Elements that are in one reading only, or are called or sorted otherwise.
    pub elements: usize,
    /// Elements that are the same but for where they are.
    pub places: usize,
}

/// Lay two readings over each other, element by element, in their order.
pub fn unlike(one: &[Node], other: &[Node]) -> Unlike {
    let mut found = Unlike::default();
    for index in 0..one.len().max(other.len()) {
        match (one.get(index), other.get(index)) {
            (Some(a), Some(b)) => {
                if a.role != b.role
                    || a.native_role != b.native_role
                    || a.label != b.label
                    || a.value != b.value
                {
                    found.elements += 1;
                } else if a.frame != b.frame {
                    found.places += 1;
                }
                let inner = unlike(&a.children, &b.children);
                found.elements += inner.elements;
                found.places += inner.places;
            }
            (Some(alone), None) | (None, Some(alone)) => found.elements += alone.walk().len(),
            (None, None) => {}
        }
    }
    found
}

/// The lists of a window that are not inside another list, parents before children, each
/// with how deep it lies.
pub fn outer_lists(root: &Node) -> Vec<(&Node, usize)> {
    let mut found = Vec::new();
    let mut open = vec![(root, 0)];
    while let Some((node, depth)) = open.pop() {
        if node.role == Role::List {
            found.push((node, depth));
        } else {
            open.extend(node.children.iter().rev().map(|child| (child, depth + 1)));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Frame;

    fn node(role: Role, label: &str, y: f64, children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: "made up".to_string(),
            label: label.to_string(),
            value: String::new(),
            frame: Frame {
                x: 0.0,
                y,
                width: 100.0,
                height: 20.0,
            },
            handle: 0,
            children,
        }
    }

    #[test]
    fn a_list_that_takes_long_is_asked_for_by_rows_then_singly() {
        let mut pace = Pace::default();
        pace.took(Duration::from_millis(900));
        assert_eq!(pace.grasp(), Grasp::List);
        pace.took(Duration::from_millis(1100));
        // A quick answer later does not take the larger question up again.
        pace.took(Duration::from_millis(10));
        assert_eq!(pace.grasp(), Grasp::Rows);
        pace.failed();
        assert_eq!(pace.grasp(), Grasp::Rows);
        pace.answered();
        pace.failed();
        assert_eq!(pace.grasp(), Grasp::Rows);
        pace.failed();
        assert_eq!(pace.grasp(), Grasp::Single);
        assert_eq!(Pace::single().grasp(), Grasp::Single);
    }

    #[test]
    fn readings_that_differ_are_counted() {
        let row = |label, y| {
            node(
                Role::Row,
                label,
                y,
                vec![node(Role::Text, label, y, vec![])],
            )
        };
        let one = vec![row("a", 0.0), row("b", 20.0)];
        assert_eq!(unlike(&one, &one.clone()), Unlike::default());
        // One moved row: it and what is in it.
        let moved = vec![row("a", 0.0), row("b", 21.0)];
        assert_eq!(
            unlike(&one, &moved),
            Unlike {
                elements: 0,
                places: 2
            }
        );
        // One other word, and one row more, with what is in it.
        let other = vec![row("a", 0.0), row("c", 20.0), row("d", 40.0)];
        assert_eq!(unlike(&one, &other).elements, 4);
        assert_eq!(unlike(&other, &one).elements, 4);
        // The same rows in another order are not the same reading.
        let turned = vec![row("b", 20.0), row("a", 0.0)];
        assert_eq!(unlike(&one, &turned).elements, 4);
    }

    #[test]
    fn lists_in_rows_are_not_lists_of_the_window() {
        let inner = node(Role::List, "inner", 5.0, vec![]);
        let chats = node(
            Role::List,
            "chats",
            0.0,
            vec![node(Role::Row, "", 5.0, vec![inner])],
        );
        let messages = node(Role::List, "messages", 0.0, vec![]);
        let pane = node(Role::Other, "", 0.0, vec![messages]);
        let root = node(Role::Window, "", 0.0, vec![chats, pane]);
        let found: Vec<(&str, usize)> = outer_lists(&root)
            .into_iter()
            .map(|(list, depth)| (list.label.as_str(), depth))
            .collect();
        assert_eq!(found, [("chats", 1), ("messages", 2)]);
    }
}
