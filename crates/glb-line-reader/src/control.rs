//! Holding a run back and letting it go on, from outside the reading itself.
//!
//! While chats are read from LINE's window, the user cannot use that window. So a run can be
//! asked to pause: by the cover the reader puts over LINE's window, or by the program that
//! started the reader, through its input. The reading stops between two chats, never inside one.

use chrono::{Datelike, NaiveDate};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// What a run tells while it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// The reading stands still; LINE is the user's again.
    Paused,
    Resumed,
    /// So many chats are read, of so many (0: not known).
    Progress {
        done: usize,
        total: usize,
    },
}

/// Where a run stands, shared between the reading, the cover and the input.
pub struct Control {
    wanted: AtomicBool,
    parked: AtomicBool,
    stop: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
    /// Messages of the chat read so far, and the oldest day reached (counted from the year 1;
    /// 0: none yet).
    messages: AtomicUsize,
    oldest: AtomicI32,
    began: OnceLock<Instant>,
    /// Whether the cover is shrunk to its bar, so that LINE can be seen; the reading goes on.
    hidden: AtomicBool,
    /// Whether nothing at all is shown over LINE.
    bare: AtomicBool,
    notify: Box<dyn Fn(Notice) + Send + Sync>,
}

impl Default for Control {
    fn default() -> Self {
        Self::new(|_| {})
    }
}

impl Control {
    pub fn new(notify: impl Fn(Notice) + Send + Sync + 'static) -> Self {
        Self {
            wanted: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
            messages: AtomicUsize::new(0),
            oldest: AtomicI32::new(0),
            began: OnceLock::new(),
            hidden: AtomicBool::new(false),
            bare: AtomicBool::new(false),
            notify: Box::new(notify),
        }
    }

    /// Ask the run to pause after the chat it is reading, or to go on.
    pub fn want_pause(&self, pause: bool) {
        self.wanted.store(pause, Ordering::SeqCst);
    }

    /// Ask the run to end after the chat it is reading.
    pub fn want_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn pause_wanted(&self) -> bool {
        self.wanted.load(Ordering::SeqCst)
    }

    /// Whether the reading stands still right now.
    pub fn parked(&self) -> bool {
        self.parked.load(Ordering::SeqCst)
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// How many chats are read, of how many (0: not known).
    pub fn progress(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::SeqCst),
            self.total.load(Ordering::SeqCst),
        )
    }

    pub fn set_progress(&self, done: usize, total: usize) {
        let before = (
            self.done.swap(done, Ordering::SeqCst),
            self.total.swap(total, Ordering::SeqCst),
        );
        if before != (done, total) {
            (self.notify)(Notice::Progress { done, total });
        }
    }

    /// How many messages of the chat are read, and back to which day.
    pub fn read(&self) -> (usize, Option<NaiveDate>) {
        let day = self.oldest.load(Ordering::SeqCst);
        (
            self.messages.load(Ordering::SeqCst),
            (day != 0)
                .then(|| NaiveDate::from_num_days_from_ce_opt(day))
                .flatten(),
        )
    }

    pub fn set_read(&self, messages: usize, oldest: Option<NaiveDate>) {
        self.messages.store(messages, Ordering::SeqCst);
        self.oldest.store(
            oldest.map_or(0, |day| day.num_days_from_ce()),
            Ordering::SeqCst,
        );
    }

    /// The time shown counts from the first call.
    pub fn begin(&self) {
        self.began.get_or_init(Instant::now);
    }

    pub fn elapsed(&self) -> Duration {
        self.began.get().map_or(Duration::ZERO, Instant::elapsed)
    }

    /// Shrink the cover to its bar or put it up again. The reading goes on either way.
    pub fn hide_cover(&self, hide: bool) {
        self.hidden.store(hide, Ordering::SeqCst);
    }

    pub fn cover_hidden(&self) -> bool {
        self.hidden.load(Ordering::SeqCst)
    }

    /// Show nothing at all over LINE. To be said before the reading begins.
    pub fn without_cover(&self) {
        self.bare.store(true, Ordering::SeqCst);
    }

    pub fn shows_cover(&self) -> bool {
        !self.bare.load(Ordering::SeqCst)
    }

    /// Called by the reading between two chats: stands still for as long as a pause is wanted.
    /// Tells whether it stood still (LINE's window may look different now) and whether the run
    /// is to end.
    pub fn between_chats(&self) -> Passed {
        let mut waited = false;
        while self.pause_wanted() && !self.stopping() {
            if !waited {
                waited = true;
                self.parked.store(true, Ordering::SeqCst);
                (self.notify)(Notice::Paused);
            }
            sleep(Duration::from_millis(150));
        }
        if waited {
            self.parked.store(false, Ordering::SeqCst);
            (self.notify)(Notice::Resumed);
        }
        Passed {
            waited,
            stop: self.stopping(),
        }
    }
}

/// What [`Control::between_chats`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passed {
    pub waited: bool,
    pub stop: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_run_stands_still_while_a_pause_is_wanted() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let control = Arc::new(Control::new({
            let told = Arc::clone(&told);
            move |notice| told.lock().unwrap().push(notice)
        }));
        assert_eq!(
            control.between_chats(),
            Passed {
                waited: false,
                stop: false
            }
        );
        control.want_pause(true);
        let other = Arc::clone(&control);
        let resume = std::thread::spawn(move || {
            while !other.parked() {
                sleep(Duration::from_millis(10));
            }
            other.want_pause(false);
        });
        let passed = control.between_chats();
        resume.join().unwrap();
        assert!(passed.waited && !passed.stop);
        assert_eq!(*told.lock().unwrap(), [Notice::Paused, Notice::Resumed]);

        // A run that is to end does not wait for a pause to be over.
        control.want_pause(true);
        control.want_stop();
        assert!(control.between_chats().stop);
    }

    #[test]
    fn hiding_the_cover_holds_nothing_up() {
        let control = Control::default();
        control.hide_cover(true);
        assert!(control.cover_hidden() && control.shows_cover());
        assert!(!control.pause_wanted());
        assert_eq!(
            control.between_chats(),
            Passed {
                waited: false,
                stop: false
            }
        );
        let day = NaiveDate::from_ymd_opt(2026, 1, 31);
        control.set_read(12, day);
        assert_eq!(control.read(), (12, day));
    }

    #[test]
    fn progress_is_told_when_it_changes() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let control = Control::new({
            let told = Arc::clone(&told);
            move |notice| told.lock().unwrap().push(notice)
        });
        control.set_progress(1, 9);
        control.set_progress(1, 9);
        control.set_progress(2, 9);
        assert_eq!(told.lock().unwrap().len(), 2);
    }
}
