//! The single-flight guard of a background loop (Dyno ADR 0034, decision 3; user decision 240, 2026-12-03).
//!
//! A loop that must run once at a time, and once more for a request that came while it ran, has three moments: the start, the
//! request that meets a running loop, and the decision to end. A lost wake-up is a request that arrives between the loop's last
//! look and its end: it sets a flag and returns, and the loop has already decided to stop. [`SingleFlight`] takes all three under
//! one lock, so the decision to end is made where a request asks, and the lost wake-up cannot be written.
//!
//! ```text
//! let flight = SingleFlight::<()>::new();
//! if flight.ask(()) == Answer::Start {           // the caller starts the loop
//!     loop {
//!         work();
//!         if flight.end().is_none() { break; }    // none asked meanwhile: the guard is free again (same lock)
//!     }                                           // Some(request): the guard stays running; work once more
//! }
//! ```
//!
//! * `P` is the request's payload, kept for the loop when it asks again (the newest request replaces an older one): Debrief's newest
//!   session, or `()` where the request has no content.
//! * `S` is state the guard's own rules need under the same lock (Dyno's re-read gap: when the last read began). It is read and
//!   written only inside [`SingleFlight::ask_with`] and [`SingleFlight::end_with`].
//! * A rule that may refuse a request, or only remember it, is a pure function from the facts to an [`Answer`] that the caller
//!   passes to [`SingleFlight::ask_with`] (guard order: the rules that refuse come before the one that remembers, in one hold of
//!   the lock). Without one, [`SingleFlight::ask`] starts when nothing runs and remembers otherwise.
//!
//! The lock is the guard's own and is never held across the loop's work, so a poisoned lock is recovered: the state is a flag and
//! a payload, consistent after any panic of a caller's closure that ran under it.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// What a request does (the result of [`SingleFlight::ask`] and of a rule given to [`SingleFlight::ask_with`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Nothing runs: the caller starts the loop (the guard now says running).
    Start,
    /// A loop runs: the request is kept, and the loop runs once more before it ends.
    Remember,
    /// Nothing starts and nothing is kept (a rule of the caller refused the request).
    Refuse,
}

struct Inner<P, S> {
    running: bool,
    /// The newest request made while the loop ran, for [`SingleFlight::end`].
    again: Option<P>,
    state: S,
}

/// One loop at a time, with a remembered request that makes it run once more; see the [module](self).
pub struct SingleFlight<P, S = ()> {
    inner: Mutex<Inner<P, S>>,
}

impl<P, S: Default> Default for SingleFlight<P, S> {
    fn default() -> Self {
        SingleFlight::new()
    }
}

impl<P, S: Default> SingleFlight<P, S> {
    /// An idle guard.
    pub fn new() -> Self {
        SingleFlight {
            inner: Mutex::new(Inner {
                running: false,
                again: None,
                state: S::default(),
            }),
        }
    }
}

impl<P, S> SingleFlight<P, S> {
    fn lock(&self) -> MutexGuard<'_, Inner<P, S>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A request: [`Answer::Start`] when no loop runs (the guard marks it running), [`Answer::Remember`] otherwise (the request
    /// replaces any kept one and is served by the running loop's next pass). Never [`Answer::Refuse`].
    pub fn ask(&self, request: P) -> Answer {
        self.ask_with(request, |_, running| {
            if running {
                Answer::Remember
            } else {
                Answer::Start
            }
        })
    }

    /// A request judged by `rule(state, running)`, called once under the lock. The rule may change `state` (for example stamp the
    /// start of a read). [`Answer::Start`] marks the loop running; [`Answer::Remember`] keeps the request (and is the caller's mistake
    /// when nothing runs: the guard then starts instead, so a request is never kept for a loop that does not exist); [`Answer::Refuse`]
    /// keeps nothing.
    pub fn ask_with(&self, request: P, rule: impl FnOnce(&mut S, bool) -> Answer) -> Answer {
        let mut g = self.lock();
        let running = g.running;
        let answer = match rule(&mut g.state, running) {
            Answer::Remember if !running => Answer::Start,
            Answer::Start if running => Answer::Remember,
            other => other,
        };
        match answer {
            Answer::Start => g.running = true,
            Answer::Remember => g.again = Some(request),
            Answer::Refuse => {}
        }
        answer
    }

    /// The loop finished a pass. `Some(request)` when one was kept meanwhile: the guard stays running and the caller runs once more
    /// for it. `None` when none was: the guard is idle again, decided under the lock a request asks under.
    pub fn end(&self) -> Option<P> {
        self.end_with(|_, _| None)
    }

    /// [`end`](Self::end) with a look under the same lock: `own(state, kept)` sees the state and the kept request, if any, and may
    /// return the loop's own request for another pass (for example "a follow-up is still wanted", read where a request asks). It is
    /// treated as a request made before any kept one, so it never replaces a newer request.
    pub fn end_with(&self, own: impl FnOnce(&mut S, Option<&P>) -> Option<P>) -> Option<P> {
        let mut g = self.lock();
        let g = &mut *g;
        if let Some(own) = own(&mut g.state, g.again.as_ref()) {
            g.again.get_or_insert(own);
        }
        let next = g.again.take();
        if next.is_none() {
            g.running = false;
        }
        next
    }

    /// The loop could not start (its thread was not spawned): back to idle, and a request kept meanwhile is dropped with it (the next
    /// request starts a loop of its own).
    pub fn abandon(&self) {
        let mut g = self.lock();
        g.running = false;
        g.again = None;
    }

    /// Whether a loop runs.
    pub fn is_running(&self) -> bool {
        self.lock().running
    }
}
