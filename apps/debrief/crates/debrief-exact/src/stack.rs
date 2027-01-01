//! The calls that are open on one thread, and how long each took. No clock inside: the time comes in as a number.

use crate::limits;
use crate::who::{By, Method};

/// What became of an enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entered {
    /// It is open now.
    Under {
        /// The method around it.
        caller: By,
    },
    /// The stack is full. The call counts, but it has no time and no caller.
    TooDeep,
}

/// What became of an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The innermost open call ended.
    Call {
        /// The method that was open. It is the one that ended, unless `expected` says no.
        method: Method,
        /// Time from enter to end.
        total: u64,
        /// The same without the calls inside it.
        own: u64,
        /// Whether .NET named the same method.
        expected: bool,
    },
    /// The end of a call that was [`Entered::TooDeep`].
    TooDeep,
    /// Nothing was open.
    WithoutEnter,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    method: Method,
    start: u64,
    inside: u64,
}

/// The open calls of one thread.
#[derive(Debug)]
pub struct CallStack {
    frames: Vec<Frame>,
    limit: usize,
    beyond: u64,
}

impl CallStack {
    /// An empty stack that holds `limit` calls.
    pub fn new(limit: usize) -> CallStack {
        CallStack {
            frames: Vec::with_capacity(limit.min(limits::DEPTH)),
            limit,
            beyond: 0,
        }
    }

    /// A call begins. `clock` is asked last, so that our own work here isn't counted as the method's time.
    pub fn enter(&mut self, method: Method, clock: impl FnOnce() -> u64) -> Entered {
        if self.frames.len() >= self.limit {
            self.beyond += 1;
            return Entered::TooDeep;
        }
        let caller = self.around();
        self.frames.push(Frame {
            method,
            start: 0,
            inside: 0,
        });
        if let Some(f) = self.frames.last_mut() {
            f.start = clock();
        }
        Entered::Under { caller }
    }

    /// A call ends at `now`: left, left by a tail call, or unwound by an exception.
    pub fn end(&mut self, method: Method, now: u64) -> Ended {
        if self.beyond > 0 {
            self.beyond -= 1;
            return Ended::TooDeep;
        }
        let Some(f) = self.frames.pop() else {
            return Ended::WithoutEnter;
        };
        // A clock that goes back gives no time, never a huge one.
        let total = now.saturating_sub(f.start);
        if let Some(around) = self.frames.last_mut() {
            around.inside = around.inside.saturating_add(total);
        }
        Ended::Call {
            method: f.method,
            total,
            own: total.saturating_sub(f.inside),
            expected: f.method == method,
        }
    }

    /// The method that runs now. Not known when the stack is too deep.
    pub fn innermost(&self) -> By {
        if self.beyond == 0 {
            self.around()
        } else {
            By::Unknown
        }
    }

    fn around(&self) -> By {
        self.frames.last().map_or(By::Outside, |f| By::Method(f.method))
    }

    /// How many calls are open.
    pub fn open(&self) -> u64 {
        self.frames.len() as u64 + self.beyond
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Method = Method::new(1).unwrap();
    const B: Method = Method::new(2).unwrap();

    fn call(method: Method, total: u64, own: u64) -> Ended {
        Ended::Call {
            method,
            total,
            own,
            expected: true,
        }
    }

    #[test]
    fn total_and_own_time() {
        let mut s = CallStack::new(8);
        assert_eq!(s.enter(A, || 100), Entered::Under { caller: By::Outside });
        assert_eq!(s.enter(B, || 110), Entered::Under { caller: By::Method(A) });
        assert_eq!(s.innermost(), By::Method(B));
        assert_eq!(s.end(B, 130), call(B, 20, 20));
        assert_eq!(s.enter(B, || 140), Entered::Under { caller: By::Method(A) });
        assert_eq!(s.end(B, 145), call(B, 5, 5));
        assert_eq!(s.end(A, 200), call(A, 100, 75));
        assert_eq!((s.open(), s.innermost()), (0, By::Outside));
    }

    #[test]
    fn a_tail_call_has_the_same_caller_as_the_call_it_replaces() {
        let mut s = CallStack::new(8);
        s.enter(A, || 0);
        s.enter(B, || 10);
        // B ends with a tail call to itself: .NET reports the end first, then the new enter.
        assert_eq!(s.end(B, 20), call(B, 10, 10));
        assert_eq!(s.enter(B, || 20), Entered::Under { caller: By::Method(A) });
    }

    #[test]
    fn what_goes_wrong_is_named_and_not_guessed() {
        let mut s = CallStack::new(2);
        assert_eq!(s.end(A, 5), Ended::WithoutEnter);
        s.enter(A, || 0);
        s.enter(A, || 1);
        assert_eq!(s.enter(B, || 2), Entered::TooDeep);
        assert_eq!((s.innermost(), s.open()), (By::Unknown, 3), "B runs, but the stack doesn't hold it");
        assert_eq!(s.end(B, 9), Ended::TooDeep);
        assert_eq!(
            s.end(B, 11),
            Ended::Call {
                method: A,
                total: 10,
                own: 10,
                expected: false
            }
        );
        assert_eq!(s.end(A, 11), call(A, 11, 1));
    }

    #[test]
    fn a_clock_that_goes_back_gives_no_time() {
        let mut s = CallStack::new(2);
        s.enter(A, || 100);
        assert_eq!(s.end(A, 90), call(A, 0, 0));
    }
}
