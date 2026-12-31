//! Linux boottime includes suspend. Monotonic time excludes it. Comparing
//! them avoids a login service, a polling timer and wall-clock adjustments.
use rustix::time::{ClockId, clock_gettime};
use std::time::Duration;

#[derive(Default)]
pub(in crate::compositor::state::api) struct SuspendClock(Option<Duration>);

impl SuspendClock {
    pub(super) fn resumed(&mut self) -> bool {
        let boot = Duration::try_from(clock_gettime(ClockId::Boottime)).unwrap();
        let awake = Duration::try_from(clock_gettime(ClockId::Monotonic)).unwrap();
        self.observe(boot.saturating_sub(awake))
    }

    fn observe(&mut self, slept: Duration) -> bool {
        // Descheduling between the reads can only lower this sample. Never
        // let that make the following sample look like a resume.
        let previous = self.0.get_or_insert(slept);
        let resumed = slept.saturating_sub(*previous) >= Duration::from_millis(500);
        *previous = (*previous).max(slept);
        resumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_each_suspend_once_and_ignores_sampling_jitter() {
        let mut clock = SuspendClock::default();
        for (ms, expected) in [
            (5000, false),
            (3000, false),
            (5001, false),
            (6000, true),
            (6001, false),
            (600_000, true),
        ] {
            assert_eq!(clock.observe(Duration::from_millis(ms)), expected);
        }
    }
}
