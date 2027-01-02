//! A clock for the tests of a run: it goes on only when the program has printed something new.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::time::Duration;

/// How far the clock goes each time. Less than a stall of 1 s, so that a program that was not seen to print is ended long before the limit.
const STEP: Duration = Duration::from_millis(250);

pub(crate) struct PrintClock {
    printed: AtomicU64,
    steps: AtomicU64,
}

impl PrintClock {
    pub(crate) const fn new() -> PrintClock {
        PrintClock {
            printed: AtomicU64::new(0),
            steps: AtomicU64::new(0),
        }
    }

    /// The time now that the program has printed this many bytes in all.
    pub(crate) fn now(&self, printed: u64) -> Duration {
        if self.printed.swap(printed, SeqCst) != printed {
            self.steps.fetch_add(1, SeqCst);
        }
        self.stands_at()
    }

    pub(crate) fn stands_at(&self) -> Duration {
        let steps = u32::try_from(self.steps.load(SeqCst)).expect("the run was ended long before");
        STEP * steps
    }
}
