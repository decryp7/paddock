//! Whether a plugin process still works on a call. How long a call takes says nothing: a large file or a busy computer makes every
//! call slow. So what counts is whether anything moves, by the hang detector and the limits of every outside program
//! ([`paddock_proc::hang`], [`paddock_proc::STALL`], [`paddock_proc::SPIN`]).

use paddock_proc::hang::{HangWatch, Verdict};
use paddock_proc::{ProcessId, Progress, SPIN, STALL};
use std::time::{Duration, Instant};

/// When a call is given up. Only tests set other times.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patience {
    /// Nothing moves for this long: no answer, no processor time, no bytes read or written. The same when nobody can look.
    pub stall: Duration,
    /// This much processor time, and nothing else moves.
    pub spin: Duration,
    /// Nothing came from it for this long: the import names the plugin and its file.
    pub tell: Duration,
}

impl Default for Patience {
    fn default() -> Patience {
        Patience {
            stall: STALL,
            spin: SPIN,
            tell: Duration::from_secs(10),
        }
    }
}

/// Why a call was given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stuck {
    Still(Duration),
    Spins(Duration),
    /// Nobody could look at the process, and nothing came from it.
    NotSeen(Duration),
}

/// The watch over one call.
pub(crate) struct Working {
    watch: HangWatch,
    stall: Duration,
    process: Option<ProcessId>,
    looked: Instant,
    /// What came from the plugin for this call: pieces of its answer, and questions of its own.
    came: u64,
    last: Instant,
}

impl Working {
    /// `pid` is a child that the caller holds, so the number means that process.
    pub(crate) fn on(pid: u32, patience: Patience) -> Working {
        Working {
            watch: HangWatch::new(patience.stall, 0).spinning_processor(patience.spin),
            stall: patience.stall,
            process: ProcessId::of(pid),
            looked: Instant::now(),
            came: 0,
            last: Instant::now(),
        }
    }

    pub(crate) fn something_came(&mut self) {
        self.came += 1;
        self.last = Instant::now();
    }

    /// How long ago something came, or the call began.
    pub(crate) fn quiet(&self) -> Duration {
        self.last.elapsed()
    }

    /// Looks at the process when it is time to, and says why the call should be given up.
    pub(crate) fn stuck(&mut self) -> Option<Stuck> {
        let (passed, gap) = (self.looked.elapsed(), self.watch.sample_interval());
        if passed < gap {
            return None;
        }
        self.looked = Instant::now();
        // A computer that slept was not watched for that long.
        self.look(passed.min(gap * 2), self.process.and_then(paddock_proc::tree_progress))
    }

    fn look(&mut self, passed: Duration, seen: Option<Progress>) -> Option<Stuck> {
        match self.watch.look(passed, self.came, seen) {
            Verdict::Alive => None,
            Verdict::Hung(time) => Some(Stuck::Still(time)),
            Verdict::Spinning(time) => Some(Stuck::Spins(time)),
            Verdict::NotMeasured => {
                self.watch.unseen(passed);
                let time = self.watch.since_life();
                (time >= self.stall).then_some(Stuck::NotSeen(time))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// Looks once a second for two hours at most at a plugin of which `sight` says what has come from it by then, and what its process has
    /// used (microseconds, bytes).
    fn given_up(sight: impl Fn(u64) -> (u64, Option<(u64, u64)>)) -> Option<Stuck> {
        let mut working = Working::on(std::process::id(), Patience::default());
        (1..=7200).find_map(|second| {
            let (came, seen) = sight(second);
            working.came = came;
            let seen = seen.map(|(cpu_micros, io_bytes)| Progress { cpu_micros, io_bytes });
            working.look(SECOND, seen)
        })
    }

    #[test]
    fn a_plugin_that_works_is_never_given_up_and_a_stuck_one_always() {
        let minutes = |n: u64| Duration::from_secs(60 * n);
        assert_eq!(given_up(|_| (0, Some((7, 7)))), Some(Stuck::Still(minutes(5))), "nothing moves");
        assert_eq!(
            given_up(|s| (0, Some((s * 1_000_000, 7)))),
            Some(Stuck::Spins(minutes(15))),
            "it computes, and nothing comes"
        );
        assert_eq!(given_up(|_| (0, None)), Some(Stuck::NotSeen(minutes(5))), "nobody can look");
        assert_eq!(
            given_up(|s| (s / 240, Some((s * 1_000_000, 7)))),
            None,
            "a piece of the answer every 4 minutes"
        );
        assert_eq!(given_up(|s| (0, Some((7, s / 240)))), None, "it reads something every 4 minutes");
        assert_eq!(
            given_up(|s| (0, Some((s / 240, s / 600)))),
            None,
            "it gets hardly any processor time"
        );
        assert_eq!(
            given_up(|s| (0, (s % 240 == 1).then_some((s, s)))),
            None,
            "it can be seen every 4 minutes, and works"
        );
    }
}
