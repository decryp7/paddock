//! What .NET reports on one thread, put into the sums: [`stack`](crate::stack) and [`counts`](crate::counts) together.

use crate::counts::{End, ThreadCounts};
use crate::limits;
use crate::settings::Calls;
use crate::stack::{CallStack, Ended, Entered};
use crate::who::{By, Class, Method};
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
    pub fn allocated(&mut self, class: Class, bytes: u64) {
        // Without the open calls an empty stack says nothing about who made it.
        let by = if self.level.follows_the_stack() {
            self.stack.innermost()
        } else {
            By::Unknown
        };
        self.counts.allocated(by, class, bytes);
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
    use crate::counts::{MethodSum, Sums};
    use crate::who::ClassNumber;

    const OUTER: Method = Method::new(1).unwrap();
    const MIDDLE: Method = Method::new(2).unwrap();
    const THROWER: Method = Method::new(3).unwrap();
    const TYPE: Class = Class::Known(ClassNumber::new(9).unwrap());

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
        r.allocated(TYPE, 24);
        assert!(r.enter(OUTER, || 0));
        r.allocated(TYPE, 24);
        for _ in 0..limits::DEPTH {
            assert!(r.enter(MIDDLE, || 0));
        }
        r.allocated(TYPE, 24);
        let sums = Sums::of([&counts]);
        let makers: Vec<By> = sums.allocations.keys().map(|(by, _)| *by).collect();
        assert_eq!(
            makers,
            [By::Method(OUTER), By::Outside, By::Unknown],
            "too deep to know is not the last known one"
        );
        assert_eq!(sums.lost.calls_too_deep, 1);
    }

    /// Without the open calls nobody knows who made an object; "outside" would be a claim.
    #[test]
    fn without_a_stack_the_maker_is_not_known() {
        for level in [Calls::Off, Calls::Count] {
            let counts = ThreadCounts::default();
            let mut r = Recorder::new(&counts, level);
            assert!(r.enter(OUTER, || 0));
            r.allocated(TYPE, 24);
            let makers: Vec<By> = Sums::of([&counts]).allocations.keys().map(|(by, _)| *by).collect();
            assert_eq!(makers, [By::Unknown], "{level:?}");
        }
    }

    #[test]
    fn a_method_beyond_the_table_is_not_recorded() {
        let counts = ThreadCounts::default();
        let mut r = Recorder::new(&counts, Calls::Times);
        assert!(!r.enter(Method::new(limits::METHODS + 1).unwrap(), || 0));
        assert!(Sums::of([&counts]).methods.is_empty());
    }
}
