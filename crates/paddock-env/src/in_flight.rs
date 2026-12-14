//! The "operation in flight" signal (user decision 397, 2026-12-13): every long-running port says, read-only, how many of its
//! operations have begun and not yet ended.
//!
//! A test that must act while an operation runs (cancel it, kill its worker, show that it blocks another) waits on this count
//! instead of sleeping for a guessed time: [`InFlight::in_flight`] reaching `n` is the event. A port counts an operation from the
//! moment its call is accepted, so one that waits for a lock or a free slot is counted too. The count is a query: it changes nothing.
//!
//! A port holds one [`InFlightCount`], calls [`InFlightCount::begin`] at the top of each operation and keeps the returned guard until
//! the operation ends (on return, error or panic: the guard counts down in `Drop`), and implements [`InFlight`] by reading it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A port's read-only view of the operations it is running or has queued.
pub trait InFlight {
    /// How many operations have begun and not ended (queued ones included).
    fn in_flight(&self) -> usize;

    /// How many operations have begun since the port was made, ended ones included. It never goes down, so a test that must
    /// act on an operation that may already be over (a cancel that accepts both outcomes) waits on this and cannot miss it.
    fn begun(&self) -> usize;
}

/// The count a port keeps. Cheap to clone: all clones share one count.
#[derive(Debug, Clone, Default)]
pub struct InFlightCount(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    running: AtomicUsize,
    begun: AtomicUsize,
}

impl InFlightCount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts one operation until the returned guard is dropped.
    #[must_use = "the operation counts only while the guard is held"]
    pub fn begin(&self) -> InFlightGuard {
        self.0.running.fetch_add(1, Ordering::SeqCst);
        self.0.begun.fetch_add(1, Ordering::SeqCst);
        InFlightGuard(self.0.clone())
    }
}

impl InFlight for InFlightCount {
    fn in_flight(&self) -> usize {
        self.0.running.load(Ordering::SeqCst)
    }

    fn begun(&self) -> usize {
        self.0.begun.load(Ordering::SeqCst)
    }
}

/// One operation in flight; counts it down when dropped.
#[derive(Debug)]
pub struct InFlightGuard(Arc<Counts>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_counts_from_begin_until_its_guard_drops() {
        let count = InFlightCount::new();
        assert_eq!(count.in_flight(), 0);
        let first = count.begin();
        let second = count.clone().begin();
        assert_eq!(count.in_flight(), 2, "clones share the count");
        drop(first);
        assert_eq!(count.in_flight(), 1);
        drop(second);
        assert_eq!(count.in_flight(), 0);
        assert_eq!(count.begun(), 2, "an ended operation still counts as begun");
    }

    #[test]
    fn a_panicking_operation_counts_down_too() {
        let count = InFlightCount::new();
        let c = count.clone();
        let ended = std::thread::spawn(move || {
            let _guard = c.begin();
            panic!("the operation failed");
        })
        .join();
        assert!(ended.is_err());
        assert_eq!(count.in_flight(), 0);
    }

    #[test]
    fn reading_the_count_changes_nothing() {
        let count = InFlightCount::new();
        let _guard = count.begin();
        assert_eq!((count.in_flight(), count.in_flight()), (1, 1));
    }
}
