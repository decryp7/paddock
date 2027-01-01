//! Waiting on a condition in a test (ADR 0041 §3): poll the condition, never sleep a guessed time. The poll interval is the only
//! real time here and the bound is a hang guard, not a verdict: a test that passes or fails never depends on how long it took,
//! only a condition that never holds fails, with the name of what was waited for.
//!
//! Every wait in a test is bounded by the one value [`HANG_GUARD`] (user decision 711): a test has no wait clock of its own (conformance
//! C71, "one wait value"). Two chained waits that both hang still end before nextest's 15-minute stop, each with its own message.
//!
//! One wait is no part of that: whoever waits for another test to build a git fixture ([`crate::git_fixture`], `LONGEST_WAIT`) waits for
//! work that may be slow and still be right, so it ends just before nextest would end it.
//!
//! This crate owns real time for tests (conformance C71 skips it); a test calls these instead of `thread::sleep`.

use std::time::{Duration, Instant};

/// The one hang detector of every wait in a test: its value and the measurement behind it are in [`paddock_env::hang_guard`], its one
/// definition (user decision 711).
pub use paddock_env::hang_guard::HANG_GUARD;

/// The first poll interval and the longest one: the interval doubles from the first to the last (also the pace of
/// `paddock_testkit_start`'s waits).
pub const FIRST: Duration = Duration::from_micros(200);
pub const LAST: Duration = Duration::from_millis(20);

/// How many things a wait keeps of what it saw, and how much of each: a failure names them without flooding the log.
pub const SEEN_ITEMS: usize = 16;
/// The longest a seen item is printed, in characters.
pub const SEEN_ITEM_CHARS: usize = 160;

/// What a wait saw while it waited, bounded ([`SEEN_ITEMS`] items of at most [`SEEN_ITEM_CHARS`] characters each, the count of the
/// rest): the give-up message says `waiting for <what>; saw: [<items>]`, so a failure shows what did arrive (user decision 752).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    items: Vec<String>,
    more: usize,
}

impl Seen {
    /// Nothing seen yet.
    pub fn new() -> Seen {
        Seen::default()
    }

    /// Records one thing, by its `Debug` text, cut to [`SEEN_ITEM_CHARS`].
    pub fn push(&mut self, item: &dyn std::fmt::Debug) {
        if self.items.len() >= SEEN_ITEMS {
            self.more += 1;
            return;
        }
        let text = format!("{item:?}");
        let cut: String = text.chars().take(SEEN_ITEM_CHARS).collect();
        self.items.push(if cut.len() < text.len() {
            format!("{cut}...")
        } else {
            cut
        });
    }

    /// Records `item` unless it is the same text as the last one kept (a poll that sees the same state again adds nothing).
    pub fn push_changed(&mut self, item: &dyn std::fmt::Debug) {
        let text = format!("{item:?}");
        let cut: String = text.chars().take(SEEN_ITEM_CHARS).collect();
        let shown = if cut.len() < text.len() {
            format!("{cut}...")
        } else {
            cut
        };
        if self.more == 0 && self.items.last() == Some(&shown) {
            return;
        }
        if self.items.len() >= SEEN_ITEMS {
            self.more += 1;
        } else {
            self.items.push(shown);
        }
    }
}

impl std::fmt::Display for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}", self.items.join(", "))?;
        if self.more > 0 {
            write!(f, ", ... (+{} more)", self.more)?;
        }
        write!(f, "]")
    }
}

/// The start and end events of one wait (ER-27): one line each on the test's stderr, which nextest keeps with the test, sharing an
/// id, so a wait that hung or was killed shows its start without an end. `what` names it; the caller's file and line say where.
struct Event {
    id: u64,
    what: String,
    at: &'static std::panic::Location<'static>,
    began: Instant,
}

impl Event {
    fn start(what: &str, guard: Duration, at: &'static std::panic::Location<'static>) -> Event {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        eprintln!(
            "paddock-wait start id={}-{id} what={what:?} at={}:{} bound={guard:?}",
            std::process::id(),
            at.file(),
            at.line()
        );
        Event {
            id,
            what: what.to_string(),
            at,
            began: Instant::now(),
        }
    }

    fn end(&self, outcome: &str) {
        eprintln!(
            "paddock-wait end id={}-{} what={:?} at={}:{} outcome={outcome} after={:?}",
            std::process::id(),
            self.id,
            self.what,
            self.at.file(),
            self.at.line(),
            self.began.elapsed()
        );
    }
}

/// The give-up message of every named wait: what it waited for, the bound, and what it saw.
pub fn gave_up(what: &str, guard: Duration, seen: &Seen) -> String {
    format!("timed out after {guard:?} waiting for {what}; saw: {seen}")
}

/// Polls `f` until it returns `Some(value)`; `None` after `guard`. The last poll happens after the bound too, so a value that arrived
/// while the thread slept is not lost. Writes the wait's start and end events (named by the caller's place).
#[track_caller]
pub fn poll_for<T>(guard: Duration, f: impl FnMut() -> Option<T>) -> Option<T> {
    let event = Event::start("a poll", guard, std::panic::Location::caller());
    let got = poll_quiet(guard, f);
    event.end(if got.is_some() { "ok" } else { "gave-up" });
    got
}

/// [`poll_for`] without events, for the named waits that write their own.
fn poll_quiet<T>(guard: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + guard;
    let mut pause = FIRST;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= end {
            return f();
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(LAST);
    }
}

/// Polls until `f` becomes true, for at most `guard`; returns whether it did (it does not mean the condition *stays* true). A caller
/// that ignores the answer writes `let _ =`: most callers check the effect afterwards.
#[must_use]
#[track_caller]
pub fn poll_until_within(guard: Duration, mut f: impl FnMut() -> bool) -> bool {
    poll_for(guard, || f().then_some(())).is_some()
}

/// Retries an action: runs `f` (which does something and returns whether it is done) first at once, then every `every`, until it
/// returns true or `guard` has passed; returns whether it did. Use it for actions that change things (a delete, a command that logs),
/// where [`poll_until_within`]'s fast poll would run them back to back.
#[must_use]
#[track_caller]
pub fn retry_within(guard: Duration, every: Duration, mut f: impl FnMut() -> bool) -> bool {
    let event = Event::start("a retried action", guard, std::panic::Location::caller());
    let began = Instant::now();
    let done = retry_within_on(
        guard,
        every,
        &mut f,
        &mut || began.elapsed(),
        &mut std::thread::sleep,
    );
    event.end(if done { "ok" } else { "gave-up" });
    done
}

/// [`retry_within`] on a clock and a sleep of the caller's, for a test of what happens at the guard: time then moves only when the
/// retry sleeps, so a slow host cannot use the guard up inside one step.
#[must_use]
pub fn retry_within_on(
    guard: Duration,
    every: Duration,
    f: &mut dyn FnMut() -> bool,
    now: &mut dyn FnMut() -> Duration,
    sleep: &mut dyn FnMut(Duration),
) -> bool {
    let end = now() + guard;
    loop {
        if f() {
            return true;
        }
        if now() >= end {
            return false;
        }
        sleep(every);
    }
}

/// Waits until `f` holds (at most [`HANG_GUARD`]); panics naming `what` when it never does.
#[track_caller]
pub fn wait_until(what: &str, f: impl FnMut() -> bool) {
    wait_until_within(what, HANG_GUARD, f);
}

/// [`wait_until`] with a bound of the caller's.
#[track_caller]
pub fn wait_until_within(what: &str, guard: Duration, mut f: impl FnMut() -> bool) {
    wait_for_within(what, guard, || f().then_some(()));
}

/// Waits until `f` gives a value (at most [`HANG_GUARD`]) and returns it; panics naming `what` when it never does.
#[track_caller]
pub fn wait_for<T>(what: &str, f: impl FnMut() -> Option<T>) -> T {
    wait_for_within(what, HANG_GUARD, f)
}

/// [`wait_for`] with a bound of the caller's.
#[track_caller]
pub fn wait_for_within<T>(what: &str, guard: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    wait_core(what, guard, |_| f())
}

/// Waits until `look` gives `Ok(value)` (at most [`HANG_GUARD`]) and returns it; every `Err(state)` it gives meanwhile is what the
/// wait saw, and a wait that gives up panics with `waiting for <what>; saw: [<states>]` (each change kept, bounded: [`Seen`]).
#[track_caller]
pub fn wait_for_seen<T, S: std::fmt::Debug>(what: &str, look: impl FnMut() -> Result<T, S>) -> T {
    wait_seen_within(what, HANG_GUARD, look)
}

#[track_caller]
fn wait_seen_within<T, S: std::fmt::Debug>(
    what: &str,
    guard: Duration,
    mut look: impl FnMut() -> Result<T, S>,
) -> T {
    wait_core(what, guard, |seen| match look() {
        Ok(v) => Some(v),
        Err(state) => {
            seen.push_changed(&state);
            None
        }
    })
}

/// The one named poll: start and end events, the kit's backoff, and the give-up message with what `look` recorded as seen.
#[track_caller]
fn wait_core<T>(what: &str, guard: Duration, mut look: impl FnMut(&mut Seen) -> Option<T>) -> T {
    let event = Event::start(what, guard, std::panic::Location::caller());
    let mut seen = Seen::new();
    match poll_quiet(guard, || look(&mut seen)) {
        Some(v) => {
            event.end("ok");
            v
        }
        None => {
            event.end("gave-up");
            panic!("{}", gave_up(what, guard, &seen))
        }
    }
}

/// Waits for a value on `rx` (at most [`HANG_GUARD`]); panics naming `what` when none comes or when every sender is gone
/// without sending (a dropped sender is a failed test, not a longer wait).
#[track_caller]
pub fn recv<T>(what: &str, rx: &std::sync::mpsc::Receiver<T>) -> T {
    recv_within(what, HANG_GUARD, rx)
}

/// [`recv`] with a bound of the caller's.
#[track_caller]
pub fn recv_within<T>(what: &str, guard: Duration, rx: &std::sync::mpsc::Receiver<T>) -> T {
    let event = Event::start(what, guard, std::panic::Location::caller());
    match rx.recv_timeout(guard) {
        Ok(v) => {
            event.end("ok");
            v
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            event.end("gave-up");
            panic!("{}", gave_up(what, guard, &Seen::new()))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            event.end("senders-gone");
            panic!("every sender was dropped before sending {what}; saw: []")
        }
    }
}

/// Waits for the first value on `rx` that `wanted` accepts (at most [`HANG_GUARD`]) and returns it; the values before it are
/// dropped and kept as what the wait saw, so a wait that gives up (or whose senders are all gone) says
/// `waiting for <what>; saw: [<values>]`.
#[track_caller]
pub fn recv_where<T: std::fmt::Debug>(
    what: &str,
    rx: &std::sync::mpsc::Receiver<T>,
    wanted: impl FnMut(&T) -> bool,
) -> T {
    recv_where_within(what, HANG_GUARD, rx, wanted)
}

/// [`recv_where`] with a bound of the caller's.
#[track_caller]
pub fn recv_where_within<T: std::fmt::Debug>(
    what: &str,
    guard: Duration,
    rx: &std::sync::mpsc::Receiver<T>,
    mut wanted: impl FnMut(&T) -> bool,
) -> T {
    let event = Event::start(what, guard, std::panic::Location::caller());
    let end = Instant::now() + guard;
    let mut seen = Seen::new();
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(v) if wanted(&v) => {
                event.end("ok");
                return v;
            }
            Ok(other) => seen.push(&other),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                event.end("gave-up");
                panic!("{}", gave_up(what, guard, &seen))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                event.end("senders-gone");
                panic!("every sender was dropped before sending {what}; saw: {seen}")
            }
        }
    }
}

/// A counter of work done, for [`guarded`]: the work calls [`Progress::tick`] for every unit it finishes (a file scanned, a line
/// read), from any thread. Cloning shares the count.
#[derive(Debug, Clone, Default)]
pub struct Progress(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl Progress {
    /// A counter at zero.
    pub fn new() -> Progress {
        Progress::default()
    }

    /// One more unit done.
    pub fn tick(&self) {
        self.add(1);
    }

    /// `n` more units done.
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// Units done so far.
    pub fn get(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Follows work that shows its own progress as a level (rows committed, bytes read; any change counts, so a counter that
    /// starts again in a new phase is progress too): asks `look` with the kit's backoff, ticks whenever the level it gives
    /// changes, and returns once `look` says the work is done. It has no bound of its own: call it inside [`guarded`], whose
    /// stall limit ends work whose level stops changing.
    pub fn follow(&self, mut look: impl FnMut() -> (u64, bool)) {
        let mut last = None;
        let mut pause = FIRST;
        loop {
            let (level, done) = look();
            if last != Some(level) {
                last = Some(level);
                self.tick();
            }
            if done {
                return;
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(LAST);
        }
    }
}

/// The pure part of a progress guard (ADR 0071): stalled only when the count has not grown for `limit`. Time is a number the
/// caller passes, so the rule is tested with no clock.
#[derive(Debug, Clone, Copy)]
pub struct StallGuard {
    limit: Duration,
    last: u64,
    since: Duration,
}

impl StallGuard {
    /// A guard that calls a count stalled after `limit` without growth, counted from `now`, when the count stood at `progress`.
    pub fn new(limit: Duration, now: Duration, progress: u64) -> StallGuard {
        StallGuard {
            limit,
            last: progress,
            since: now,
        }
    }

    /// Looks at the count at time `now`; `true` when it has not grown for the whole limit.
    pub fn stalled(&mut self, progress: u64, now: Duration) -> bool {
        if progress != self.last {
            self.last = progress;
            self.since = now;
            return false;
        }
        now.saturating_sub(self.since) >= self.limit
    }
}

/// Runs `work` on its own thread and waits for it under a progress guard instead of a total time: a slow disk that keeps
/// finishing units passes however long it takes, and only work that finishes no unit for `stall_limit` fails, naming `what`
/// and how far it got (ADR 0071). The work reports through the [`Progress`] it is given.
///
/// A hung worker is left running (it cannot be stopped); the panic ends the test and the process ends it.
// conformance: hang-guard
pub fn guarded<T: Send + 'static>(
    what: &str,
    stall_limit: Duration,
    work: impl FnOnce(Progress) -> T + Send + 'static,
) -> T {
    let progress = Progress::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let mine = progress.clone();
    std::thread::spawn(move || {
        // A send fails only when the waiter has given up.
        drop(
            tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || work(mine),
            ))),
        );
    });
    let began = Instant::now();
    let mut guard = StallGuard::new(stall_limit, Duration::ZERO, progress.get());
    loop {
        match rx.recv_timeout(LAST) {
            Ok(Ok(value)) => return value,
            Ok(Err(panic)) => std::panic::resume_unwind(panic),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if guard.stalled(progress.get(), began.elapsed()) {
                    panic!(
                        "{what} is hung: no progress for {stall_limit:?} after {} units (a slow host passes; only work that finishes nothing fails)",
                        progress.get()
                    );
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("the worker of {what} ended without a result")
            }
        }
    }
}

/// One look at a condition for [`wait_progressing`]: done with a value, or not yet, at a level that shows how far the work behind
/// it has come (lines written, files made, jobs ended; any change counts as progress, so a counter that starts again does too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look<T> {
    /// The condition holds; the wait returns this value.
    Done(T),
    /// Not yet, at this level.
    At(u64),
}

/// Waits until `look` says [`Look::Done`], polling with the kit's backoff (from [`FIRST`] up to [`LAST`]), and fails only when
/// the level `look` reports has not changed for `no_progress` (ADR 0103): a host that is slow but keeps moving passes however long
/// it takes, and a wait that sees nothing move fails with the level it stood at and how long it stood there. This is the wait for
/// several steps in a row, where one total budget would add up every step's cost on a loaded host (runs 8060-8099).
///
/// The bound of the whole test stays nextest's: keep `no_progress` well under it, so a stall fails here with this message first.
pub fn wait_progressing<T>(what: &str, no_progress: Duration, look: impl FnMut() -> Look<T>) -> T {
    let began = Instant::now();
    wait_progressing_on(
        what,
        no_progress,
        look,
        &mut || began.elapsed(),
        &mut std::thread::sleep,
    )
}

/// [`wait_progressing`] on a clock and a sleep of the caller's (the kit's tests drive both, so the schedule and the stall rule
/// are tested without real time).
fn wait_progressing_on<T>(
    what: &str,
    no_progress: Duration,
    mut look: impl FnMut() -> Look<T>,
    now: &mut dyn FnMut() -> Duration,
    sleep: &mut dyn FnMut(Duration),
) -> T {
    let mut guard: Option<StallGuard> = None;
    let mut pause = FIRST;
    loop {
        let level = match look() {
            Look::Done(v) => return v,
            Look::At(level) => level,
        };
        let at = now();
        let g = guard.get_or_insert_with(|| StallGuard::new(no_progress, at, level));
        if g.stalled(level, at) {
            panic!(
                "{what} made no progress for {no_progress:?}: it stood at {level} (after {at:?} in all; a slow host that keeps moving passes, only a stall fails)"
            );
        }
        sleep(pause);
        pause = (pause * 2).min(LAST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn recv_returns_the_value_and_names_a_dropped_sender() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(7).unwrap();
        assert_eq!(recv("a value", &rx), 7);
        drop(tx);
        let e = std::panic::catch_unwind(|| recv("the gone value", &rx)).unwrap_err();
        assert!(
            e.downcast_ref::<String>()
                .unwrap()
                .contains("every sender was dropped before sending the gone value")
        );
    }

    fn panic_text(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let e = std::panic::catch_unwind(f).unwrap_err();
        e.downcast_ref::<String>().cloned().unwrap_or_default()
    }

    #[test]
    fn a_receive_that_gives_up_names_what_it_waited_for_and_every_value_that_did_arrive() {
        let (tx, rx) = std::sync::mpsc::channel();
        for n in [1, 2, 3] {
            tx.send(n).unwrap();
        }
        let m = panic_text(move || {
            let _ = recv_where_within("the value 9", Duration::from_millis(30), &rx, |v| *v == 9);
            drop(tx);
        });
        assert!(m.contains("waiting for the value 9; saw: [1, 2, 3]"), "{m}");
        // Positive control: the same wait finds the value when it comes, and returns it.
        let (tx, rx) = std::sync::mpsc::channel();
        for n in [1, 9] {
            tx.send(n).unwrap();
        }
        assert_eq!(recv_where("the value 9", &rx, |v| *v == 9), 9);
    }

    #[test]
    fn a_poll_that_gives_up_names_what_it_waited_for_and_each_state_it_saw() {
        let mut n = 0;
        let m = panic_text(std::panic::AssertUnwindSafe(|| {
            let _: () = wait_seen_within("the job to end", Duration::from_millis(30), || {
                n += 1;
                Err(if n < 3 { "queued" } else { "running" })
            });
        }));
        assert!(
            m.contains("waiting for the job to end; saw: [\"queued\", \"running\"]"),
            "{m}"
        );
        let m =
            panic_text(|| wait_until_within("the impossible", Duration::from_millis(5), || false));
        assert!(m.contains("waiting for the impossible; saw: []"), "{m}");
        let m = panic_text(|| {
            let (_tx, rx) = std::sync::mpsc::channel::<u8>();
            recv_within("a reply", Duration::from_millis(5), &rx);
        });
        assert!(m.contains("waiting for a reply; saw: []"), "{m}");
    }

    #[test]
    fn what_a_wait_saw_is_bounded_in_items_and_in_length() {
        let mut s = Seen::new();
        for n in 0..100 {
            s.push(&n);
        }
        s.push(&"x".repeat(1000));
        let text = s.to_string();
        assert!(text.ends_with(", ... (+85 more)]"), "{text}");
        let mut long = Seen::new();
        long.push(&"y".repeat(1000));
        assert!(long.to_string().len() < SEEN_ITEM_CHARS + 10, "{long}");
        let mut same = Seen::new();
        for _ in 0..5 {
            same.push_changed(&"idle");
        }
        assert_eq!(
            same.to_string(),
            "[\"idle\"]",
            "a state seen again is kept once"
        );
    }

    #[test]
    fn a_condition_that_holds_at_once_is_not_polled_again() {
        let calls = AtomicUsize::new(0);
        wait_until("a true condition", || {
            calls.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_condition_set_by_another_thread_ends_the_wait() {
        let flag = Arc::new(AtomicBool::new(false));
        let setter = flag.clone();
        let t = std::thread::spawn(move || setter.store(true, Ordering::SeqCst));
        wait_until("the flag", || flag.load(Ordering::SeqCst));
        t.join().unwrap();
    }

    #[test]
    fn a_condition_that_never_holds_gives_up_after_the_bound_and_is_polled_once_more() {
        let calls = AtomicUsize::new(0);
        let held = poll_until_within(Duration::from_millis(30), || {
            calls.fetch_add(1, Ordering::SeqCst);
            false
        });
        assert!(!held);
        assert!(
            calls.load(Ordering::SeqCst) >= 2,
            "polled at least at the start and after the bound"
        );
    }

    #[test]
    fn a_value_is_returned_and_a_missing_one_is_none() {
        let mut n = 0;
        let v = poll_for(Duration::from_secs(5), || {
            n += 1;
            (n == 3).then_some(n * 10)
        });
        assert_eq!(v, Some(30));
        assert_eq!(poll_for::<u8>(Duration::from_millis(10), || None), None);
        assert_eq!(wait_for("three", || Some(3)), 3);
    }

    #[test]
    #[should_panic(expected = "waiting for the impossible")]
    fn a_condition_that_never_holds_panics_naming_what_was_waited_for() {
        wait_until_within("the impossible", Duration::from_millis(5), || false);
    }

    #[test]
    #[should_panic(expected = "waiting for a value that never comes")]
    fn a_value_that_never_comes_panics_naming_what_was_waited_for() {
        let _: u8 = wait_for_within("a value that never comes", Duration::from_millis(5), || {
            None
        });
    }

    #[test]
    fn a_retried_action_runs_at_once_then_at_its_own_interval() {
        let mut runs = 0;
        assert!(retry_within(
            Duration::from_secs(5),
            Duration::from_millis(1),
            || {
                runs += 1;
                runs == 3
            }
        ));
        assert_eq!(runs, 3);
        let mut never = 0;
        assert!(!retry_within(
            Duration::from_millis(20),
            Duration::from_millis(10),
            || {
                never += 1;
                false
            }
        ));
        assert!(
            (2..=4).contains(&never),
            "a fixed interval, not a fast poll: {never}"
        );
    }

    /// A fake clock and sleep for [`wait_progressing_on`]: time moves only when the wait sleeps.
    fn on_fake<T>(
        what: &str,
        no_progress: Duration,
        mut look: impl FnMut(Duration) -> Look<T>,
    ) -> (T, Vec<Duration>) {
        let t = std::cell::Cell::new(Duration::ZERO);
        let mut pauses = Vec::new();
        let v = wait_progressing_on(
            what,
            no_progress,
            || look(t.get()),
            &mut || t.get(),
            &mut |d| {
                pauses.push(d);
                t.set(t.get() + d);
            },
        );
        (v, pauses)
    }

    #[test]
    fn a_progressing_wait_sleeps_the_backoff_schedule_between_looks() {
        let mut looks = 0;
        let ((), pauses) = on_fake("a condition", Duration::from_secs(5), |_| {
            looks += 1;
            if looks == 6 {
                Look::Done(())
            } else {
                Look::At(looks)
            }
        });
        let want: Vec<Duration> = (0..5).map(|i| (FIRST * 2u32.pow(i)).min(LAST)).collect();
        assert_eq!(pauses, want);
        assert!(pauses.windows(2).all(|w| w[1] == (w[0] * 2).min(LAST)));
    }

    #[test]
    fn a_progressing_wait_outlasts_its_no_progress_bound_while_the_level_moves() {
        // 400 ms of fake time, moving every 10 ms: four times the 100 ms no-progress bound in total, never stalled.
        let (v, _) = on_fake("a moving level", Duration::from_millis(100), |t| {
            let ms = t.as_millis() as u64;
            if ms >= 400 {
                Look::Done(ms)
            } else {
                Look::At(ms / 10)
            }
        });
        assert!(v >= 400, "{v}");
    }

    #[test]
    fn a_progressing_wait_fails_after_the_bound_once_the_level_stops_and_names_it() {
        let stuck_at = std::cell::Cell::new(Duration::ZERO);
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            on_fake::<()>("a stuck level", Duration::from_millis(80), |t| {
                stuck_at.set(t);
                // Moves for 150 ms, then stands at 15 for good.
                Look::At((t.as_millis() as u64 / 10).min(15))
            })
        }))
        .unwrap_err();
        let m = e.downcast_ref::<String>().unwrap();
        assert!(
            m.contains("a stuck level made no progress for 80ms: it stood at 15"),
            "{m}"
        );
        // A lower bound only: not a total budget from the start (80 ms), but the stall's own bound after the last move (150 + 80 ms).
        assert!(
            stuck_at.get() >= Duration::from_millis(230),
            "{:?}",
            stuck_at.get()
        );
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn a_count_that_keeps_growing_is_never_stalled_however_long_it_takes() {
        let mut g = StallGuard::new(S(60), S(0), 0);
        // Two hours of work, one unit every 59 s: far over the limit in total, never over it between units.
        for n in 1..=122u64 {
            assert!(!g.stalled(n, S(n * 59)), "unit {n}");
        }
    }

    #[test]
    fn a_count_that_stops_is_stalled_after_the_limit_and_not_before() {
        let mut g = StallGuard::new(S(60), S(0), 0);
        assert!(!g.stalled(5, S(100)));
        assert!(!g.stalled(5, S(159)));
        assert!(g.stalled(5, S(160)));
    }

    #[test]
    fn a_guard_starts_from_the_count_it_is_given() {
        // A count that already stood at 5 and never moves is stalled at the limit; a guard that assumed 0 would call 5 growth.
        let mut g = StallGuard::new(S(60), S(10), 5);
        assert!(!g.stalled(5, S(69)));
        assert!(g.stalled(5, S(70)));
    }

    #[test]
    fn a_slow_but_finishing_job_passes_and_returns_its_value() {
        let v = guarded("a counted job", S(30), |p| {
            for _ in 0..1000 {
                p.tick();
            }
            p.get()
        });
        assert_eq!(v, 1000);
    }

    #[test]
    #[should_panic(expected = "a job that finishes nothing is hung")]
    fn a_job_that_finishes_no_unit_is_reported_as_hung_naming_what_it_was() {
        let (_keep, held) = std::sync::mpsc::channel::<()>();
        // conformance: hang-guard — the stall limit is the thing under test; the worker is blocked on a channel that is never sent
        let _: () = guarded(
            "a job that finishes nothing",
            Duration::from_millis(40),
            move |_| {
                let _ = held.recv();
            },
        );
    }

    #[test]
    fn following_a_level_ticks_for_every_change_and_ends_when_the_work_is_done() {
        let p = Progress::new();
        // Levels as a job shows them: a repeat is no progress, a counter that starts again in a new phase is.
        let levels = [
            (0, false),
            (0, false),
            (5, false),
            (5, false),
            (9, false),
            (2, false),
            (2, true),
        ];
        let mut at = 0;
        p.follow(|| {
            let l = levels[at];
            at += 1;
            l
        });
        assert_eq!(at, levels.len(), "asked until the work said it was done");
        assert_eq!(p.get(), 4, "one tick per new level: 0, 5, 9, 2");
    }

    #[test]
    #[should_panic(expected = "a job whose level stops changing is hung")]
    fn a_followed_level_that_stops_changing_is_a_stall_of_the_guard() {
        // conformance: hang-guard — the stall limit is the thing under test; the level never changes and the work never ends
        let _: () = guarded(
            "a job whose level stops changing",
            Duration::from_millis(40),
            |p| p.follow(|| (7, false)),
        );
    }

    #[test]
    #[should_panic(expected = "boom")]
    fn a_panic_in_the_work_is_the_tests_panic() {
        guarded("a job", S(30), |_| panic!("boom"));
    }
}
