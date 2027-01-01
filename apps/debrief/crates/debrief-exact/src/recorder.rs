//! What .NET reports on one thread, put into the sums: [`stack`](crate::stack) and [`counts`](crate::counts) together.

use crate::counts::{End, ThreadCounts};
use crate::limits;
use crate::settings::Calls;
use crate::stack::{CallStack, Ended, Entered, Method};
use std::ops::Deref;

/// Records one thread. `C` is how the sums are held: borrowed in tests, shared with the writer of the report in the library.
#[derive(Debug)]
pub struct Recorder<C> {
    counts: C,
    stack: CallStack,
    level: Calls,
    unwinding: Option<Method>,
}

impl<C: Deref<Target = ThreadCounts>> Recorder<C> {
    /// A recorder that adds to `counts`.
    pub fn new(counts: C, level: Calls) -> Recorder<C> {
        Recorder {
            counts,
            stack: CallStack::new(if level.follows_the_stack() { limits::DEPTH } else { 0 }),
            level,
            unwinding: None,
        }
    }

    /// Where it adds to.
    pub fn counts(&self) -> &C {
        &self.counts
    }

    /// How many calls are open.
    pub fn open(&self) -> u64 {
        self.stack.open()
    }

    /// A call began. `false`: nothing was recorded.
    #[must_use]
    pub fn enter(&mut self, method: Method, clock: impl FnOnce() -> u64) -> bool {
        if !self.counts.entered(method) {
            return false;
        }
        if self.level.follows_the_stack() {
            match self.stack.enter(method, clock) {
                Entered::Under { caller } => {
                    self.counts.opened(method);
                    if self.level == Calls::Times {
                        self.counts.called(caller, method);
                    }
                }
                Entered::TooDeep => self.counts.too_deep(),
            }
        }
        true
    }

    /// A call ended at `now`, by returning or by a tail call.
    pub fn leave(&mut self, method: Method, how: End, now: u64) {
        self.counts.ended(method, how);
        self.close(method, now);
    }

    /// An exception begins to go through a method. `None`: the method isn't counted.
    pub fn unwind_begins(&mut self, method: Option<Method>) {
        self.unwinding = method;
    }

    /// The exception has left the method that [`Recorder::unwind_begins`] named.
    pub fn unwind_ends(&mut self, now: u64) {
        if let Some(method) = self.unwinding.take() {
            self.counts.ended(method, End::Unwound);
            self.close(method, now);
        }
    }

    /// A new object.
    pub fn allocated(&mut self, class: u32, bytes: u64) {
        self.counts.allocated(self.stack.innermost(), class, bytes);
    }

    fn close(&mut self, method: Method, now: u64) {
        if !self.level.follows_the_stack() {
            return;
        }
        match self.stack.end(method, now) {
            Ended::Call {
                method: open,
                total,
                own,
                expected,
            } => {
                self.counts.closed(open, total, own);
                if !expected {
                    self.counts.mismatch();
                }
            }
            Ended::TooDeep => {}
            Ended::WithoutEnter => self.counts.mismatch(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::counts::{MethodSum, Sums, UNKNOWN_METHOD};

    const OUTER: Method = Method(1);
    const MIDDLE: Method = Method(2);
    const THROWER: Method = Method(3);

    fn sum(entered: u64, left: u64, unwound: u64, total: u64, own: u64) -> MethodSum {
        MethodSum {
            entered,
            left,
            unwound,
            total,
            own,
            ..MethodSum::default()
        }
    }

    /// The same order of events as in the sample `exceptions`: the outer method catches, the two inner ones are unwound.
    fn an_exception(level: Calls, follow: bool) -> Sums {
        let counts = ThreadCounts::default();
        let mut r = Recorder::new(&counts, level);
        for (m, t) in [(OUTER, 0), (MIDDLE, 10), (THROWER, 20)] {
            assert!(r.enter(m, || t));
        }
        if follow {
            r.unwind_begins(Some(THROWER));
            r.unwind_ends(30);
            // A method that isn't counted lies between: .NET names it, and nothing closes.
            r.unwind_begins(None);
            r.unwind_ends(35);
            r.unwind_begins(Some(MIDDLE));
            r.unwind_ends(40);
        }
        r.leave(OUTER, End::Left, 100);
        Sums::of([&counts])
    }

    #[test]
    fn an_exception_closes_what_it_goes_through() {
        let sums = an_exception(Calls::Times, true);
        assert_eq!(sums.methods[&OUTER], sum(1, 1, 0, 100, 70));
        assert_eq!(sums.methods[&MIDDLE], sum(1, 0, 1, 30, 20));
        assert_eq!(sums.methods[&THROWER], sum(1, 0, 1, 10, 10));
        assert!(sums.lost.nothing());
        assert!(sums.methods.values().all(MethodSum::is_balanced));
    }

    /// Without the exception's events the stack is wrong, and it says so.
    #[test]
    fn an_exception_that_nobody_follows_is_noticed() {
        let sums = an_exception(Calls::Times, false);
        assert_eq!(sums.lost.mismatches, 1);
        assert!(!sums.methods.values().all(MethodSum::is_balanced));
    }

    #[test]
    fn counting_alone_keeps_no_stack() {
        let counts = ThreadCounts::default();
        let mut r = Recorder::new(&counts, Calls::Count);
        for _ in 0..3 {
            assert!(r.enter(OUTER, || panic!("no clock is asked")));
            r.leave(OUTER, End::Left, 0);
        }
        let sums = Sums::of([&counts]);
        assert_eq!(sums.methods[&OUTER], sum(3, 3, 0, 0, 0));
        assert!(sums.callers.is_empty() && sums.lost.nothing());
    }

    #[test]
    fn objects_belong_to_the_method_that_runs() {
        let counts = ThreadCounts::default();
        let mut r = Recorder::new(&counts, Calls::Stack);
        r.allocated(9, 24);
        assert!(r.enter(OUTER, || 0));
        r.allocated(9, 24);
        for _ in 0..limits::DEPTH {
            assert!(r.enter(MIDDLE, || 0));
        }
        r.allocated(9, 24);
        let sums = Sums::of([&counts]);
        let makers: Vec<u32> = sums.allocations.keys().map(|(m, _)| *m).collect();
        assert_eq!(makers, [0, OUTER.0, UNKNOWN_METHOD], "too deep to know is not the last known one");
        assert_eq!(sums.lost.calls_too_deep, 1);
    }

    #[test]
    fn a_method_beyond_the_table_is_not_recorded() {
        let counts = ThreadCounts::default();
        let mut r = Recorder::new(&counts, Calls::Times);
        assert!(!r.enter(Method(limits::METHODS), || 0));
        assert!(Sums::of([&counts]).methods.is_empty());
    }
}
