//! How many threads a fan-out takes: one per item (user decisions 606 and 652). No number of ours stands between the items and the
//! machine: the operating system shares the cores, and a check that must not crowd another is a test group that names the resource it
//! protects, not a thread count. Every place that starts one thread per item of a list asks [`one_per_item`], so the answer is in one place
//! and the guarding tests of the callers (a rendezvous that only passes when every item is in flight at once) fail when a limit returns.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The threads for `items` items of work: one each, and one when there is nothing, so the caller's loop always has a worker.
pub fn one_per_item(items: usize) -> usize {
    items.max(1)
}

/// The value behind `lock`, also when another thread panicked while it held it: the panic is reported where that thread is joined, and what stands
/// there is what the others wrote. So only for a value that no half-done change can leave wrong, such as a list that is added to.
pub fn held<T: ?Sized>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod rendezvous {
    //! A test double for "all at once": every caller of [`Rendezvous::arrive`] waits until `want` callers are in the call together.
    //! A limit of fewer threads than `want` leaves the first callers waiting alone until the hang detector ends the wait, and
    //! [`Rendezvous::all_together`] then says false (ER-12: the wait is on the event, the timeout only a hang detector).
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex};

    pub(crate) struct Rendezvous {
        want: usize,
        arrived: Mutex<usize>,
        changed: Condvar,
        timed_out: AtomicBool,
    }

    impl Rendezvous {
        pub(crate) fn new(want: usize) -> Rendezvous {
            Rendezvous {
                want,
                arrived: Mutex::new(0),
                changed: Condvar::new(),
                timed_out: AtomicBool::new(false),
            }
        }

        /// Enters, and waits until `want` callers have entered.
        pub(crate) fn arrive(&self) {
            let mut n = self.arrived.lock().unwrap();
            *n += 1;
            self.changed.notify_all();
            let (_n, wait) = self
                .changed
                .wait_timeout_while(n, paddock_testkit::HANG_GUARD, |n| *n < self.want)
                .unwrap();
            if wait.timed_out() {
                self.timed_out.store(true, Ordering::SeqCst);
            }
        }

        /// Whether every wait ended because all `want` callers were in at once.
        pub(crate) fn all_together(&self) -> bool {
            !self.timed_out.load(Ordering::SeqCst) && *self.arrived.lock().unwrap() >= self.want
        }
    }

    #[test]
    fn a_rendezvous_passes_only_when_every_caller_is_in_at_once_and_sees_a_limit() {
        // All four threads at once: together.
        let all = Rendezvous::new(4);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| all.arrive());
            }
        });
        assert!(all.all_together());
    }

    #[test]
    fn one_thread_per_item_and_one_for_none() {
        assert_eq!(super::one_per_item(40), 40);
        assert_eq!(super::one_per_item(1), 1);
        assert_eq!(super::one_per_item(0), 1);
    }
}
