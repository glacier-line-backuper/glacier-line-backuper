//! Keeps the screen of the Mac from being taken away while LINE is read. Where nobody touches the
//! Mac for a while, the screen saver comes up by itself, also where no password is asked for: it
//! counts as a locked screen, and behind that no app tells what its windows show.

use super::{Cf, CfRef};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: CfRef, level: u32, name: CfRef, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// As long as this is there, neither the screen saver comes up nor does the display go dark for
/// want of use. A user who locks the screen does lock it. The system forgets it with the process.
pub(super) struct Awake(u32);

impl Awake {
    /// `None` where the system does not take it; LINE can be read all the same.
    pub(super) fn begin() -> Option<Self> {
        const ON: u32 = 255;
        let kind = Cf::string("PreventUserIdleDisplaySleep");
        let name = Cf::string("LINE is backed up");
        let mut id = 0;
        // SAFETY: both strings are live, and `id` is written on success.
        let taken = unsafe { IOPMAssertionCreateWithName(kind.0, ON, name.0, &mut id) } == 0;
        taken.then_some(Self(id))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the number is of an assertion this process made, released once.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_told_while_it_is_there_and_no_longer() {
        let held = || {
            let told = std::process::Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()
                .expect("pmset runs");
            let pid = format!("pid {}(", std::process::id());
            (String::from_utf8_lossy(&told.stdout).lines())
                .any(|line| line.contains(&pid) && line.contains("PreventUserIdleDisplaySleep"))
        };
        let awake = Awake::begin().expect("the system takes it");
        assert!(held());
        drop(awake);
        assert!(!held());
    }
}
