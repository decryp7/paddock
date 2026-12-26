//! A debounced writer of the app's messages: the latest list scheduled is written once after a quiet delay, on its own
//! thread, so a burst of changes is one write and no write happens under the centre's locks. [`Debounced::flush`]
//! writes what is pending now (the app is closing; tests); dropping the writer writes it too.

use super::centre::Notice;
use paddock_env::hang_guard::HANG_GUARD;
use paddock_jobs::CancelToken;
use paddock_jobs::time::{Clock, Deadline};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

type Value = Vec<Notice>;
type Write = Arc<dyn Fn(Value) + Send + Sync>;
/// Starts the writer thread (a parameter so a test can make it fail).
type Spawn = fn(&str, Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

struct State {
    value: Option<Value>,
    /// On the writer's clock's monotonic reading.
    due: Option<Duration>,
    writing: bool,
    closed: bool,
    /// Cancelled (and replaced) each time a write ends, so a flush waiting on the clock wakes at once and looks again.
    settled: CancelToken,
    /// Cancelled (and replaced) on every change, so the writer's wait on the clock ends at once.
    poke: CancelToken,
}

impl State {
    fn poke(&mut self) {
        self.poke.cancel();
        self.poke = CancelToken::new();
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    clock: Arc<dyn Clock>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Writes the latest scheduled list after `delay` without a newer one.
pub struct Debounced {
    shared: Arc<Shared>,
    delay: Duration,
    /// Set when the writer thread could not start: every list is written at once by the caller.
    inline: Option<Write>,
}

fn spawn_thread(name: &str, run: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(run)
        .map(drop)
}

impl Debounced {
    /// A writer calling `write` with each settled list, the delay measured on `clock` (the notification centre's).
    pub fn on_clock(
        clock: Arc<dyn Clock>,
        delay: Duration,
        write: impl Fn(Value) + Send + Sync + 'static,
    ) -> Debounced {
        Self::spawn_with(clock, delay, Arc::new(write), spawn_thread)
    }

    fn spawn_with(clock: Arc<dyn Clock>, delay: Duration, write: Write, spawn: Spawn) -> Debounced {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                value: None,
                due: None,
                writing: false,
                closed: false,
                settled: CancelToken::new(),
                poke: CancelToken::new(),
            }),
            changed: Condvar::new(),
            clock,
        });
        let (s, w) = (shared.clone(), write.clone());
        let inline = match spawn(
            "paddock-notifications-writer",
            Box::new(move || run(&s, &w)),
        ) {
            Ok(()) => None,
            Err(e) => {
                log::warn!(target: "paddock_health", "The notifications writer could not start; writing at once: {e}");
                Some(write)
            }
        };
        Debounced {
            shared,
            delay,
            inline,
        }
    }

    /// Schedules `value` (replacing one not yet written).
    pub fn schedule(&self, value: Value) {
        if let Some(write) = &self.inline {
            write(value);
            return;
        }
        let mut g = self.shared.lock();
        g.value = Some(value);
        g.due = Some(self.shared.clock.monotonic().saturating_add(self.delay));
        g.poke();
        self.shared.changed.notify_all();
    }

    /// True while a list is scheduled or being written: the non-blocking query (no caller of the app needs it; a test reads
    /// the pure state with it instead of racing a short flush).
    #[cfg(test)]
    fn is_writing(&self) -> bool {
        let g = self.shared.lock();
        g.value.is_some() || g.writing
    }

    /// Writes what is pending now and waits until the writer has finished it, however long a slow disk takes: the writer's own
    /// completion ends the wait. [`HANG_GUARD`], measured on the writer's clock, only ends a writer that never answers, and
    /// then this is false (ER-12).
    pub fn flush(&self) -> bool {
        let deadline = Deadline::after(self.shared.clock.clone(), HANG_GUARD);
        {
            let mut g = self.shared.lock();
            if g.value.is_some() {
                g.due = Some(Duration::ZERO);
                g.poke();
                self.shared.changed.notify_all();
            }
        }
        loop {
            let settled = {
                let g = self.shared.lock();
                if g.value.is_none() && !g.writing {
                    return true;
                }
                g.settled.clone()
            };
            let Some(left) = deadline.remaining().filter(|left| !left.is_zero()) else {
                return false;
            };
            #[expect(
                clippy::let_underscore_must_use,
                reason = "it ends when a write ends or when the hang guard runs out, and the loop looks which it was"
            )]
            let _ = self.shared.clock.wait(left, &settled);
        }
    }
}

impl Drop for Debounced {
    fn drop(&mut self) {
        let mut g = self.shared.lock();
        g.closed = true;
        g.due = Some(Duration::ZERO);
        g.poke();
        self.shared.changed.notify_all();
    }
}

/// The writer thread: waits for a due list, writes it outside the lock, ends when closed with nothing pending.
fn run(shared: &Shared, write: &Write) {
    let mut g = shared.lock();
    loop {
        let due_now = g.due.is_some_and(|due| shared.clock.monotonic() >= due) || g.closed;
        match g.value.take() {
            Some(value) if due_now => {
                g.writing = true;
                drop(g);
                write(value);
                g = shared.lock();
                g.writing = false;
                g.settled.cancel();
                g.settled = CancelToken::new();
                shared.changed.notify_all();
            }
            Some(value) => {
                g.value = Some(value);
                let wait = g.due.map_or(Duration::ZERO, |due| {
                    due.saturating_sub(shared.clock.monotonic())
                });
                let poke = g.poke.clone();
                drop(g);
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "it ends when the delay is over or at once on a change (a newer list, a flush, close), and the loop looks which it was"
                )]
                let _ = shared.clock.wait(wait, &poke);
                g = shared.lock();
            }
            None if g.closed => return,
            None => {
                g = shared
                    .changed
                    .wait(g)
                    .unwrap_or_else(PoisonError::into_inner)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::centre::{Centre, NewNotice, NoticeId, NoticeScope, NoticeSeverity};
    use paddock_jobs::time::{FakeClock, SystemClock};
    use std::sync::mpsc;

    /// A list of `n` messages.
    fn list(n: u64) -> Value {
        let mut c = Centre::new(100);
        for i in 0..n {
            c.post(
                NewNotice::new(
                    format!("c{i}"),
                    "x",
                    NoticeSeverity::Info,
                    "t",
                    NoticeScope::App,
                ),
                NoticeId(i + 1),
                0,
            );
        }
        c.notices().to_vec()
    }

    /// A writer that reports the length of each list it writes.
    fn counting(delay: Duration) -> (Debounced, mpsc::Receiver<usize>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let w = Debounced::on_clock(Arc::new(SystemClock), delay, move |v: Value| {
            let _ = tx.lock().map(|tx| tx.send(v.len()));
        });
        (w, rx)
    }

    #[test]
    fn a_burst_is_written_once_with_the_latest_value() {
        let (w, rx) = counting(Duration::from_secs(60));
        for n in 1..=5 {
            w.schedule(list(n));
        }
        assert!(rx.try_recv().is_err(), "not before the delay");
        assert!(w.flush());
        assert_eq!(rx.recv_timeout(paddock_testkit::HANG_GUARD), Ok(5));
        assert!(rx.try_recv().is_err(), "once");
        assert!(w.flush(), "nothing pending");
    }

    #[test]
    fn the_delay_runs_out_on_the_clock_and_a_newer_list_restarts_it() {
        let clock = paddock_jobs::time::FakeClock::new();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let w = Debounced::on_clock(
            Arc::new(clock.clone()),
            Duration::from_secs(2),
            move |v: Value| {
                let _ = tx.lock().map(|tx| tx.send(v.len()));
            },
        );
        w.schedule(list(1));
        assert!(clock.wait_for_started(1, paddock_testkit::HANG_GUARD));
        clock.advance(Duration::from_secs(1));
        // A newer list one second in: the wait starts again from its own two seconds.
        w.schedule(list(2));
        // The writer's restarted wait must be on the clock before time moves, or the advance can pass it by.
        assert!(clock.wait_for_started(2, paddock_testkit::HANG_GUARD));
        clock.advance(Duration::from_secs(1));
        assert!(
            rx.try_recv().is_err(),
            "not yet: one second of the newer two"
        );
        clock.advance(Duration::from_secs(1));
        assert_eq!(rx.recv_timeout(paddock_testkit::HANG_GUARD), Ok(2));
        // The system clock writes by itself after a short delay too.
        let (w2, rx2) = counting(Duration::ZERO);
        w2.schedule(list(3));
        assert_eq!(rx2.recv_timeout(paddock_testkit::HANG_GUARD), Ok(3));
        drop(w);
    }

    #[test]
    fn dropping_the_writer_writes_what_is_pending() {
        let (w, rx) = counting(Duration::from_secs(60));
        w.schedule(list(3));
        drop(w);
        assert_eq!(rx.recv_timeout(paddock_testkit::HANG_GUARD), Ok(3));
    }

    /// A writer on a fake clock whose write step blocks until the test sends on the returned gate; it reports each write's length.
    fn gated() -> (
        Debounced,
        FakeClock,
        mpsc::Sender<()>,
        mpsc::Receiver<usize>,
    ) {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate = Mutex::new(gate_rx);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let clock = FakeClock::new();
        let w = Debounced::on_clock(Arc::new(clock.clone()), Duration::ZERO, move |v: Value| {
            let _ = tx.lock().map(|tx| tx.send(v.len()));
            let _ = gate.lock().map(|g| g.recv());
        });
        (w, clock, gate_tx, rx)
    }

    /// Starts a flush on its own thread; its result arrives on the returned channel.
    fn flushing(w: &Arc<Debounced>) -> mpsc::Receiver<bool> {
        let (done_tx, done) = mpsc::channel();
        let w = w.clone();
        std::thread::spawn(move || {
            let _ = done_tx.send(w.flush());
        });
        done
    }

    #[test]
    fn a_flush_waits_for_a_slow_writer_that_is_alive() {
        let (w, clock, gate, rx) = gated();
        w.schedule(list(1));
        assert_eq!(
            rx.recv_timeout(paddock_testkit::HANG_GUARD),
            Ok(1),
            "the write started"
        );
        assert!(w.is_writing(), "still writing, asked without waiting");
        let w = Arc::new(w);
        let done = flushing(&w);
        assert!(
            clock.wait_for_started(1, paddock_testkit::HANG_GUARD),
            "the flush waits"
        );
        // One nanosecond short of the hang guard: the writer is alive, so the flush is still waiting. A bound shorter than the
        // guard has run out on the clock by now, which `pending` (waits not yet due) shows at once.
        clock.advance(HANG_GUARD - Duration::from_nanos(1));
        assert_eq!(
            clock.pending(),
            1,
            "the flush's wait is not due before the hang guard"
        );
        gate.send(()).unwrap();
        assert_eq!(done.recv_timeout(paddock_testkit::HANG_GUARD), Ok(true));
        assert!(!w.is_writing());
    }

    #[test]
    fn a_flush_says_false_only_when_the_writer_never_answers_within_the_hang_guard() {
        let (w, clock, gate, rx) = gated();
        w.schedule(list(1));
        assert_eq!(rx.recv_timeout(paddock_testkit::HANG_GUARD), Ok(1));
        let w = Arc::new(w);
        let done = flushing(&w);
        assert!(clock.wait_for_started(1, paddock_testkit::HANG_GUARD));
        clock.advance(HANG_GUARD);
        assert_eq!(
            done.recv_timeout(paddock_testkit::HANG_GUARD),
            Ok(false),
            "the writer never answered"
        );
        gate.send(()).unwrap();
        assert!(w.flush());
    }

    #[test]
    fn without_a_thread_values_are_written_at_once() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let w = Debounced::spawn_with(
            Arc::new(SystemClock),
            Duration::from_secs(60),
            Arc::new(move |v: Value| {
                let _ = tx.lock().map(|tx| tx.send(v.len()));
            }),
            |_, _| Err(std::io::Error::other("no threads")),
        );
        w.schedule(list(4));
        assert_eq!(rx.try_recv(), Ok(4));
        assert!(w.flush());
    }

    #[test]
    fn a_poisoned_lock_is_recovered() {
        let (w, rx) = counting(Duration::from_secs(60));
        let shared = w.shared.clone();
        let _ = std::thread::spawn(move || {
            let _g = shared.lock();
            panic!("poison the writer's lock");
        })
        .join();
        assert!(w.shared.state.is_poisoned());
        w.schedule(list(1));
        assert!(w.flush());
        assert_eq!(rx.recv_timeout(paddock_testkit::HANG_GUARD), Ok(1));
    }
}
