//! The one wait for an answer of a child, a plugin's process as well as the store's worker. It ends with the answer, with a Cancel, or
//! when the child no longer works on the call. How long a call takes says nothing: a large file or a busy computer makes every
//! call slow. So what counts is whether anything moves, by the hang detector and the limits of every outside program
//! ([`paddock_proc::hang`], [`paddock_proc::STALL`], [`paddock_proc::SPIN`]).

use crate::peer::{CallStream, StreamEvent, CANCEL_GRACE};
use crate::IpcError;
use paddock_proc::hang::{HangWatch, Verdict};
use paddock_proc::{ProcessId, Progress, SPIN, STALL};
use std::time::{Duration, Instant};

/// When a call is given up. Only tests set other times.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patience {
    /// Nothing moves for this long: no answer, no processor time, no bytes read or written. When nobody can look, that is not known, and
    /// the call goes on.
    pub stall: Duration,
    /// This much processor time, and nothing else moves.
    pub spin: Duration,
    /// Nothing came from it for this long: the import names the plugin and its file.
    pub tell: Duration,
    /// Threads of the child look around all the time, so a little processor time is no sign of work ([`moved`]).
    pub ticks: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub sooner: Option<Sooner>,
}

/// For tests: a shorter [`Patience::stall`] that begins when the test has seen that the child hangs, in the call that goes on too. Until then,
/// and for what comes afterwards, the real one holds, so a slow start on a busy computer is no hang.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy)]
pub struct Sooner(&'static std::sync::Mutex<Option<Duration>>);

#[cfg(any(test, feature = "test-support"))]
impl Sooner {
    #[allow(clippy::new_without_default)] // each one is a switch of its own
    pub fn new() -> Sooner {
        Sooner(Box::leak(Box::default()))
    }

    /// From now on the child may stand still for `stall` only; `None`: as long as it really may.
    pub fn set(self, stall: Option<Duration>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = stall;
    }

    fn get(self) -> Option<Duration> {
        *self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl PartialEq for Sooner {
    fn eq(&self, other: &Sooner) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Eq for Sooner {}

impl Default for Patience {
    fn default() -> Patience {
        Patience {
            stall: STALL,
            spin: SPIN,
            tell: Duration::from_secs(10),
            ticks: false,
            #[cfg(any(test, feature = "test-support"))]
            sooner: None,
        }
    }
}

/// Why a call was given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    Still(Duration),
    Spins(Duration),
}

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stuck::Still(time) => write!(f, "it stood still for {}", said(*time)),
            Stuck::Spins(time) => write!(f, "it used {} of processor time without getting any further", said(*time)),
        }
    }
}

fn said(time: Duration) -> String {
    match time.as_secs() {
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// Whoever waits for an answer.
pub trait Caller {
    /// Nobody wants the answer any more.
    fn cancelled(&self) -> bool;

    /// A piece of a streamed answer. An error ends the call with it.
    fn item(&mut self, bytes: Vec<u8>) -> Result<(), IpcError>;

    /// What the caller does for the child meanwhile. `quiet` is how long nothing has come from it, `None` once the call was cancelled.
    fn meanwhile(&mut self, _quiet: Option<Duration>) -> Meanwhile {
        Meanwhile::default()
    }
}

/// What happened between two looks.
#[derive(Debug, Default, Clone, Copy)]
pub struct Meanwhile {
    /// The child asked for something and got it.
    pub asked: bool,
    /// The child waits for something that Debrief does for it: it is not still, and it can answer a cancel only afterwards.
    pub waits_for_us: bool,
}

/// Why there is no answer.
#[derive(Debug)]
pub enum NoAnswer {
    /// Cancelled, and the child has ended the call.
    Cancelled,
    /// Cancelled, and the child still works on it: who supervises the child decides what becomes of it.
    StillRuns,
    /// The child ended after a cancel.
    EndedAfterCancel(IpcError),
    Failed(IpcError),
}

/// Waits for the answer of `stream`, looking at the caller `every` so often.
pub fn answer(stream: &mut CallStream, mut working: Working, every: Duration, caller: &mut dyn Caller) -> Result<Vec<u8>, NoAnswer> {
    let mut cancelled: Option<Instant> = None;
    loop {
        if cancelled.is_none() && caller.cancelled() {
            cancelled = Some(Instant::now());
            stream.cancel();
        }
        let quiet = cancelled.is_none().then(|| working.quiet());
        let now = caller.meanwhile(quiet);
        if now.asked {
            working.something_came();
        }
        if now.waits_for_us {
            working.waits_for_debrief();
            cancelled = cancelled.map(|_| Instant::now());
        }
        if let Some(since) = cancelled {
            match stream.next(Some(every)) {
                Ok(StreamEvent::Done(_)) | Err(IpcError::Remote(_)) => return Err(NoAnswer::Cancelled),
                Ok(StreamEvent::Idle | StreamEvent::Item(_)) if since.elapsed() >= CANCEL_GRACE => return Err(NoAnswer::StillRuns),
                Ok(StreamEvent::Idle | StreamEvent::Item(_)) => continue,
                Err(e) => return Err(NoAnswer::EndedAfterCancel(e)),
            }
        }
        if let Some(why) = working.stuck() {
            log::warn!(Child = stream.label().as_str(); "A call is given up, because the process no longer works on it: {why}");
            if let Err(e) = stream.cancel_and_wait() {
                log::info!(Child = stream.label().as_str(); "It did not answer the cancel either: {e}");
            }
            return Err(NoAnswer::Failed(IpcError::Stuck(why.to_string())));
        }
        match stream.next(Some(every)).map_err(NoAnswer::Failed)? {
            StreamEvent::Idle => {}
            StreamEvent::Item(b) => {
                working.something_came();
                caller.item(b).map_err(NoAnswer::Failed)?;
            }
            StreamEvent::Done(b) => return Ok(b),
        }
    }
}

/// Whether a program has worked between two looks that are `passed` apart. Bytes that were read or written say so, and so does processor time
/// above what threads use that only look around: 5 % of the time that passed, and at least 100 ms. Windows counts processor time in steps of
/// 15.6 ms and Linux in steps of 10 ms, the time in the program and the time in the system each by itself, so a thread that uses next to
/// nothing shows up as a whole step now and then.
///
/// Each look is judged by itself. Added up since the last work, the same share would ask the more of a program the longer it was quiet: a
/// moment of work after four minutes would no longer count.
///
/// Where the limit comes from: one look above it begins the five minutes of stillness again, so it has to be rare among 300 looks. Measured
/// on 2 January 2027, the threads beside a query of the store's worker used 297 ms in 30 seconds on Windows, which are 0.63 steps in a look
/// of a second, and 60 ms on Linux. If the steps fall by chance, three of them (47 ms) meet in one of 38 looks, and seven (109 ms) once in
/// about 740 times five minutes. macOS: not measured.
pub fn moved(before: Progress, now: Progress, passed: Duration) -> bool {
    const SHARE: u32 = 20;
    const SIX_STEPS: Duration = Duration::from_millis(100);
    // A program of the tree that has ended takes its time along.
    now.io_bytes != before.io_bytes
        || now.cpu_micros < before.cpu_micros
        || u128::from(now.cpu_micros - before.cpu_micros) >= (passed / SHARE).max(SIX_STEPS).as_micros()
}

/// The watch over one call.
pub struct Working {
    watch: HangWatch,
    ticks: bool,
    /// What the last look saw, and what the watch was told then.
    seen: Option<(Progress, Progress)>,
    process: Option<ProcessId>,
    looked: Instant,
    /// What came from the plugin for this call: pieces of its answer, and questions of its own.
    came: u64,
    last: Instant,
    /// The switch, until it was used.
    #[cfg(any(test, feature = "test-support"))]
    sooner: Option<(Sooner, Duration)>,
}

impl Working {
    /// `pid` is a child that the caller holds, so the number means that process.
    pub fn on(pid: u32, patience: Patience) -> Working {
        Working {
            watch: HangWatch::new(patience.stall, 0).spinning_processor(patience.spin),
            ticks: patience.ticks,
            seen: None,
            process: ProcessId::of(pid),
            looked: Instant::now(),
            came: 0,
            last: Instant::now(),
            #[cfg(any(test, feature = "test-support"))]
            sooner: patience.sooner.map(|sooner| (sooner, patience.spin)),
        }
    }

    pub fn something_came(&mut self) {
        self.came += 1;
        self.last = Instant::now();
    }

    /// The process waits for something that Debrief does for it: no stillness of its own.
    pub fn waits_for_debrief(&mut self) {
        self.came += 1;
    }

    /// How long ago something came, or the call began.
    pub fn quiet(&self) -> Duration {
        self.last.elapsed()
    }

    /// Looks at the process when it is time to, and says why the call should be given up.
    pub fn stuck(&mut self) -> Option<Stuck> {
        #[cfg(any(test, feature = "test-support"))]
        self.becomes_impatient();
        let (passed, gap) = (self.looked.elapsed(), self.watch.sample_interval());
        if passed < gap {
            return None;
        }
        self.looked = Instant::now();
        // A computer that slept was not watched for that long.
        self.look(passed.min(gap * 2), self.process.and_then(paddock_proc::tree_progress))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn becomes_impatient(&mut self) {
        let Some((stall, spin)) = self.sooner.and_then(|(sooner, spin)| Some((sooner.get()?, spin))) else {
            return;
        };
        self.sooner = None;
        self.watch = HangWatch::new(stall, 0).spinning_processor(spin);
        self.looked = Instant::now();
    }

    fn look(&mut self, passed: Duration, seen: Option<Progress>) -> Option<Stuck> {
        let told = seen.map(|now| match self.seen {
            Some((before, told)) if self.ticks && !moved(before, now, passed) => told,
            _ => now,
        });
        self.seen = seen.zip(told).or(self.seen);
        match self.watch.look(passed, self.came, told) {
            Verdict::Alive => None,
            Verdict::Hung(time) => Some(Stuck::Still(time)),
            Verdict::Spinning(time) => Some(Stuck::Spins(time)),
            Verdict::NotMeasured => {
                self.watch.unseen(passed);
                None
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
        given_up_by(Patience::default(), sight)
    }

    fn given_up_by(patience: Patience, sight: impl Fn(u64) -> (u64, Option<(u64, u64)>)) -> Option<Stuck> {
        let mut working = Working::on(std::process::id(), patience);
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
        assert_eq!(given_up(|_| (0, None)), None, "nobody can look: not known is not stuck");
        assert_eq!(Stuck::Still(minutes(5)).to_string(), "it stood still for 5 min");
        assert_eq!(
            Stuck::Spins(minutes(15)).to_string(),
            "it used 15 min of processor time without getting any further"
        );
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

    /// A test shortens the patience of a call that goes on, and that of the next call is the real one again.
    #[test]
    fn a_test_becomes_impatient_when_it_has_seen_the_hang() {
        let sooner = Sooner::new();
        let patience = Patience {
            sooner: Some(sooner),
            ..Patience::default()
        };
        let still = |working: &mut Working, seconds: u64| {
            working.becomes_impatient();
            let sight = Progress {
                cpu_micros: 7,
                io_bytes: 7,
            };
            (1..=seconds).find_map(|_| working.look(SECOND, Some(sight)))
        };
        let mut working = Working::on(std::process::id(), patience);
        assert_eq!(still(&mut working, 200), None, "nobody has seen a hang");
        sooner.set(Some(2 * SECOND));
        assert_eq!(still(&mut working, 10), Some(Stuck::Still(2 * SECOND)), "in the same call");
        sooner.set(None);
        let mut next = Working::on(std::process::id(), patience);
        assert_eq!(still(&mut next, 200), None, "the next call");
    }

    /// A child with threads that only look around: what they use is not taken for work, and nothing that is work is missed.
    #[test]
    fn the_little_that_ticking_threads_use_is_no_work() {
        let ticks = Patience {
            ticks: true,
            spin: Duration::MAX,
            ..Patience::default()
        };
        let still = Some(Stuck::Still(Duration::from_secs(300)));
        // What the systems report of threads that only look around: nothing for a while, then whole steps of their clocks.
        let (windows, linux) = (15_625, 10_000);
        for (step, every) in [
            (windows, 1),
            (3 * windows, 38),
            (6 * windows, 1),
            (linux, 1),
            (2 * linux, 50),
            (3 * linux, 2),
        ] {
            let sight = |s: u64| (0, Some((s / every * step, 7)));
            assert_eq!(given_up_by(ticks, sight), still, "{step} microseconds every {every} seconds");
        }
        let (ticking, working) = (linux, 100_000);
        assert_eq!(given_up_by(ticks, |s| (0, Some((s * working, 7)))), None, "it works in every look");
        assert_eq!(
            given_up_by(ticks, |s| (0, Some((s * ticking, s / 240)))),
            None,
            "it reads something every 4 minutes"
        );
        assert_eq!(
            given_up_by(ticks, |s| (0, Some((s * ticking + s / 240 * working, 7)))),
            None,
            "it computes a moment every 4 minutes"
        );
        assert_eq!(
            given_up_by(ticks, |s| (s / 240, Some((s * ticking, 7)))),
            None,
            "a piece of the answer"
        );
        let without = Patience { ticks: false, ..ticks };
        assert_eq!(
            given_up_by(without, |s| (0, Some((s, 7)))),
            None,
            "a child without such threads works when it uses any"
        );
        let after = |cpu_micros, seconds| {
            moved(
                Progress {
                    cpu_micros: 0,
                    io_bytes: 0,
                },
                Progress { cpu_micros, io_bytes: 0 },
                Duration::from_secs(seconds),
            )
        };
        assert!(!after(499_999, 10) && after(500_000, 10), "5 % of a look that took ten seconds");
    }
}
