//! A gate a test holds closed and opens itself (user decision 395): the far side of a fake waits on it, so "the other side has
//! not answered yet" is a state the test sets, not a stretch of real time it hopes to outlast. Five tests had each hand-rolled this
//! as a `Mutex<Receiver<()>>`.
//!
//! Cloning shares the gate. [`Gate::wait`] returns once the gate is opened and, as a hang detector only (ER-12), after
//! [`HANG_GUARD`](crate::wait::HANG_GUARD) if nobody opens it, so a fake thread never outlives a failed test for ever. Opening is
//! idempotent. A test that must not leave the far side held on a panic keeps the [`Opener`] from [`Gate::opener`], which opens
//! the gate when dropped.

use crate::wait::HANG_GUARD;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

#[derive(Default)]
struct State {
    open: bool,
    /// How many `wait` calls are inside the gate right now (a test waits on this to know the far side has arrived).
    waiting: usize,
}

/// A closed-until-opened gate, shared by every clone.
#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<State>, Condvar)>);

impl Gate {
    /// A closed gate.
    pub fn new() -> Gate {
        Gate::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the gate: every waiter, now and later, goes on.
    pub fn open(&self) {
        self.state().open = true;
        self.0.1.notify_all();
    }

    /// Whether the gate has been opened.
    pub fn is_open(&self) -> bool {
        self.state().open
    }

    /// How many threads are waiting inside the gate right now.
    pub fn waiting(&self) -> usize {
        self.state().waiting
    }

    /// Blocks until the gate is opened, or [`HANG_GUARD`] has passed (a hang detector, never the verdict). Returns whether it was
    /// opened.
    pub fn wait(&self) -> bool {
        self.wait_within(HANG_GUARD)
    }

    /// [`Gate::wait`] with a bound of the caller's.
    pub fn wait_within(&self, guard: Duration) -> bool {
        let mut state = self.state();
        state.waiting += 1;
        self.0.1.notify_all();
        let (mut state, _) = self
            .0
            .1
            .wait_timeout_while(state, guard, |s| !s.open)
            .unwrap_or_else(PoisonError::into_inner);
        state.waiting -= 1;
        state.open
    }

    /// Blocks the test thread until `n` threads are waiting inside the gate (the far side has arrived and is held), at most
    /// [`HANG_GUARD`]; panics naming `what` when they never do.
    pub fn wait_for_waiters(&self, what: &str, n: usize) {
        let state = self.state();
        let (state, timeout) = self
            .0
            .1
            .wait_timeout_while(state, HANG_GUARD, |s| s.waiting < n)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            !timeout.timed_out() || state.waiting >= n,
            "{what}: {n} waiter(s) never reached the gate"
        );
    }

    /// A guard that opens the gate when dropped, so a failing test never leaves the far side held.
    pub fn opener(&self) -> Opener {
        Opener(self.clone())
    }
}

impl std::fmt::Debug for Gate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state();
        f.debug_struct("Gate")
            .field("open", &state.open)
            .field("waiting", &state.waiting)
            .finish()
    }
}

/// Opens its [`Gate`] when dropped.
pub struct Opener(Gate);

impl Drop for Opener {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_waiter_stays_held_until_the_test_opens_the_gate() {
        let gate = Gate::new();
        let went_on = Arc::new(AtomicBool::new(false));
        let t = {
            let (gate, went_on) = (gate.clone(), went_on.clone());
            std::thread::spawn(move || {
                let opened = gate.wait();
                went_on.store(true, Ordering::SeqCst);
                opened
            })
        };
        // The waiter is inside the gate; it cannot have gone on, because nothing has opened the gate (an event, not a window).
        gate.wait_for_waiters("the waiter", 1);
        assert!(!went_on.load(Ordering::SeqCst) && !gate.is_open());
        gate.open();
        assert!(t.join().unwrap(), "released by the open, not by the guard");
        assert!(went_on.load(Ordering::SeqCst));
        assert_eq!(gate.waiting(), 0);
    }

    #[test]
    fn an_opened_gate_lets_a_later_waiter_straight_through() {
        let gate = Gate::new();
        gate.open();
        assert!(gate.wait_within(Duration::from_secs(30)));
    }

    #[test]
    fn a_gate_nobody_opens_ends_at_the_guard_and_says_so() {
        let gate = Gate::new();
        // A hang detector with a tiny bound, to show the guard ends the wait and reports it was not opened.
        // clock: the bound under test is the guard itself; the gate is never opened, so only the guard can end it.
        assert!(!gate.wait_within(Duration::from_millis(20)));
    }

    #[test]
    fn a_gate_prints_whether_it_is_open_and_who_waits() {
        let gate = Gate::new();
        assert_eq!(format!("{gate:?}"), "Gate { open: false, waiting: 0 }");
        gate.open();
        assert_eq!(format!("{gate:?}"), "Gate { open: true, waiting: 0 }");
    }

    #[test]
    fn dropping_the_opener_opens_the_gate() {
        let gate = Gate::new();
        drop(gate.opener());
        assert!(gate.is_open());
    }
}
