//! The one hang detector (a pure core: time and readings are passed in), used by `run --stall S` and by
//! [`crate::run_bounded`] with [`crate::Limits::stall`] (user decisions 693 and 699). A command is hung when it has written nothing
//! and its process tree has used no CPU and read or written no bytes for `S` seconds ([`crate::tree_progress`]). It is a hang
//! detector, never a speed limit (ER-12): a slow command that computes, reads, writes or prints is never ended for being slow;
//! memory is not progress.
//!
//! A start (a child that has not connected or become ready yet) is not judged here but by [`crate::StartJudge`] (ADR 0031: ready,
//! paused and spinning are told apart); this detector is for a command that is already running.
//!
//! - Output is watched all the time (a byte count the output pumps keep); CPU is read only after the output has been quiet for a
//!   sampling interval, so a chatty build costs no process-table reads.
//! - Any change of the tree's CPU time or I/O count counts as activity, a fall too (a child that exits takes its time out of the
//!   sum, and a child exiting is progress).
//! - A reading that cannot be taken is "not measured", never "idle" (ER-33): it adds nothing to a silence and does not end it, and the
//!   caller says so once. What moved meanwhile shows at the next reading, because the counts only add up.
//! - Looks are counted, not the time between them: a machine that was suspended, or too busy to look, was not quiet for that long.

use crate::Progress;
use std::time::Duration;

/// The longest gap between two CPU readings while the output is quiet.
pub const MAX_SAMPLE: Duration = Duration::from_secs(1);
/// The shortest gap between two CPU readings.
pub const MIN_SAMPLE: Duration = Duration::from_millis(50);

/// What one observation found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Output or CPU moved, or it is too early to tell.
    Alive,
    /// The CPU time could not be read this time (unknown is never idle): the look counts for nothing.
    NotMeasured,
    /// No output, no CPU and no I/O for this long (at least the limit).
    Hung(Duration),
    /// CPU, but no new output and no I/O, and this much of what [`Spin`] counts (at least its limit): a loop that never ends.
    Spinning(Duration),
}

/// What makes a spin: a command that computes, prints nothing and moves no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spin {
    /// The time since output or I/O moved last.
    Time(u64),
    /// The processor time since then, each look with no more than the time that passed.
    Processor(u64),
}

/// The state of one watched command.
#[derive(Debug, Clone)]
pub struct HangWatch {
    limit_us: u64,
    sample_us: u64,
    /// Up to when time was counted.
    counted_us: u64,
    next_sample_us: u64,
    bytes: u64,
    progress: Option<Progress>,
    /// `None`: CPU alone is never ended.
    spin: Option<Spin>,
    /// The time of the looks in a row in which nothing moved.
    quiet_us: u64,
    /// What [`Spin`] counts, since output or I/O moved last.
    spun_us: u64,
    /// The longest quiet stretch so far.
    longest_us: u64,
    /// The time since a look saw something move, whoever saw what of it and whatever excuses it.
    lifeless_us: u64,
}

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

impl HangWatch {
    /// A watch that calls a command hung after `limit` without output or CPU, starting at `now_us`.
    pub fn new(limit: Duration, now_us: u64) -> HangWatch {
        let sample = (limit / 4).clamp(MIN_SAMPLE, MAX_SAMPLE);
        HangWatch {
            limit_us: micros(limit),
            sample_us: micros(sample),
            counted_us: now_us,
            next_sample_us: now_us.saturating_add(micros(sample)),
            bytes: 0,
            progress: None,
            spin: None,
            quiet_us: 0,
            spun_us: 0,
            longest_us: 0,
            lifeless_us: 0,
        }
    }

    /// With a spin check (user decision 707): CPU with no new output and no I/O for `limit` is [`Verdict::Spinning`]. It also finds a
    /// stuck program that only asks for something again and again, and needs hardly any CPU for it; on a machine that gives a healthy one
    /// hardly any, it can be wrong ([`HangWatch::spinning_processor`]).
    pub fn spinning(mut self, limit: Duration) -> HangWatch {
        self.spin = Some(Spin::Time(micros(limit)));
        self
    }

    /// With a spin check in processor time (ADR 0131): this much of it with no new output and no I/O is [`Verdict::Spinning`], however
    /// long it takes. One look counts no more of it than time has passed, so many processors at work are no spin sooner than one.
    pub fn spinning_processor(mut self, limit: Duration) -> HangWatch {
        self.spin = Some(Spin::Processor(micros(limit)));
        self
    }

    /// A watch that only measures: it never calls the command hung, and says how long its longest quiet stretch was
    /// ([`HangWatch::longest_quiet`]), so the limits come from evidence (decision 411, ER-12). It reads the CPU at
    /// most once per [`MAX_SAMPLE`] while the output is quiet.
    pub fn measuring(now_us: u64) -> HangWatch {
        HangWatch::new(Duration::MAX, now_us)
    }

    /// The longest stretch with no output and no CPU change seen so far, the one still running at `now_us` included. A stretch is
    /// only as exact as the looks: output is seen at every look, CPU once per sampling interval.
    pub fn longest_quiet(&self, now_us: u64) -> Duration {
        let running = self.quiet_us.saturating_add(self.passed(now_us));
        Duration::from_micros(self.longest_us.max(running))
    }

    /// The gap between two CPU readings while the output is quiet: a quarter of the limit, between [`MIN_SAMPLE`] and [`MAX_SAMPLE`].
    pub fn sample_interval(&self) -> Duration {
        Duration::from_micros(self.sample_us)
    }

    /// Something else showed the command is not hung (it is paused by the OS, not stuck): the quiet clock starts again.
    pub fn touch(&mut self, now_us: u64) {
        self.counted_us = now_us;
        self.excuse();
    }

    /// [`HangWatch::touch`] for a caller of [`HangWatch::look`].
    pub fn excuse(&mut self) {
        (self.quiet_us, self.spun_us) = (0, 0);
    }

    /// Nobody saw the command for `time`: as much is taken back from what was counted, so a silence or a spin is only what was seen of it,
    /// and more unseen than seen time is none at all.
    pub fn unseen(&mut self, time: Duration) {
        self.quiet_us = self.quiet_us.saturating_sub(micros(time));
        self.spun_us = self.spun_us.saturating_sub(micros(time));
        self.lifeless_us = self.lifeless_us.saturating_add(micros(time));
    }

    /// The time since a look saw something move, or since the start: unlike [`HangWatch::quiet`] with the time that nobody saw
    /// ([`HangWatch::unseen`]) and the time that was excused. For a caller of [`HangWatch::look`].
    pub fn since_life(&self) -> Duration {
        Duration::from_micros(self.lifeless_us)
    }

    /// How long it has been quiet up to the last look.
    pub fn quiet(&self) -> Duration {
        Duration::from_micros(self.quiet_us)
    }

    /// The longest quiet stretch of the looks so far, the one still running included.
    pub fn longest(&self) -> Duration {
        Duration::from_micros(self.longest_us)
    }

    /// The time since it was counted last, as far as it counts: twice the planned gap at most.
    fn passed(&self, now_us: u64) -> u64 {
        now_us
            .saturating_sub(self.counted_us)
            .min(self.sample_us.saturating_mul(2))
    }

    /// One look: `bytes` is the output written so far; `progress` reads the tree's [`Progress`] (or its CPU time alone, in
    /// microseconds; `None`: not measured) and is called only when the output was quiet and a sampling interval has passed.
    pub fn observe<P: Into<Progress>>(
        &mut self,
        now_us: u64,
        bytes: u64,
        progress: impl FnOnce() -> Option<P>,
    ) -> Verdict {
        let printed = bytes != self.bytes;
        if !printed && now_us < self.next_sample_us {
            return Verdict::Alive;
        }
        let passed = self.passed(now_us);
        self.counted_us = now_us;
        self.next_sample_us = now_us.saturating_add(self.sample_us);
        if printed {
            // It was quiet up to this output.
            self.still_for(passed);
            return self.look(Duration::ZERO, bytes, None);
        }
        self.look(
            Duration::from_micros(passed),
            bytes,
            progress().map(Into::into),
        )
    }

    /// One look that comes `passed` after the one before: the deciding, without a clock. `bytes` is the output so far, `now` the tree's
    /// reading, `None` when it could not be read.
    pub fn look(&mut self, passed: Duration, bytes: u64, now: Option<Progress>) -> Verdict {
        let before = self.progress;
        self.progress = now.or(before);
        if bytes != self.bytes {
            self.bytes = bytes;
            (self.quiet_us, self.spun_us, self.lifeless_us) = (0, 0, 0);
            return Verdict::Alive;
        }
        let Some(now) = now else {
            return Verdict::NotMeasured;
        };
        let passed = micros(passed);
        self.lifeless_us = self.lifeless_us.saturating_add(passed);
        if before.is_some_and(|b| b != now) {
            self.lifeless_us = 0;
        }
        let Some(before) = before.filter(|b| b.io_bytes == now.io_bytes) else {
            // The first reading, or bytes moved.
            (self.quiet_us, self.spun_us) = (0, 0);
            return Verdict::Alive;
        };
        self.spun_us = self.spun_us.saturating_add(match self.spin {
            Some(Spin::Processor(_)) => {
                now.cpu_micros.saturating_sub(before.cpu_micros).min(passed)
            }
            _ => passed,
        });
        if now != before {
            // A fall too: a child that ends takes its time out of the sum.
            self.quiet_us = 0;
            return match self.spin {
                Some(Spin::Time(limit) | Spin::Processor(limit)) if self.spun_us >= limit => {
                    Verdict::Spinning(Duration::from_micros(self.spun_us))
                }
                _ => Verdict::Alive,
            };
        }
        self.still_for(passed);
        if self.quiet_us >= self.limit_us {
            Verdict::Hung(Duration::from_micros(self.quiet_us))
        } else {
            Verdict::Alive
        }
    }

    fn still_for(&mut self, passed_us: u64) {
        self.quiet_us = self.quiet_us.saturating_add(passed_us);
        self.longest_us = self.longest_us.max(self.quiet_us);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    /// Drives a watch every 100 ms from 0 to `until_s` with `out(t)` bytes and `cpu(t)` CPU; returns the first hung time.
    fn drive(
        limit_s: u64,
        until_s: u64,
        out: impl Fn(u64) -> u64,
        cpu: impl Fn(u64) -> Option<u64>,
    ) -> Option<(u64, Duration)> {
        let mut w = HangWatch::new(Duration::from_secs(limit_s), 0);
        let mut t = 0;
        while t <= until_s * S {
            if let Verdict::Hung(q) = w.observe(t, out(t), || cpu(t)) {
                return Some((t, q));
            }
            t += S / 10;
        }
        None
    }

    #[test]
    fn a_measuring_watch_never_calls_hung_and_reports_its_longest_quiet_stretch() {
        let mut w = HangWatch::measuring(0);
        let mut longest_seen = Duration::ZERO;
        for t in (0..=900u64).map(|s| s * S) {
            // Output at 100 s, CPU moves at 400 s; between them it is quiet and idle (a 300 s stretch), then 500 s to the end.
            let bytes = u64::from(t >= 100 * S);
            let cpu = if t >= 400 * S { 9 } else { 5 };
            assert_eq!(w.observe(t, bytes, || Some(cpu)), Verdict::Alive, "at {t}");
            longest_seen = w.longest_quiet(t);
        }
        // The first CPU reading at ~1 s is the baseline; the quiet stretches are 0..100 (~100 s), 100..400 (~300 s), 400..900 (~500 s).
        assert!(
            longest_seen >= Duration::from_secs(499) && longest_seen <= Duration::from_secs(501),
            "{longest_seen:?}"
        );
    }

    /// Seconds between two looks, seconds nobody saw, output, processor time: the time since the last sign of life after each look.
    #[test]
    fn the_time_since_a_sign_of_life_counts_what_nobody_saw_and_what_is_excused() {
        let mut w = HangWatch::new(Duration::from_secs(100), 0);
        for (passed, unseen, bytes, cpu, since, what) in [
            (1, 0, 0, Some(5), 1, "the first reading shows no change"),
            (1, 0, 0, Some(5), 2, "still"),
            (0, 50, 0, None, 52, "not measured"),
            (2, 30, 0, Some(5), 84, "a look that comes late"),
            (1, 0, 0, Some(6), 0, "it used the processor"),
            (1, 0, 0, Some(6), 1, "still"),
            (0, 7, 1, None, 0, "it printed, and the rest is not known"),
        ] {
            w.unseen(Duration::from_secs(unseen));
            w.look(Duration::from_secs(passed), bytes, cpu.map(Progress::from));
            w.excuse();
            assert_eq!(w.since_life(), Duration::from_secs(since), "{what}");
        }
    }

    #[test]
    fn silent_and_idle_is_hung_after_the_limit_and_not_before() {
        let (at, quiet) = drive(10, 60, |_| 0, |_| Some(5)).expect("hung");
        assert!(quiet >= Duration::from_secs(10), "{quiet:?}");
        // Called no later than the limit plus two sampling intervals (the first reading sets the baseline).
        assert!((10 * S..=12 * S).contains(&at), "{at}");
    }

    #[test]
    fn silent_but_busy_is_never_hung() {
        assert_eq!(drive(5, 120, |_| 0, |t| Some(t / 1000)), None);
    }

    #[test]
    fn idle_but_printing_is_never_hung() {
        assert_eq!(drive(5, 120, |t| t / (3 * S), |_| Some(7)), None);
    }

    /// Drives a watch every 100 ms with no output and `progress(t)` as the tree's reading (CPU and I/O); returns the first hung time.
    fn drive_progress(
        limit_s: u64,
        until_s: u64,
        progress: impl Fn(u64) -> Progress,
    ) -> Option<u64> {
        let mut w = HangWatch::new(Duration::from_secs(limit_s), 0);
        (0..=until_s * 10)
            .map(|i| i * S / 10)
            .find(|&t| matches!(w.observe(t, 0, || Some(progress(t))), Verdict::Hung(_)))
    }

    #[test]
    fn a_tree_that_only_reads_or_writes_is_never_hung() {
        // Decision 699's positive control: no output and a still CPU time, but the I/O count grows (a copy waiting on the disk).
        assert_eq!(
            drive_progress(300, 1200, |t| Progress {
                cpu_micros: 9,
                io_bytes: t / (7 * S)
            }),
            None
        );
    }

    #[test]
    fn a_tree_that_only_computes_is_never_hung() {
        assert_eq!(
            drive_progress(300, 1200, |t| Progress {
                cpu_micros: t / 1000,
                io_bytes: 4
            }),
            None
        );
    }

    #[test]
    fn a_tree_that_sleeps_silently_is_hung_after_five_minutes() {
        let at = drive_progress(300, 1200, |_| Progress {
            cpu_micros: 9,
            io_bytes: 4,
        })
        .expect("a silent, idle tree is hung");
        assert!((300 * S..=302 * S).contains(&at), "{at}");
    }

    /// Decision 707: with a spin limit, CPU alone for that long (no new output, no I/O) is spinning; output or I/O resets it.
    #[test]
    fn cpu_alone_past_the_spin_limit_is_spinning_and_output_or_io_resets_it() {
        let drive_spin = |out: &dyn Fn(u64) -> u64, io: &dyn Fn(u64) -> u64| {
            let mut w =
                HangWatch::new(Duration::from_secs(300), 0).spinning(Duration::from_secs(900));
            (0..=2000 * 10u64).map(|i| i * S / 10).find_map(|t| {
                match w.observe(t, out(t), || {
                    Some(Progress {
                        cpu_micros: t / 1000,
                        io_bytes: io(t),
                    })
                }) {
                    Verdict::Spinning(d) => Some((t, d)),
                    Verdict::Hung(_) => panic!("a computing tree is not hung"),
                    _ => None,
                }
            })
        };
        let (at, d) = drive_spin(&|_| 0, &|_| 4).expect("CPU alone for 15 minutes is spinning");
        assert!(
            (900 * S..=902 * S).contains(&at) && d >= Duration::from_secs(900),
            "{at} {d:?}"
        );
        assert_eq!(
            drive_spin(&|t| t / (600 * S), &|_| 4),
            None,
            "output every 10 minutes is moving"
        );
        assert_eq!(
            drive_spin(&|_| 0, &|t| t / (600 * S)),
            None,
            "I/O every 10 minutes is moving"
        );
        // Without a spin limit (the default), CPU alone is never ended.
        assert_eq!(
            drive_progress(300, 2000, |t| Progress {
                cpu_micros: t / 1000,
                io_bytes: 4
            }),
            None
        );
    }

    #[test]
    fn a_falling_cpu_sum_counts_as_activity() {
        // A child exits every 3 s and takes its time out of the sum.
        assert_eq!(
            drive(5, 60, |_| 0, |t| Some(100 - (t / (3 * S)).min(99))),
            None
        );
    }

    #[test]
    fn cpu_that_cannot_be_read_is_never_called_idle() {
        let mut w = HangWatch::new(Duration::from_secs(2), 0);
        let mut seen_not_measured = false;
        for i in 0..1000 {
            match w.observe(i * S / 10, 0, || None::<u64>) {
                Verdict::Hung(_) | Verdict::Spinning(_) => panic!("unknown CPU read as idle"),
                Verdict::NotMeasured => seen_not_measured = true,
                Verdict::Alive => {}
            }
        }
        assert!(seen_not_measured);
    }

    #[test]
    fn cpu_is_read_only_after_a_quiet_sampling_interval() {
        let mut w = HangWatch::new(Duration::from_secs(4), 0);
        assert_eq!(w.sample_interval(), Duration::from_secs(1));
        let mut reads = 0;
        // Output every 100 ms for 10 s: never a CPU read.
        for i in 1..=100 {
            let _ = w.observe(i * S / 10, i, || {
                reads += 1;
                Some(0)
            });
        }
        assert_eq!(reads, 0);
        assert_eq!(
            HangWatch::new(Duration::from_millis(40), 0).sample_interval(),
            MIN_SAMPLE
        );
    }

    #[test]
    fn touch_restarts_the_quiet_clock() {
        let mut w = HangWatch::new(Duration::from_secs(2), 0);
        let _ = w.observe(S, 0, || Some(1));
        w.touch(2 * S);
        assert_eq!(w.observe(3 * S, 0, || Some(1)), Verdict::Alive);
        assert!(
            matches!(w.observe(4 * S, 0, || Some(1)), Verdict::Hung(q) if q == Duration::from_secs(2))
        );
    }

    /// A tree that uses `cores` processors, prints nothing and moves no bytes, looked at once a second; when it is called spinning.
    fn spins_at(
        with: fn(HangWatch, Duration) -> HangWatch,
        cores: f64,
        until_s: u64,
    ) -> Option<u64> {
        let mut w = with(
            HangWatch::new(Duration::from_secs(1800), 0),
            Duration::from_secs(900),
        );
        (0..=until_s).find(|&t| {
            let p = Progress {
                cpu_micros: (t as f64 * cores * S as f64) as u64,
                io_bytes: 0,
            };
            matches!(w.observe(t * S, 0, || Some(p)), Verdict::Spinning(_))
        })
    }

    /// In processor time, a look counts no more of it than time has passed: a compile on 14 processors uses 15 minutes of it in 64 seconds
    /// and is as healthy as before.
    #[test]
    fn many_processors_make_no_spin_and_a_slow_machine_makes_none_early() {
        let processor = HangWatch::spinning_processor;
        for (what, with, cores, from) in [
            ("a compile on 14", processor as fn(_, _) -> _, 14.0, 900),
            ("one thread", processor, 1.0, 900),
            // A quarter of a processor has used 15 minutes after an hour.
            ("a quarter", processor, 0.25, 3600),
            // By time it is found after 15 minutes: nothing else ends a program that asks again and again.
            ("a poll, by time", HangWatch::spinning, 0.001, 900),
        ] {
            assert_eq!(spins_at(with, cores, from - 1), None, "{what}");
            let at = spins_at(with, cores, from + 5);
            assert!(at.is_some(), "{what}: by {from} s and a little");
        }
    }

    /// A machine that was suspended, or too busy to look, was not quiet for that long.
    #[test]
    fn a_gap_between_two_looks_counts_for_twice_the_planned_one_at_most() {
        let mut w = HangWatch::new(Duration::from_secs(300), 0);
        let _ = w.observe(S, 0, || Some(5));
        // Two hours without a look, then 200 s with them.
        for t in 7200..7400 {
            assert_eq!(w.observe(t * S, 0, || Some(5)), Verdict::Alive, "{t}");
        }
        let longest = w.longest_quiet(7400 * S);
        assert!(longest <= Duration::from_secs(203), "{longest:?}");
        let hung = (7400..7600).find(|t| w.observe(t * S, 0, || Some(5)) != Verdict::Alive);
        assert!(hung.is_some_and(|t| (7497..=7500).contains(&t)), "{hung:?}");
    }

    /// A look that could not read adds nothing to a silence and does not end it: what moved meanwhile shows at the next one.
    #[test]
    fn an_unread_look_adds_nothing_to_a_silence_and_does_not_end_it() {
        let hung = |cpu: &dyn Fn(u64) -> Option<u64>| {
            let mut w = HangWatch::new(Duration::from_secs(300), 0);
            (1..2000u64).find(|t| matches!(w.observe(t * S, 0, || cpu(*t)), Verdict::Hung(_)))
        };
        let all = hung(&|_| Some(0)).expect("silent");
        // Every second one is unread: twice as long.
        let half = hung(&|t| (t % 2 == 0).then_some(0)).expect("silent and half unread");
        assert!(
            (299..=302).contains(&all) && (598..=602).contains(&half),
            "{all} {half}"
        );
        // It moved while nobody could read.
        let moved = hung(&|t| (!(200..210).contains(&t)).then_some(u64::from(t >= 205)));
        assert!(moved.is_some_and(|t| (509..=512).contains(&t)), "{moved:?}");
        assert_eq!(hung(&|_| None), None, "never read");
    }
}
