//! Log capture for the endpoint's end line (ADR 0072 §6). The endpoint writes one line per connection end, `key=value`
//! pairs after the marker [`END_MARKER`]; a test routes the product's log into a [`LogCapture`] and the harness finds it.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The text an end line starts with (after any logger prefix).
pub const END_MARKER: &str = crate::endlog::MARKER;

/// How [`LogCapture::wait_settled`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// The expected end lines came and no further one arrived for the quiet time.
    Quiet,
    /// The expected number of end lines did not come within the guard (the judge reports the missing line).
    TooFew,
    /// End lines kept arriving until the guard passed: the endpoint never goes quiet.
    NeverQuiet,
}

/// The lines a product logged, shared between the product's logger and the test.
#[derive(Clone, Default)]
pub struct LogCapture(Arc<(Mutex<Vec<String>>, Condvar)>);

impl LogCapture {
    /// An empty capture.
    pub fn new() -> LogCapture {
        LogCapture::default()
    }

    /// Records one line.
    pub fn push(&self, line: impl Into<String>) {
        self.0
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(line.into());
        self.0.1.notify_all();
    }

    /// The lines so far.
    pub fn lines(&self) -> Vec<String> {
        self.0.0.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The lines from index `from` on (the lines of one scenario).
    pub fn since(&self, from: usize) -> Vec<String> {
        self.lines().into_iter().skip(from).collect()
    }

    /// How many lines there are.
    pub fn len(&self) -> usize {
        self.0.0.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// Blocks until at least `n` lines were logged; false if that did not happen within `guard` (a hang guard).
    pub fn wait_for_len(&self, n: usize, guard: Duration) -> bool {
        let g = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        let (g, _) = self
            .0
            .1
            .wait_timeout_while(g, guard, |l| l.len() < n)
            .unwrap_or_else(|p| p.into_inner());
        g.len() >= n
    }

    /// Blocks until an end line was logged; false if that did not happen within `guard` (a hang guard).
    pub fn wait_for_end_line(&self, guard: Duration) -> bool {
        let g = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        let (g, _) = self
            .0
            .1
            .wait_timeout_while(g, guard, |l| !l.iter().any(|x| x.contains(END_MARKER)))
            .unwrap_or_else(|p| p.into_inner());
        g.iter().any(|x| x.contains(END_MARKER))
    }

    /// Blocks until an end line was logged at index `from` or later; false after `guard` (a hang guard).
    pub fn wait_for_end_line_since(&self, from: usize, guard: Duration) -> bool {
        self.wait_for_end_lines_since(from, 1, guard)
    }

    /// Blocks until `n` end lines were logged at index `from` or later; false after `guard` (a hang guard).
    pub fn wait_for_end_lines_since(&self, from: usize, n: usize, guard: Duration) -> bool {
        let seen = |l: &Vec<String>| {
            l.iter()
                .skip(from)
                .filter(|x| x.contains(END_MARKER))
                .count()
                >= n
        };
        let g = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        let (g, _) = self
            .0
            .1
            .wait_timeout_while(g, guard, |l| !seen(l))
            .unwrap_or_else(|p| p.into_inner());
        seen(&g)
    }

    /// Waits for `n` end lines at index `from` or later, then until no further end line arrives for `quiet` (the window of the
    /// scenario is then over: a connection that ended twice, or one the rig did not count, shows up as an extra line). `guard`
    /// bounds the whole wait, the quiet part included: an endpoint that keeps ending connections is [`Settled::NeverQuiet`],
    /// not a hang. The quiet part can only miss a very late extra, never invent one.
    pub fn wait_settled(&self, from: usize, n: usize, guard: Duration, quiet: Duration) -> Settled {
        let start = Instant::now();
        if !self.wait_for_end_lines_since(from, n, guard) {
            return Settled::TooFew;
        }
        settle(
            &mut Live {
                log: self,
                from,
                start,
            },
            guard,
            quiet,
        )
    }

    /// Whether nothing was logged.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What the quiet-window loop needs from the world: the end lines counted so far, the time spent, and a wait for the count to change.
/// [`Live`] is the real one (a capture and the clock); the tests of the loop give a scripted one, so no test of it depends on how a
/// loaded machine schedules a thread (ER-12).
trait Settle {
    /// The time spent since the wait began (the first wait for the expected lines included).
    fn elapsed(&self) -> Duration;
    /// The end lines counted so far.
    fn count(&self) -> usize;
    /// Waits at most `max` for the count to differ from `seen`: true when it did, false when `max` passed first.
    fn changed(&mut self, seen: usize, max: Duration) -> bool;
}

/// The quiet-window loop of [`LogCapture::wait_settled`]: no further end line for `quiet` is [`Settled::Quiet`]; lines still arriving when
/// `guard` is spent are [`Settled::NeverQuiet`] (so is a quiet time that does not fit in what is left of the guard).
fn settle(world: &mut impl Settle, guard: Duration, quiet: Duration) -> Settled {
    loop {
        let left = guard.saturating_sub(world.elapsed());
        if left.is_zero() {
            return Settled::NeverQuiet;
        }
        let seen = world.count();
        if !world.changed(seen, quiet.min(left)) {
            return if quiet <= left {
                Settled::Quiet
            } else {
                Settled::NeverQuiet
            };
        }
    }
}

/// The real world of [`settle`]: the end lines of a capture from index `from` on, and the clock since `start`.
struct Live<'a> {
    log: &'a LogCapture,
    from: usize,
    start: Instant,
}

impl Live<'_> {
    fn count_in(&self, lines: &[String]) -> usize {
        lines
            .iter()
            .skip(self.from)
            .filter(|x| x.contains(END_MARKER))
            .count()
    }
}

impl Settle for Live<'_> {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    fn count(&self) -> usize {
        self.count_in(&self.log.lines())
    }

    fn changed(&mut self, seen: usize, max: Duration) -> bool {
        let g = self.log.0.0.lock().unwrap_or_else(|p| p.into_inner());
        let (_held, timeout) = self
            .log
            .0
            .1
            .wait_timeout_while(g, max, |l| self.count_in(l) == seen)
            .unwrap_or_else(|p| p.into_inner());
        !timeout.timed_out()
    }
}

/// Every end line in `lines`, in order.
pub fn end_lines(lines: &[String]) -> Vec<&String> {
    lines.iter().filter(|l| l.contains(END_MARKER)).collect()
}

/// The first end line in `lines`.
pub fn find_end_line(lines: &[String]) -> Option<String> {
    lines.iter().find(|l| l.contains(END_MARKER)).cloned()
}

/// The value of `key` in an end line (`key=value` separated by spaces).
pub fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let after = line.split(END_MARKER).nth(1)?;
    after
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
}

struct Forward(LogCapture);

impl log::Log for Forward {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            self.0.push(format!("{} {}", r.level(), r.args()));
        }
    }

    fn flush(&self) {}
}

/// The capture of this process's `log` records (Info and up), installing the logger on first use. An error when another
/// logger already owns the process: a rig then cannot see the endpoint's lines and says so instead of passing quietly.
/// Under `cargo test` the tests of one binary share the process, so a neighbour's lines can appear in a window; nextest runs
/// each test in its own process.
pub fn process_capture() -> Result<LogCapture, String> {
    static CAPTURE: std::sync::OnceLock<Result<LogCapture, String>> = std::sync::OnceLock::new();
    CAPTURE
        .get_or_init(|| {
            let capture = LogCapture::new();
            log::set_logger(Box::leak(Box::new(Forward(capture.clone()))))
                .map_err(|_| "another logger is installed in this process; the rig cannot capture the end lines".to_string())?;
            log::set_max_level(log::LevelFilter::Info);
            Ok(capture)
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted world: the next end line arrives after `gap(count)` (never when `None`), on a clock that only the script moves.
    struct Script<G: Fn(usize) -> Option<Duration>> {
        now: Duration,
        count: usize,
        gap: G,
    }

    impl<G: Fn(usize) -> Option<Duration>> Settle for Script<G> {
        fn elapsed(&self) -> Duration {
            self.now
        }

        fn count(&self) -> usize {
            self.count
        }

        fn changed(&mut self, _seen: usize, max: Duration) -> bool {
            match (self.gap)(self.count) {
                Some(g) if g <= max => {
                    self.now += g;
                    self.count += 1;
                    true
                }
                _ => {
                    self.now += max;
                    false
                }
            }
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A writer that never goes quiet (a line every 10 ms, the quiet time 50 ms) ends the wait at the guard, not never. The clock is the
    /// script's, so no machine load moves it (it was a real thread against a real 50 ms window, and failed under load).
    #[test]
    fn a_writer_that_never_goes_quiet_ends_the_wait_at_the_guard_not_never() {
        let mut world = Script {
            now: Duration::ZERO,
            count: 0,
            gap: |_| Some(ms(10)),
        };
        assert_eq!(settle(&mut world, ms(300), ms(50)), Settled::NeverQuiet);
        assert!(
            world.now >= ms(300),
            "the wait ended at the guard: {:?}",
            world.now
        );
        assert!(world.count > 0, "lines arrived while it waited");
    }

    /// A gap longer than the quiet time ends the window as `Quiet`, however many lines came before it.
    #[test]
    fn a_gap_longer_than_the_quiet_time_settles_and_a_shorter_one_does_not() {
        let mut gap_after_three = Script {
            now: Duration::ZERO,
            count: 0,
            gap: |c| (c < 3).then(|| ms(40)),
        };
        assert_eq!(
            settle(&mut gap_after_three, ms(300), ms(50)),
            Settled::Quiet
        );
        assert_eq!(
            gap_after_three.count, 3,
            "the three lines came, then 50 ms of quiet"
        );
        let mut too_short = Script {
            now: Duration::ZERO,
            count: 0,
            gap: |_| Some(ms(49)),
        };
        assert_eq!(settle(&mut too_short, ms(300), ms(50)), Settled::NeverQuiet);
    }

    /// A quiet time that does not fit in what is left of the guard is `NeverQuiet`, not `Quiet` (the endpoint was not seen quiet).
    #[test]
    fn a_quiet_time_longer_than_the_guard_is_never_quiet() {
        let mut silent = Script {
            now: Duration::ZERO,
            count: 0,
            gap: |_| None,
        };
        assert_eq!(settle(&mut silent, ms(30), ms(50)), Settled::NeverQuiet);
        let mut fits = Script {
            now: Duration::ZERO,
            count: 0,
            gap: |_| None,
        };
        assert_eq!(settle(&mut fits, ms(300), ms(50)), Settled::Quiet);
    }

    /// The real world: a line that is already there when the wait looks counts as a change at once, with no waiting.
    #[test]
    fn the_live_world_sees_a_line_that_arrived_before_it_looked() {
        let log = LogCapture::new();
        let mut live = Live {
            log: &log,
            from: 0,
            start: Instant::now(),
        };
        assert_eq!(live.count(), 0);
        log.push(format!("INFO {END_MARKER} id=a1 drain=eof"));
        log.push("INFO not an end line");
        assert!(
            live.changed(0, Duration::from_secs(5)),
            "the pushed line is a change"
        );
        assert_eq!(live.count(), 1, "only end lines count");
    }

    #[test]
    fn a_quiet_log_settles_and_a_missing_line_is_too_few() {
        let log = LogCapture::new();
        log.push(format!("INFO {END_MARKER} id=a1 drain=eof"));
        let (guard, quiet) = (Duration::from_secs(5), Duration::from_millis(20));
        assert_eq!(log.wait_settled(0, 1, guard, quiet), Settled::Quiet);
        assert_eq!(
            log.wait_settled(0, 2, Duration::from_millis(50), quiet),
            Settled::TooFew
        );
    }
}
