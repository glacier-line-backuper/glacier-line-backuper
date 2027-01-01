//! What of reading LINE's window in bulk needs no Windows: how large a part is asked for at
//! once, and whether two readings of the same window told the same.

use crate::ui::{Frame, Node, Role};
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

/// The round button with an arrow down that LINE lays over the lower right corner of a chat
/// while it stands further up. It has no name: it is told by its form and place. What is in a
/// list is never taken for it.
pub fn arrow_down(window: &Node, list: Frame) -> Option<&Node> {
    let middle = (
        window.frame.x + window.frame.width / 2.0,
        window.frame.y + window.frame.height / 2.0,
    );
    let (wide, high) = (window.frame.width, window.frame.height);
    let fits = window.role == Role::Button
        && window.label.is_empty()
        && (wide - high).abs() <= 2.0
        && (30.0..=120.0).contains(&wide)
        && middle.0 > list.x + list.width * 0.85
        && middle.0 < list.x + list.width
        && middle.1 > list.bottom() - high * 2.0
        && middle.1 < list.bottom();
    if fits {
        return Some(window);
    }
    window
        .children
        .iter()
        .filter(|inner| inner.role != Role::List)
        .find_map(|inner| arrow_down(inner, list))
}

/// By what a system tells one element of a window from every other.
pub type Id = Vec<i32>;

/// How many rows in a row must be known ones before rows read from the top of a list are
/// laid over those read before.
pub const OVER: usize = 12;
/// How many rows at the top are looked at to see whether older ones came in. (The first may
/// be the day, which stays the first as older messages of that day come in under it.)
pub const FIRST: usize = 3;

/// The rows of one list, gathered from a whole reading and then from its top only, so that a
/// long chat does not have to be told again and again.
#[derive(Default)]
pub struct Gathered {
    ids: Vec<Id>,
    rows: Vec<Node>,
}

/// A row and what is in it, further down by so much.
fn moved(row: &mut Node, by: f64) {
    row.frame.y += by;
    row.children.iter_mut().for_each(|child| moved(child, by));
}

impl Gathered {
    pub fn new(ids: Vec<Id>, rows: Vec<Node>) -> Option<Self> {
        let told = !rows.is_empty() && ids.len() == rows.len() && ids.iter().all(|i| !i.is_empty());
        told.then_some(Self { ids, rows })
    }

    pub fn rows(&self) -> &[Node] {
        &self.rows
    }

    /// Where the first row stands now.
    pub fn stands_at(&mut self, top: f64) {
        let by = self.rows.first().map_or(0.0, |first| top - first.frame.y);
        if by != 0.0 {
            self.rows.iter_mut().for_each(|row| moved(row, by));
        }
    }

    fn is(&self, at: usize, id: &Id, row: &Node) -> bool {
        self.ids.get(at) == Some(id) && self.rows[at].label == row.label
    }

    /// Whether these rows, read from the top of the list, are the first ones known.
    pub fn same_top(&self, top: &[(Id, Node)]) -> bool {
        top.len() >= FIRST.min(self.rows.len())
            && top
                .iter()
                .enumerate()
                .all(|(at, (id, row))| self.is(at, id, row))
    }

    /// Whether rows read from the top of the list reach what is known: the last ones read are
    /// known rows, one after the other. Tells at which known row they begin.
    fn reaches(&self, top: &[(Id, Node)]) -> Option<usize> {
        let over = OVER.min(self.rows.len());
        let run = top.get(top.len().checked_sub(over)?..)?;
        let begins = self.ids.iter().position(|id| *id == run[0].0)?;
        // What stood over them before and is gone can only be the day that went up, or a
        // row that changed: more is not taken for the same list.
        (begins <= FIRST
            && run
                .iter()
                .enumerate()
                .all(|(at, (id, row))| self.is(begins + at, id, row)))
        .then_some(begins)
    }

    /// Lay rows read from the top of the list over what is known, once they reach it.
    pub fn lay(&mut self, top: &mut Vec<(Id, Node)>) -> bool {
        let Some(begins) = self.reaches(top) else {
            return false;
        };
        let over = OVER.min(self.rows.len());
        let (mut ids, mut rows): (Vec<Id>, Vec<Node>) = std::mem::take(top).into_iter().unzip();
        // The known rows went as far as the last one that was read again.
        let by = rows.last().map_or(0.0, |row| {
            row.frame.y - self.rows[begins + over - 1].frame.y
        });
        self.rows.iter_mut().for_each(|row| moved(row, by));
        ids.extend(self.ids.drain(..).skip(begins + over));
        rows.extend(self.rows.drain(..).skip(begins + over));
        (self.ids, self.rows) = (ids, rows);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn top(rows: &[(i32, &str)]) -> Vec<(Id, Node)> {
        rows.iter()
            .map(|(id, label)| (vec![42, *id], node(Role::Row, label, 0.0, vec![])))
            .collect()
    }

    #[test]
    fn rows_from_the_top_are_laid_over_the_known_ones() {
        // Two sentences in turn, many times: only the ids tell the rows apart.
        let words = |id: i32| if id % 2 == 0 { "yes" } else { "no" };
        let known = || {
            let (ids, rows) = top(&(100..140).map(|id| (id, words(id))).collect::<Vec<_>>())
                .into_iter()
                .unzip();
            Gathered::new(ids, rows).unwrap()
        };
        let read =
            |from: i32, to: i32| top(&(from..to).map(|id| (id, words(id))).collect::<Vec<_>>());
        assert!(known().same_top(&read(100, 103)));
        assert!(!known().same_top(&read(98, 101)));
        assert!(!known().same_top(&[]));
        // Not far enough yet, then far enough.
        let mut gathered = known();
        assert!(!gathered.lay(&mut read(80, 105)));
        assert!(gathered.lay(&mut read(80, 112)));
        assert_eq!(
            gathered.ids,
            (80..140).map(|id| vec![42, id]).collect::<Vec<_>>()
        );
        assert_eq!(gathered.rows().len(), 60);
        assert_eq!(gathered.rows()[59].label, words(139));
        // The known rows go along with those that were read again.
        let mut again = read(60, 92);
        again[31].1.frame.y = 500.0;
        assert!(gathered.lay(&mut again));
        assert_eq!(gathered.rows()[32].frame.y, 500.0);
        gathered.stands_at(-40.0);
        assert_eq!(gathered.rows()[32].frame.y, 460.0);
        // The day went up, over what came in under it, and is not there twice.
        let day = |rest: Vec<(Id, Node)>| [top(&[(7, "day")]), rest].concat();
        let (ids, rows) = day(read(100, 140)).into_iter().unzip();
        let mut gathered = Gathered::new(ids, rows).unwrap();
        assert!(gathered.same_top(&day(read(100, 102))));
        assert!(!gathered.same_top(&day(read(90, 92))));
        assert!(!gathered.lay(&mut day(read(90, 101))));
        assert!(gathered.lay(&mut day(read(90, 112))));
        assert_eq!(gathered.rows().len(), 51);
        assert_eq!(
            gathered.rows().iter().filter(|r| r.label == "day").count(),
            1
        );
        // Other words under known ids, or another list: not laid over.
        let mut other = read(80, 112);
        other[30].1.label = "else".to_string();
        assert!(!known().lay(&mut other));
        assert!(!known().lay(&mut read(300, 340)));
        // Known rows would be skipped.
        assert!(!known().lay(&mut read(110, 130)));
        // A list that does not tell its rows apart is not gathered.
        assert!(Gathered::new(vec![vec![]], vec![node(Role::Row, "a", 0.0, vec![])]).is_none());
    }

    #[test]
    fn only_the_arrow_over_the_end_of_the_chat_goes_to_the_newest_message() {
        // As LINE for Windows was seen to lay them out.
        let at = |label: &str, x: f64, y: f64, width: f64, height: f64| {
            let mut button = node(Role::Button, label, y, vec![]);
            (button.frame.x, button.frame.width, button.frame.height) = (x, width, height);
            button
        };
        let mut list = node(
            Role::List,
            "",
            189.0,
            vec![at("", 1391.0, 689.0, 46.0, 46.0)],
        );
        (list.frame.x, list.frame.width, list.frame.height) = (719.0, 720.0, 553.0);
        let place = list.frame;
        let others = vec![
            list,
            at("", 731.0, 153.0, 18.0, 18.0),
            at("", 719.0, 189.0, 680.0, 60.0),
            at("", 1410.0, 204.0, 16.0, 24.0),
            at("send", 1391.0, 689.0, 46.0, 46.0),
        ];
        let window = |children| node(Role::Window, "", 0.0, children);
        assert!(arrow_down(&window(others.clone()), place).is_none());
        let arrow = at("", 1391.0, 689.0, 46.0, 46.0);
        let whole = window(
            [
                others,
                vec![node(Role::Other, "", 0.0, vec![arrow.clone()])],
            ]
            .concat(),
        );
        assert_eq!(arrow_down(&whole, place).unwrap().frame, arrow.frame);
    }
}
