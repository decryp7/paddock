//! The one hang detector (a pure core: time and readings are passed in), used by `throttle run --stall S` and by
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
//! - A reading that cannot be taken is "not measured", never "idle" (ER-33): the clock starts again and the caller says so once.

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
    /// The CPU time could not be read this time: the quiet clock started again (unknown is never idle).
    NotMeasured,
    /// No output, no CPU and no I/O for this long (at least the limit).
    Hung(Duration),
    /// CPU, but no new output and no I/O for this long (at least the spin limit, [`HangWatch::spinning`]): a loop that never ends.
    Spinning(Duration),
}

/// The state of one watched command.
#[derive(Debug, Clone)]
pub struct HangWatch {
    limit_us: u64,
    sample_us: u64,
    last_activity_us: u64,
    next_sample_us: u64,
    bytes: u64,
    progress: Option<Progress>,
    /// The spin limit ([`HangWatch::spinning`]), `None`: CPU alone is never ended.
    spin_us: Option<u64>,
    /// When output or I/O last moved (CPU alone does not count here): the start of a spin.
    last_moving_us: u64,
    /// The longest stretch so far that ended in activity (output or CPU): the quiet gap the detector would have measured.
    longest_us: u64,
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
            last_activity_us: now_us,
            next_sample_us: now_us.saturating_add(micros(sample)),
            bytes: 0,
            progress: None,
            spin_us: None,
            last_moving_us: now_us,
            longest_us: 0,
        }
    }

    /// With a spin check (user decision 707): CPU with no new output and no I/O for `limit` is [`Verdict::Spinning`].
    pub fn spinning(mut self, limit: Duration) -> HangWatch {
        self.spin_us = Some(micros(limit));
        self
    }

    /// A watch that only measures: it never calls the command hung, and says how long its longest quiet stretch was
    /// ([`HangWatch::longest_quiet`]), so the limits of [`crate::quiet`] come from evidence (decision 411, ER-12). It reads the CPU at
    /// most once per [`MAX_SAMPLE`] while the output is quiet.
    pub fn measuring(now_us: u64) -> HangWatch {
        HangWatch::new(Duration::MAX, now_us)
    }

    /// Something moved at `now_us`: the quiet stretch before it is a candidate for the longest, and a new one starts.
    fn activity(&mut self, now_us: u64) {
        self.longest_us = self
            .longest_us
            .max(now_us.saturating_sub(self.last_activity_us));
        self.last_activity_us = now_us;
    }

    /// The longest stretch with no output and no CPU change seen so far, the one still running at `now_us` included. A stretch is
    /// only as exact as the looks: output is seen at every look, CPU once per sampling interval.
    pub fn longest_quiet(&self, now_us: u64) -> Duration {
        Duration::from_micros(
            self.longest_us
                .max(now_us.saturating_sub(self.last_activity_us)),
        )
    }

    /// The gap between two CPU readings while the output is quiet: a quarter of the limit, between [`MIN_SAMPLE`] and [`MAX_SAMPLE`].
    pub fn sample_interval(&self) -> Duration {
        Duration::from_micros(self.sample_us)
    }

    /// Something else showed the command is not hung (it is paused by the OS, not stuck): the quiet clock starts again.
    pub fn touch(&mut self, now_us: u64) {
        self.activity(now_us);
    }

    /// One look: `bytes` is the output written so far; `progress` reads the tree's [`Progress`] (or its CPU time alone, in
    /// microseconds; `None`: not measured) and is called only when the output was quiet and a sampling interval has passed.
    pub fn observe<P: Into<Progress>>(
        &mut self,
        now_us: u64,
        bytes: u64,
        progress: impl FnOnce() -> Option<P>,
    ) -> Verdict {
        if bytes != self.bytes {
            self.bytes = bytes;
            self.activity(now_us);
            self.last_moving_us = now_us;
            return Verdict::Alive;
        }
        if now_us < self.next_sample_us {
            return Verdict::Alive;
        }
        self.next_sample_us = now_us.saturating_add(self.sample_us);
        let Some(c) = progress().map(Into::into) else {
            // Not measured is never idle: the stretch is not counted as a quiet one (ER-33), so the measure can only fall short.
            self.last_activity_us = now_us;
            return Verdict::NotMeasured;
        };
        if self.progress != Some(c) {
            let io_moved = self.progress.is_none_or(|p| p.io_bytes != c.io_bytes);
            self.progress = Some(c);
            self.activity(now_us);
            if io_moved {
                self.last_moving_us = now_us;
            }
            let spin = now_us.saturating_sub(self.last_moving_us);
            return match self.spin_us {
                Some(limit) if spin >= limit => Verdict::Spinning(Duration::from_micros(spin)),
                _ => Verdict::Alive,
            };
        }
        let quiet = now_us.saturating_sub(self.last_activity_us);
        if quiet >= self.limit_us {
            Verdict::Hung(Duration::from_micros(quiet))
        } else {
            Verdict::Alive
        }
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
}
