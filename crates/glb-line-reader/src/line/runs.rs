//! Joining two looks by the order of their rows.
//!
//! What a look shows is one unbroken run of the chat. If one row of the last look is known
//! again, all others both looks show follow from it, and every one of them has to read alike.
//! That holds however far a row between them grew or fell together (an expired photo is laid
//! out high and falls together a moment later, which Android does not tell as scrolling), and
//! where two people send each other the same few words day after day.

use super::{
    Entry, Item, Placed, SAME_PLACE, SHIFT, Seen, Sender, Strip, is_day, parse, unlike, way,
};
use chrono::NaiveTime;
use std::collections::HashMap;

/// How far around the last look known rows are searched for it.
const NEAR: f64 = 8_000.0;

/// The rows of earlier looks found again in this one, by their order.
#[derive(Debug, Default)]
pub(super) struct Run {
    /// The [`Placed::id`] of the known row and the place of the new one in the look, from the
    /// oldest on.
    pairs: Vec<(usize, usize)>,
    /// By how many rows this look is ahead of the last one.
    by: isize,
    /// How much there is to say for it.
    says: f64,
    /// How far it is from what the device told, by the row nearest to that.
    off: f64,
    /// Whether it holds a day.
    day: bool,
    /// The first minute in it, and whether there is another one.
    minute: Option<NaiveTime>,
    minutes: bool,
    /// How far its oldest row went.
    pub(super) shift: f64,
    /// Several runs fit, or one with little to say for it, and nothing says which it is.
    pub(super) open: bool,
    /// The looks share no whole row, as is to be expected of so long a way.
    pub(super) none: bool,
    /// And a row cut off in one of them stands just where it was told.
    pub(super) told: bool,
}

fn sender(row: &Seen) -> Sender {
    match &row.entry {
        Entry::Item(Item::Message { sender, .. }) => sender.clone(),
        Entry::Piece { piece, .. } => piece.sender.clone(),
        _ => Sender::Unnamed,
    }
}

fn mark(entry: &Entry) -> bool {
    matches!(entry, Entry::Item(Item::Message { text, .. }) if text.starts_with('['))
}

/// Whether two whole rows can be the same: a mark such as `[照片]` may become another when the
/// picture comes.
fn alike(a: &Entry, b: &Entry) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (
            Entry::Item(Item::Message {
                sender: s,
                text: x,
                time: t,
            }),
            Entry::Item(Item::Message {
                sender: r,
                text: y,
                time: u,
            }),
        ) => {
            s == r
                && t == u
                && x.starts_with('[')
                && y.starts_with('[')
                && (x == parse::MEDIA_PLACEHOLDER || y == parse::MEDIA_PLACEHOLDER)
        }
        _ => false,
    }
}

fn minute(entry: &Entry) -> Option<NaiveTime> {
    match entry {
        Entry::Item(Item::Message { time, .. }) => Some(*time),
        _ => None,
    }
}

impl Run {
    fn count(&mut self, entry: &Entry) {
        self.says += match entry {
            row if is_day(row) => 3.0,
            Entry::Item(Item::Message { .. }) if !mark(entry) => 2.0,
            _ => 1.0,
        };
        self.day |= is_day(entry);
        if let Some(time) = minute(entry) {
            self.minutes |= *self.minute.get_or_insert(time) != time;
        }
    }

    /// Whether it holds a day, or words of two different minutes.
    fn dated(&self) -> bool {
        self.day || self.minutes
    }
}

impl Strip {
    /// The rows known as a whole between two places of the stretch the looks are in.
    fn whole_rows(&self, from: f64, to: f64) -> Vec<&Placed> {
        let mut known: Vec<&Placed> = self
            .rows
            .iter()
            .filter(|row| row.stretch == self.stretch && row.whole())
            .filter(|row| row.at > from && row.at < to)
            .collect();
        known.sort_by(|a, b| a.at.total_cmp(&b.at));
        known
    }

    /// Where the rows of the last look were put, from the first to the last.
    fn last_places(&self) -> Option<(f64, f64)> {
        let places = self.last.iter().map(|row| row.top + self.last_offset);
        let from = places.clone().fold(f64::INFINITY, f64::min);
        let to = places.fold(f64::NEG_INFINITY, f64::max);
        (from <= to).then_some((from, to))
    }

    /// The run of known rows this look shows, for an app that tells its rows and how far the
    /// list went. Nothing if no run fits though the looks ought to share rows: then one of
    /// them came, went or reads otherwise now.
    pub(super) fn run(&self, now: &[Seen], expected: f64) -> Option<Run> {
        if !self.begun || self.read || !self.sure || self.last_ids.len() != self.last.len() {
            return None;
        }
        let (from, to) = self.last_places()?;
        let known = self.whole_rows(from - NEAR, to + NEAR);
        let run = self
            .run_of_last(now, expected, &known)
            .or_else(|| self.by_part(now, expected));
        let certain = |run: &Run| !run.open && (!run.none || run.told);
        if run.as_ref().is_some_and(certain) {
            return run;
        }
        // After steps back the list may stand beyond the last look, at rows of earlier ones.
        match self.run_of_known(now, expected, &known) {
            Some(other) if run.is_none() || !other.open => Some(other),
            _ => run,
        }
    }

    fn run_of_known(&self, now: &[Seen], expected: f64, known: &[&Placed]) -> Option<Run> {
        // (A photo higher than the list may be known by its two ends only: they are left out.)
        let old: Vec<&&Placed> = known.iter().filter(|row| !mark(&row.entry)).collect();
        let fresh: Vec<usize> = (0..now.len())
            .filter(|at| now[*at].whole() && !mark(&now[*at].entry))
            .collect();
        let mut best: Option<Run> = None;
        let mut next = 0.0;
        for by in 1 - old.len() as isize..fresh.len() as isize {
            let mut run = Run::default();
            let mut fits = true;
            for (i, row) in old.iter().enumerate() {
                let j = i as isize + by;
                if j < 0 || j as usize >= fresh.len() {
                    continue;
                }
                let j = fresh[j as usize];
                if !alike(&row.entry, &now[j].entry) {
                    fits = false;
                    break;
                }
                run.pairs.push((row.id, j));
                run.count(&row.entry);
            }
            if !fits {
                continue;
            }
            match &best {
                Some(best) if best.says >= run.says => next = f64::max(next, run.says),
                _ => {
                    next = best.as_ref().map_or(0.0, |best| best.says);
                    best = Some(run);
                }
            }
        }
        let mut best = best.filter(|run| run.says >= 4.0)?;
        // (Two rows of two minutes may read the same on another day.)
        best.open = !best.dated() || best.says < 6.0 || next * 2.0 >= best.says;
        best.shift = self.shift(&best, now)?;
        // The same few words at the same minutes of another day: that the list was thrown back
        // by screens is believed only where a day is seen.
        let span = self.last.first().zip(self.last.last())?;
        let span = span.1.top + span.1.height - span.0.top;
        best.open |= !best.day && (expected - best.shift).abs() > 2.0 * span;
        Some(best)
    }

    fn run_of_last(&self, now: &[Seen], expected: f64, known: &[&Placed]) -> Option<Run> {
        let whole = |rows: &[Seen]| -> Vec<usize> {
            (0..rows.len()).filter(|at| rows[*at].whole()).collect()
        };
        let (old, fresh) = (whole(&self.last), whole(now));
        let (&first_old, &last_old) = old.first().zip(old.last())?;
        let (&first_new, &last_new) = fresh.first().zip(fresh.last())?;
        let mut runs: Vec<Run> = Vec::new();
        'ways: for by in 1 - old.len() as isize..fresh.len() as isize {
            let mut run = Run {
                off: f64::INFINITY,
                ..Run::default()
            };
            for (i, &a) in old.iter().enumerate() {
                let j = i as isize + by;
                if j < 0 || j as usize >= fresh.len() {
                    continue;
                }
                let b = fresh[j as usize];
                if !alike(&self.last[a].entry, &now[b].entry) {
                    continue 'ways;
                }
                if run.pairs.is_empty() {
                    run.by = b as isize - a as isize;
                }
                run.pairs.push((self.last_ids[a], b));
                run.count(&self.last[a].entry);
                run.off = run
                    .off
                    .min((now[b].top - self.last[a].top - expected).abs());
            }
            // The parts at the edges stand right over and under the whole rows.
            if beside(&self.last, now, &fresh, by)
                && beside(now, &self.last, &old, -by)
                && goes_on(&mut run, known, now, &fresh)
                && let Some(shift) = self.shift(&run, now)
            {
                run.shift = shift;
                runs.push(run);
            }
        }
        // A row over a photo that fell went as told, and those under it did not: where they
        // stand is told by the order.
        let told = self.as_told(now, expected);
        if let Some(at) = runs.iter().position(|run| told == Some(run.by)) {
            return Some(runs.swap_remove(at));
        }
        let most = |runs: &[Run], of: &dyn Fn(&Run) -> bool| -> Option<usize> {
            let mut best: Option<usize> = None;
            for (at, run) in runs.iter().enumerate().filter(|(_, run)| of(run)) {
                if best.is_none_or(|best| run.says > runs[best].says) {
                    best = Some(at);
                }
            }
            best
        };
        let exact = |run: &Run| run.off < 2.0 * SAME_PLACE;
        if let Some(at) = most(&runs, &exact) {
            let says = runs[at].says;
            let more = |run: &Run| run.says > 2.0 * says && self.proved(run, expected);
            return Some(runs.swap_remove(most(&runs, &more).unwrap_or(at)));
        }
        // Whether by the told way no whole row is left that both could show.
        let far = if expected > 0.0 {
            self.last[first_old].top + expected > now[last_new].top + SAME_PLACE
        } else {
            self.last[last_old].top + expected < now[first_new].top - SAME_PLACE
        };
        // (One mark or notice that reads like another says nothing against the told way.)
        let best = most(&runs, &|_| true).filter(|at| {
            !(far && runs[*at].off >= SHIFT && (runs[*at].says < 2.0 || told.is_some()))
        });
        let Some(at) = best else {
            // A long message of which only a part is left in view shows how far it went itself.
            if told.is_none()
                && let Some(part) = self.by_part(now, expected)
            {
                return Some(part);
            }
            return far.then(|| Run {
                none: true,
                told: told.is_some(),
                shift: expected,
                ..Run::default()
            });
        };
        let mut best = runs.swap_remove(at);
        // Where photos were seen to fall together, the told way is off by all that fell or by
        // nothing: rows of one minute that are a little off are others that only read alike.
        best.open = !self.proved(&best, expected)
            && (!self.falls.is_empty()
                || best.off >= SHIFT && (best.says < 3.0 || far && best.says < 6.0))
            || runs.iter().any(|run| run.says * 2.0 >= best.says);
        Some(best)
    }

    /// Whether a run can stand nowhere else. (Two rows of two minutes may read the same on
    /// another day.)
    fn proved(&self, run: &Run, expected: f64) -> bool {
        run.day || run.minutes && run.says >= 6.0 || self.fallen(expected - run.shift)
    }

    /// Whether the list was seen to go short by just as much before: photos of one size fall
    /// together alike.
    fn fallen(&self, by: f64) -> bool {
        self.falls
            .iter()
            .any(|fall| (fall - by).abs() < 2.0 * SAME_PLACE)
    }

    /// How far the oldest row of a run went.
    fn shift(&self, run: &Run, now: &[Seen]) -> Option<f64> {
        let (id, new) = *run.pairs.first()?;
        let known = self.rows.iter().find(|row| row.id == id)?;
        Some(now[new].top - (known.at - self.offset))
    }

    /// By how many rows this look is ahead of the last one, by a row that is cut off in one of
    /// them and went just as far as the device told.
    fn as_told(&self, now: &[Seen], expected: f64) -> Option<isize> {
        // (Of an upper end the time is not in view: it may be any row that reads alike.)
        let timed = |row: &Seen| match &row.entry {
            Entry::Piece { upper, piece } => !upper && piece.time.is_some(),
            _ => true,
        };
        for (i, old) in self.last.iter().enumerate().filter(|(_, row)| timed(row)) {
            for (j, new) in now.iter().enumerate().filter(|(_, row)| timed(row)) {
                if !(old.whole() && new.whole())
                    && way(old, new).is_some_and(|way| (way - expected).abs() < 2.0 * SAME_PLACE)
                {
                    return Some(j as isize - i as isize);
                }
            }
        }
        None
    }

    /// Whether this look can be `by` rows ahead of the last one. Each look shows one unbroken
    /// run of the chat: every row both of them show then has to be the same, whole or in part.
    fn in_order(&self, now: &[Seen], by: isize) -> bool {
        let time = |row: &Seen| match &row.entry {
            Entry::Item(Item::Message { time, .. }) => Some(*time),
            Entry::Piece { piece, .. } => piece.time,
            _ => None,
        };
        self.last.iter().enumerate().all(|(i, old)| {
            let at = usize::try_from(i as isize + by).ok();
            let Some(new) = at.and_then(|at| now.get(at)) else {
                return true;
            };
            let (Some(a), Some(b)) = (old.words(), new.words()) else {
                return old.entry == new.entry;
            };
            // (The mark of a picture may become another when the picture comes.)
            let said = a == b || a.starts_with('[') && b.starts_with('[');
            let (from, to) = (sender(old), sender(new));
            let sent = from == to || from == Sender::Unnamed || to == Sender::Unnamed;
            said && sent && time(old).zip(time(new)).is_none_or(|(a, b)| a == b)
        })
    }

    /// How far a message went that is cut off in one of the looks, where it is all they share
    /// and went less far than told: something between fell together. It is believed if it was
    /// off by just what fell together before, or says a lot, and if no other one could be it.
    fn by_part(&self, now: &[Seen], expected: f64) -> Option<Run> {
        if self.as_told(now, expected).is_some() {
            return None;
        }
        // How far each could have gone, and how much it says.
        let mut ways: Vec<(f64, usize)> = Vec::new();
        let mut as_told = false;
        for (i, old) in self.last.iter().enumerate() {
            for (j, new) in now.iter().enumerate() {
                let same = old.words().filter(|words| new.words() == Some(words));
                let Some(words) = same.filter(|words| !words.starts_with('[')) else {
                    continue;
                };
                let (a, b) = (sender(old), sender(new));
                let two = a != b && a != Sender::Unnamed && b != Sender::Unnamed;
                if let (Entry::Piece { upper: false, .. }, Entry::Piece { upper: true, .. }) =
                    (&old.entry, &new.entry)
                    && !two
                {
                    // The two ends of one message, as high as it has to be if it went as told.
                    let high = old.top + old.height + expected - new.top;
                    as_told |= high > old.height.max(new.height) - SAME_PLACE;
                }
                if two || old.whole() && new.whole() || unlike(&old.entry, &new.entry) {
                    continue;
                }
                let within = |way: &f64| expected > 0.0 && *way < expected + SAME_PLACE;
                if let Some(way) = way(old, new).filter(within)
                    && self.in_order(now, j as isize - i as isize)
                {
                    ways.push((way, words.chars().count()));
                }
            }
        }
        let only = |ways: Vec<f64>| (ways.len() == 1).then(|| ways[0]);
        let fell = ways.iter().map(|(way, _)| *way);
        // (Two photos may have fallen at once, but no more than was in view.)
        let (top, low) = self.last.first().zip(self.last.last())?;
        let span = low.top + low.height - top.top;
        let fits = |by: f64| by <= span && (self.fallen(by) || self.fallen(by / 2.0));
        let shift = only(fell.filter(|way| fits(expected - way)).collect()).or_else(|| {
            // (Short ones are said again and again: they say nothing against it.)
            let long = ways.iter().filter(|(_, long)| *long >= 40);
            only(long.map(|(way, _)| *way).collect()).filter(|_| !as_told)
        })?;
        Some(Run {
            none: true,
            told: true,
            shift,
            ..Run::default()
        })
    }

    /// Lays the known rows as this look shows them. A row that changed its height moves what
    /// stands under it. Gives for each row of the look that is known the id of the known one.
    pub(super) fn lay(
        &mut self,
        run: &mut Run,
        now: &[Seen],
        expected: f64,
    ) -> HashMap<usize, usize> {
        self.gaps += usize::from(run.open);
        let fall = expected - run.shift;
        if !run.open && run.dated() && fall >= SHIFT && !self.fallen(fall) {
            self.falls.push(fall);
        }
        let first = self.rows.iter().find(|row| row.id == run.pairs[0].0);
        if let Some(at) = first.map(|row| row.at) {
            let known = self.whole_rows(at - NEAR, at + NEAR);
            let fresh: Vec<usize> = (0..now.len()).filter(|at| now[*at].whole()).collect();
            goes_on(run, &known, now, &fresh);
        }
        run.shift = self.shift(run, now).unwrap_or(run.shift);
        let offset = self.offset - run.shift;
        let place: HashMap<usize, (f64, f64)> = self
            .rows
            .iter()
            .map(|row| (row.id, (row.at, row.height)))
            .collect();
        // From where on, how far that row itself goes, and what is under it.
        let mut shifts: Vec<(f64, f64, f64)> = run
            .pairs
            .iter()
            .filter_map(|(id, new)| {
                let (at, height) = *place.get(id)?;
                let shift = now[*new].top + offset - at;
                Some((at, shift, shift + now[*new].height - height))
            })
            .collect();
        shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
        for row in self
            .rows
            .iter_mut()
            .filter(|row| row.stretch == self.stretch)
        {
            let over = shifts.iter().rev().find(|(at, ..)| row.at >= at - 0.01);
            if let Some((at, own, under)) = over {
                row.at += if row.at <= at + 0.01 { own } else { under };
            }
        }
        for (id, new) in &run.pairs {
            if let Some(row) = self.rows.iter_mut().find(|row| row.id == *id) {
                row.entry = now[*new].entry.clone();
                row.height = now[*new].height;
            }
        }
        // What was cut off at the upper edge goes where its row stands now: a photo between
        // may have fallen together.
        let both = run.pairs.iter().find_map(|(id, new)| {
            let old = self.last_ids.iter().position(|last| last == id)?;
            Some((old, *new))
        });
        if let Some((old, new)) = both {
            for back in 1..=old.min(new) {
                let (part, row) = (&self.last[old - back], &now[new - back]);
                let lower = matches!(part.entry, Entry::Piece { upper: false, .. });
                if !lower || !row.whole() || unlike(&part.entry, &row.entry) {
                    break;
                }
                let id = self.last_ids[old - back];
                if let Some(known) = self
                    .rows
                    .iter_mut()
                    .find(|row| row.id == id && !row.whole())
                {
                    known.at = row.top + row.height - 2.0 * SAME_PLACE + offset;
                }
            }
        }
        run.pairs.iter().map(|(id, new)| (*new, *id)).collect()
    }
}

/// Whether the cut off rows of `look` may be those that stand next to its whole ones in the
/// other look, whose whole rows are `whole`.
fn beside(look: &[Seen], other: &[Seen], whole: &[usize], by: isize) -> bool {
    let Some(first) = look.iter().position(Seen::whole) else {
        return true;
    };
    for step in [-1isize, 1] {
        let mut over = false;
        let mut at = first as isize + step;
        while at >= 0 && (at as usize) < look.len() {
            let row = &look[at as usize];
            let next = &look[(at - step) as usize];
            // (A day cut off by the edge is not told, so a row may be missing between them.)
            let between =
                row.top.max(next.top) - (row.top + row.height).min(next.top + next.height);
            over |= between > 40.0;
            let place = at - first as isize + by;
            if !row.whole()
                && !over
                && place >= 0
                && whole
                    .get(place as usize)
                    .is_some_and(|there| unlike(&row.entry, &other[*there].entry))
            {
                return false;
            }
            at += step;
        }
    }
    true
}

/// Whether a run agrees with the rows earlier looks showed right before and after it, as far as
/// they are known without a hole. Those that do are added to it.
fn goes_on(run: &mut Run, known: &[&Placed], now: &[Seen], fresh: &[usize]) -> bool {
    for step in [-1isize, 1] {
        let end = if step < 0 {
            run.pairs.first()
        } else {
            run.pairs.last()
        };
        let Some(&(id, new)) = end else { return true };
        let Some(mut at) = known.iter().position(|row| row.id == id) else {
            continue;
        };
        let Some(mut j) = fresh.iter().position(|row| *row == new) else {
            continue;
        };
        while let (Some(next), Some(k)) = (at.checked_add_signed(step), j.checked_add_signed(step))
        {
            let (Some(row), Some(&new)) = (known.get(next), fresh.get(k)) else {
                break;
            };
            let (upper, lower) = if step < 0 {
                (row, &known[at])
            } else {
                (&known[at], row)
            };
            if (lower.at - upper.at - upper.height).abs() > 40.0 {
                break;
            }
            if !alike(&row.entry, &now[new].entry) {
                return false;
            }
            let pair = (row.id, new);
            if step < 0 {
                run.pairs.insert(0, pair);
            } else {
                run.pairs.push(pair);
            }
            run.count(&row.entry);
            (at, j) = (next, k);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::*;

    /// Two people who answer each other with the same two texts day after day, photos between.
    /// Some of those are expired: such a row is laid out high each time it comes into view and
    /// falls together, at once or after the next look, and what is under it moves up.
    struct Alike {
        /// What the row is, its height as it stands now, and whether it is an expired photo.
        rows: Vec<(Kind, f64, bool)>,
        fallen: Vec<bool>,
        falling: Vec<usize>,
        /// How far the top of the chat stands over the top of the list.
        position: f64,
        went: f64,
        list: Frame,
        tells: bool,
        random: u64,
    }

    #[derive(Clone)]
    enum Kind {
        Day(NaiveDate),
        /// Whether it is one's own, what it says (nothing: a photo), and when.
        Said(bool, Option<&'static str>, u32),
    }

    const FALLS: f64 = 451.0;
    const LONG: [&str; 3] = [
        "the first of the long ones, which takes several lines on a phone",
        "another long one, which is said more than once in a year as well",
        "and a third, so that two of them can stand near each other",
    ];

    /// The chats read on each height of the list.
    const CHATS: u64 = 3;
    const HEIGHTS: [f64; 4] = [1200.0, 1500.0, 1930.0, 2400.0];

    impl Alike {
        fn new(
            seed: u64,
            days: usize,
            height: f64,
            tells: bool,
            expires: bool,
            long: bool,
        ) -> Self {
            let mut chat = Alike {
                rows: Vec::new(),
                fallen: Vec::new(),
                falling: Vec::new(),
                position: 0.0,
                went: 0.0,
                list: Frame {
                    x: 0.0,
                    y: 270.0,
                    width: 1080.0,
                    height,
                },
                tells,
                random: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            };
            let mut day = NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
            for _ in 0..days {
                day += chrono::Duration::days(1 + i64::from(chat.any(6) == 0));
                chat.rows.push((Kind::Day(day), 97.0, false));
                let mut minute = if chat.any(2) == 0 {
                    460 + chat.any(8)
                } else {
                    1320 + chat.any(50)
                };
                for _ in 0..1 + chat.any(3) {
                    if chat.any(2) == 0 {
                        let own = chat.any(4) == 0;
                        let expired = expires && chat.any(3) > 0;
                        let photo = Kind::Said(own, None, minute);
                        chat.rows.push((photo, 278.0 + FALLS, expired));
                    }
                    if long && chat.any(4) == 0 {
                        // Higher than what is left of the list beside a photo: often cut in two.
                        let text = LONG[chat.any(3) as usize];
                        let height = 200.0 + f64::from(chat.any(5)) * 110.0;
                        let own = chat.any(2) == 0;
                        chat.rows
                            .push((Kind::Said(own, Some(text), minute), height, false));
                    }
                    let asks = Kind::Said(false, Some("tell me when done"), minute);
                    chat.rows.push((asks, 106.0, false));
                    minute += if chat.any(3) == 0 { 0 } else { chat.any(4) };
                    let answers = Kind::Said(true, Some("done now"), minute);
                    chat.rows.push((answers, 106.0, false));
                    minute += if chat.any(3) == 0 {
                        0
                    } else {
                        1 + chat.any(20)
                    };
                }
            }
            chat.fallen = vec![false; chat.rows.len()];
            chat.position = chat.total() - height;
            chat
        }

        fn any(&mut self, of: u32) -> u32 {
            self.random ^= self.random << 13;
            self.random ^= self.random >> 7;
            self.random ^= self.random << 17;
            (self.random >> 24) as u32 % of
        }

        fn total(&self) -> f64 {
            self.rows.iter().map(|row| row.1).sum()
        }

        fn truth(&self) -> Vec<String> {
            let mut day = NaiveDate::MIN;
            let mut all = Vec::new();
            for (kind, ..) in &self.rows {
                match kind {
                    Kind::Day(date) => day = *date,
                    Kind::Said(own, text, minute) => all.push(format!(
                        "{day} {:02}:{:02} {} {}",
                        minute / 60,
                        minute % 60,
                        if *own { "" } else { "Bob" },
                        text.unwrap_or("[照片]")
                    )),
                }
            }
            all
        }

        /// The row as the phone tells it, of which what lies between `top` and `low` is in view.
        fn node(&self, at: usize, top: f64, low: f64, cut: (bool, bool)) -> Node {
            let frame = |x: f64, width: f64| Frame {
                x,
                y: top,
                width,
                height: low - top,
            };
            let all = frame(0.0, 1080.0);
            match &self.rows[at].0 {
                Kind::Day(day) => {
                    use chrono::Datelike;
                    let words = format!("{}月{}日(一)", day.month(), day.day());
                    let words = made(
                        Role::Text,
                        "chat_ui_date_indicator_text",
                        &words,
                        all,
                        vec![],
                    );
                    made(
                        Role::Row,
                        "chat_ui_row_date_indicator",
                        "",
                        all,
                        vec![words],
                    )
                }
                Kind::Said(own, text, minute) => {
                    let bubble = if *own {
                        frame(420.0, 640.0)
                    } else {
                        frame(114.0, 686.0)
                    };
                    let mut inner = Vec::new();
                    if !own && !cut.0 {
                        inner.push(made(
                            Role::Other,
                            "chat_ui_row_thumbnail",
                            "",
                            frame(20.0, 80.0),
                            vec![],
                        ));
                        inner.push(made(
                            Role::Text,
                            "chat_ui_row_sender",
                            "Bob",
                            frame(116.0, 184.0),
                            vec![],
                        ));
                    }
                    let body = match text {
                        Some(text) => {
                            made(Role::Text, "chat_ui_message_text", text, bubble, vec![])
                        }
                        None => made(Role::Other, "chat_ui_row_image", "", bubble, vec![]),
                    };
                    inner.push(made(
                        Role::Other,
                        "chat_ui_row_message_layout",
                        "",
                        bubble,
                        vec![body],
                    ));
                    if !cut.1 {
                        let half = if *minute >= 720 { "下午" } else { "上午" };
                        let time =
                            format!("{half} {}:{:02}", (minute / 60 + 11) % 12 + 1, minute % 60);
                        let place = if *own {
                            frame(300.0, 100.0)
                        } else {
                            frame(850.0, 100.0)
                        };
                        inner.push(made(
                            Role::Text,
                            "chat_ui_row_timestamp",
                            &time,
                            place,
                            vec![],
                        ));
                    }
                    let row = made(
                        Role::Other,
                        "chat_ui_row_swipeable_framelayout",
                        "",
                        all,
                        inner,
                    );
                    made(Role::Row, "", "", all, vec![row])
                }
            }
        }

        fn change(&mut self, at: usize, by: f64) {
            self.rows[at].1 += by;
        }
    }

    impl Screen for Alike {
        fn read(&mut self) -> Result<Node> {
            let title = made(Role::Text, "header_title", "Bob", self.list, vec![]);
            let list = made(
                Role::List,
                "chathistory_message_list",
                "",
                self.list,
                vec![],
            );
            Ok(made(Role::Window, "", "", self.list, vec![title, list]))
        }

        fn rows_in_view(&mut self, list: Frame) -> Result<Vec<Node>> {
            let mut found = Vec::new();
            let mut at = list.y - self.position;
            for row in 0..self.rows.len() {
                let (top, low) = (at, at + self.rows[row].1);
                at = low;
                if low > list.y && top < list.bottom() {
                    let cut = (top < list.y - 80.0, low > list.bottom() + 40.0);
                    found.push(self.node(row, top.max(list.y), low.min(list.bottom()), cut));
                }
            }
            Ok(found)
        }

        fn press(&mut self, _handle: usize) -> Result<()> {
            Ok(())
        }

        fn scroll(&mut self, list: Frame, distance: f64) -> Result<bool> {
            for row in std::mem::take(&mut self.falling) {
                self.change(row, -FALLS);
                self.fallen[row] = true;
            }
            let mut at = 0.0;
            for row in 0..self.rows.len() {
                let mut low = at + self.rows[row].1;
                // One that was out of view is laid out anew each time.
                if self.fallen[row] && (low <= self.position || at >= self.position + list.height) {
                    self.fallen[row] = false;
                    self.change(row, FALLS);
                    if low <= self.position {
                        self.position += FALLS;
                    }
                    low += FALLS;
                }
                at = low;
            }
            let distance = distance.clamp(-list.height * 0.8, list.height * 0.8);
            let part = 0.9 + f64::from(self.any(80)) / 1000.0;
            let before = self.position;
            let most = (self.total() - list.height).max(0.0);
            self.position = (before - (distance * part).round()).clamp(0.0, most);
            self.went = before - self.position;
            let mut at = 0.0;
            for row in 0..self.rows.len() {
                let mut low = at + self.rows[row].1;
                let shown = low > self.position && at < self.position + list.height;
                if shown && self.rows[row].2 && !self.fallen[row] {
                    if self.any(4) == 0 {
                        self.falling.push(row);
                    } else {
                        self.fallen[row] = true;
                        self.change(row, -FALLS);
                        low -= FALLS;
                    }
                }
                at = low;
            }
            let most = (self.total() - list.height).max(0.0);
            self.position = self.position.clamp(0.0, most);
            Ok(true)
        }

        fn scrolled(&self) -> Option<f64> {
            self.tells.then_some(self.went)
        }

        fn waits_for_rest(&self) -> bool {
            true
        }

        fn today(&self) -> NaiveDate {
            NaiveDate::from_ymd_opt(2026, 12, 27).unwrap()
        }

        fn describe(&self) -> String {
            "made up".to_string()
        }
    }

    fn made(role: Role, id: &str, value: &str, frame: Frame, children: Vec<Node>) -> Node {
        Node {
            role,
            native_role: format!("x#{id}"),
            label: String::new(),
            value: value.to_string(),
            frame,
            handle: 0,
            children,
        }
    }

    /// How many lines such chats have, how many are lost and how many too many, how many gaps
    /// are told, and how many chats came out line for line.
    fn read(chats: u64, heights: &[f64], tells: bool, expires: bool, long: bool) -> [usize; 5] {
        let work: Vec<(u64, f64)> = heights
            .iter()
            .flat_map(|height| (1..=chats).map(move |seed| (seed, *height)))
            .collect();
        let one = |&(seed, height): &(u64, f64)| {
            let mut screen = Alike::new(seed, 60, height, tells, expires, long);
            let truth = screen.truth();
            let mut reader = Reader::new(
                &mut screen,
                "line-android",
                Options::default(),
                Arc::new(Control::default()),
            );
            let read = reader.read_open_chat().unwrap();
            let got: Vec<String> = read
                .lines
                .iter()
                .map(|line| {
                    let time = line.time.as_deref().unwrap_or("?");
                    let sender = line.sender.as_deref().unwrap_or("?");
                    format!("{} {time} {sender} {}", line.date, line.text)
                })
                .collect();
            let mut left = truth.clone();
            let mut more = 0;
            for line in &got {
                match left.iter().position(|one| one == line) {
                    Some(at) => drop(left.remove(at)),
                    None => more += 1,
                }
            }
            let whole = usize::from(got == truth);
            if whole == 0 {
                println!(
                    "{height} {seed}: {} of {}, lost {}, too many {more}, gaps {}, {:?}",
                    got.len(),
                    truth.len(),
                    left.len(),
                    read.gaps,
                    read.ended
                );
            }
            [truth.len(), left.len(), more, read.gaps, whole]
        };
        std::thread::scope(|scope| {
            let threads: Vec<_> = work
                .chunks(work.len().div_ceil(8))
                .map(|part| scope.spawn(move || part.iter().map(one).collect::<Vec<_>>()))
                .collect();
            let mut sum = [0; 5];
            for thread in threads {
                for found in thread.join().unwrap() {
                    (0..5).for_each(|at| sum[at] += found[at]);
                }
            }
            sum
        })
    }

    #[test]
    fn chats_of_the_same_two_texts_with_expired_photos_are_read_line_for_line() {
        let found = read(CHATS, &HEIGHTS, true, true, false);
        println!("lines, lost, too many, gaps, whole: {found:?}");
        assert_eq!((found[1], found[2]), (0, 0));
        assert_eq!(found[4], CHATS as usize * HEIGHTS.len());
    }

    #[test]
    fn long_texts_cut_in_two_beside_photos_that_fall_are_read_once() {
        let found = read(CHATS, &HEIGHTS, true, true, true);
        println!("lines, lost, too many, gaps, whole: {found:?}");
        assert_eq!((found[1], found[2]), (0, 0));
        assert_eq!(found[4], CHATS as usize * HEIGHTS.len());
    }

    /// Where the device does not tell how far the list went (the phones do), a guess stays in
    /// chats like these: they are read to their beginning, and all but a few lines are right.
    #[test]
    fn chats_of_the_same_two_texts_are_read_where_only_the_rows_tell_the_way() {
        let found = read(CHATS, &HEIGHTS, false, false, false);
        println!("lines, lost, too many, gaps, whole: {found:?}");
        assert!((found[1] + found[2]) * 100 < found[0], "{found:?}");
    }

    /// LINE on Windows tells a long part of the chat at once, each row as one sentence.
    #[test]
    fn lists_of_the_same_two_texts_are_laid_over_each_other_by_their_order() {
        for seed in 1..=40 {
            let chat = Alike::new(seed, 60, 1500.0, true, false, false);
            let all: Vec<String> = (0..chat.rows.len())
                .map(|at| match &chat.rows[at].0 {
                    Kind::Day(day) => day.to_string(),
                    Kind::Said(own, text, minute) => format!("{own} {text:?} {minute}"),
                })
                .collect();
            let look = |from: usize, to: usize| -> Vec<Seen> {
                let row = |(at, text): (usize, &String)| Seen {
                    text: text.clone(),
                    top: at as f64 * 60.0,
                    height: 60.0,
                    entry: Entry::Sentence(text.clone()),
                };
                all[from..to].iter().enumerate().map(row).collect()
            };
            let mut to = all.len();
            let mut from = to - 60;
            let mut known = look(from, to);
            while from > 0 {
                from = from.saturating_sub(17);
                to = (from + 60).min(all.len());
                let joined;
                (known, joined, _) = laid_over(known, look(from, to));
                assert!(joined);
            }
            let got: Vec<String> = known.into_iter().map(|row| row.text).collect();
            assert_eq!(got, all, "{seed}");
        }
    }
}
