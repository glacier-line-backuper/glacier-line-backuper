//! Holding a run back and letting it go on, from outside the reading itself.
//!
//! While chats are read from LINE's window, the user cannot use that window. So a run can be
//! asked to pause: by the cover the reader puts over LINE's window, or by the program that
//! started the reader, through its input. The reading stops between two chats, never inside one.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::Duration;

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
