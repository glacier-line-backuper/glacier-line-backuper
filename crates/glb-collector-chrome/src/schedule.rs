//! Decides when the next automatic backup is due.

use chrono::{DateTime, Duration, FixedOffset};

const MIN_INTERVAL_MINUTES: u32 = 5;
const FIRST_RETRY_MINUTES: i64 = 5;

pub(crate) struct ScheduleInput {
    pub now: DateTime<FixedOffset>,
    pub interval_minutes: u32,
    /// Random deviation in percent, so that requests do not follow a machine-like rhythm.
    pub jitter_percent: i64,
    pub last_success: Option<DateTime<FixedOffset>>,
    /// Time of the latest failed attempt and number of consecutive failures.
    pub last_failure: Option<(DateTime<FixedOffset>, u32)>,
    pub woke_from_sleep: bool,
}

impl ScheduleInput {
    pub(crate) fn is_due(&self) -> bool {
        // The first backup is started by the user after choosing the chats.
        let Some(last_success) = self.last_success else {
            return false;
        };
        if self.woke_from_sleep {
            return true;
        }
        let interval =
            Duration::minutes(i64::from(self.interval_minutes.max(MIN_INTERVAL_MINUTES)));
        if let Some((failed_at, failures)) = self.last_failure {
            let backoff =
                Duration::minutes(FIRST_RETRY_MINUTES << failures.saturating_sub(1).min(8));
            if self.now - failed_at < backoff.min(interval.max(Duration::hours(1))) {
                return false;
            }
        }
        self.now - last_success >= interval * (100 + self.jitter_percent as i32) / 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> DateTime<FixedOffset> {
        DateTime::UNIX_EPOCH.fixed_offset() + Duration::minutes(minute)
    }

    fn input(now: i64) -> ScheduleInput {
        ScheduleInput {
            now: at(now),
            interval_minutes: 30,
            jitter_percent: 0,
            last_success: Some(at(0)),
            last_failure: None,
            woke_from_sleep: false,
        }
    }

    #[test]
    fn runs_once_per_interval_and_after_wake() {
        assert!(!input(29).is_due());
        assert!(input(30).is_due());
        assert!(
            ScheduleInput {
                jitter_percent: -10,
                ..input(27)
            }
            .is_due()
        );
        assert!(
            ScheduleInput {
                woke_from_sleep: true,
                ..input(1)
            }
            .is_due()
        );
        assert!(
            !ScheduleInput {
                last_success: None,
                ..input(99)
            }
            .is_due()
        );
    }

    #[test]
    fn failures_back_off() {
        let failed = |now, failures| ScheduleInput {
            last_failure: Some((at(100), failures)),
            ..input(now)
        };
        assert!(!failed(104, 1).is_due());
        assert!(failed(105, 1).is_due());
        assert!(!failed(115, 3).is_due());
        assert!(failed(120, 3).is_due());
        assert!(failed(160, 30).is_due());
    }
}
