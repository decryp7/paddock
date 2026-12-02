//! The accept loop against fakes: no OS, no runtime, virtual time. A fake that has nothing more to give makes the loop wait for
//! ever, so one poll runs everything that is ready and ends at that wait.

use super::*;
use std::collections::VecDeque;
use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

/// What the fake endpoint does next.
#[derive(Default)]
struct Script {
    /// `next()`: `true` fails; empty means succeed.
    next: VecDeque<bool>,
    /// `connect()`: a client id, or the kind of the failure; empty means wait for ever.
    connect: VecDeque<Result<u32, io::ErrorKind>>,
    next_calls: usize,
}

struct FakeEndpoint(Arc<Mutex<Script>>);

impl Endpoint for FakeEndpoint {
    type Instance = ();
    type Conn = u32;

    fn next(&mut self) -> io::Result<()> {
        let mut s = self.0.lock().unwrap();
        s.next_calls += 1;
        if s.next.pop_front().unwrap_or(false) {
            Err(io::Error::other("no resources"))
        } else {
            Ok(())
        }
    }

    fn connect(&mut self, (): ()) -> impl Future<Output = io::Result<u32>> + Send {
        let step = self.0.lock().unwrap().connect.pop_front();
        async move {
            match step {
                Some(Ok(id)) => Ok(id),
                Some(Err(kind)) => Err(io::Error::from(kind)),
                None => std::future::pending().await,
            }
        }
    }
}

/// The hooks' record: what was served (client, admitted?), the slots kept, the pauses, the notes and the virtual clock.
struct World {
    base: Instant,
    elapsed: Duration,
    served: Vec<(u32, bool)>,
    kept: Vec<Slot>,
    sleeps: Vec<Duration>,
    notes: Vec<String>,
}

struct FakeHooks(Mutex<World>);

impl FakeHooks {
    fn new() -> FakeHooks {
        FakeHooks(Mutex::new(World {
            base: Instant::now(),
            elapsed: Duration::ZERO,
            served: Vec::new(),
            kept: Vec::new(),
            sleeps: Vec::new(),
            notes: Vec::new(),
        }))
    }
}

impl Hooks<u32> for FakeHooks {
    fn serve(&self, conn: u32, admission: Admission) {
        let mut w = self.0.lock().unwrap();
        match admission {
            Admission::Admitted(slot) => {
                w.served.push((conn, true));
                w.kept.push(slot);
            }
            Admission::Busy => w.served.push((conn, false)),
        }
    }

    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send {
        let mut w = self.0.lock().unwrap();
        w.sleeps.push(d);
        w.elapsed += d;
        std::future::ready(())
    }

    fn now(&self) -> Instant {
        let w = self.0.lock().unwrap();
        w.base + w.elapsed
    }

    fn note(&self, line: String) {
        self.0.lock().unwrap().notes.push(line);
    }
}

/// Runs the loop until it waits for ever (the script is used up).
fn run(script: &Arc<Mutex<Script>>, slots: &Slots, hooks: &FakeHooks) {
    let mut endpoint = FakeEndpoint(script.clone());
    let mut future = pin!(accept_loop(&mut endpoint, slots, hooks));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(
        matches!(future.as_mut().poll(&mut cx), Poll::Pending),
        "the loop ended or never waited"
    );
}

fn script(next: &[bool], connect: Vec<Result<u32, io::ErrorKind>>) -> Arc<Mutex<Script>> {
    Arc::new(Mutex::new(Script {
        next: next.iter().copied().collect(),
        connect: connect.into(),
        next_calls: 0,
    }))
}

/// P1: a connect that fails drops that instance, and the next client is served.
#[test]
fn p1_a_connect_error_goes_on_and_the_next_client_is_served() {
    let s = script(
        &[],
        vec![Err(io::ErrorKind::Other), Err(io::ErrorKind::Other), Ok(7)],
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(w.served, vec![(7, true)]);
    assert_eq!(
        w.sleeps.len(),
        2,
        "each failed connect is followed by a pause"
    );
}

/// A client that was gone before the accept is not a failure: no pause, no note, the next client is served at once. Mutant: it is
/// treated like any connect error and the pauses appear.
#[test]
fn a_client_that_left_before_the_accept_costs_no_pause() {
    let s = script(
        &[],
        vec![
            Err(io::ErrorKind::BrokenPipe),
            Err(io::ErrorKind::ConnectionAborted),
            Err(io::ErrorKind::BrokenPipe),
            Ok(9),
        ],
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(w.served, vec![(9, true)]);
    assert!(
        w.sleeps.is_empty(),
        "paused for a client that had only left: {:?}",
        w.sleeps
    );
    assert!(w.notes.is_empty(), "{:?}", w.notes);
}

/// An endpoint that answers nothing but "gone" does not spin: after [`GONE_RUN_MAX`] in a row the pause starts. Mutant: no limit.
#[test]
fn an_endless_run_of_gone_clients_is_paced_after_a_run() {
    let s = script(
        &[],
        (0..40)
            .map(|_| Err(io::ErrorKind::BrokenPipe))
            .chain([Ok(1)])
            .collect(),
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        w.sleeps.len(),
        40 - GONE_RUN_MAX as usize,
        "the first {GONE_RUN_MAX} are free, the rest paused"
    );
    assert_eq!(w.sleeps[0], BACKOFF_START);
    assert_eq!(w.served, vec![(1, true)]);
}

/// The pause after failed connects stops at [`CONNECT_BACKOFF_MAX`], inside the app's 3 s retry window. Mutant: it grows to 5 s.
#[test]
fn the_pause_after_connect_errors_stops_at_one_second() {
    let s = script(
        &[],
        (0..10)
            .map(|_| Err(io::ErrorKind::Other))
            .chain([Ok(1)])
            .collect(),
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        &w.sleeps[..3],
        &[BACKOFF_START, BACKOFF_START * 2, BACKOFF_START * 4]
    );
    assert!(
        w.sleeps.iter().all(|d| *d <= CONNECT_BACKOFF_MAX),
        "{:?}",
        w.sleeps
    );
    assert_eq!(*w.sleeps.last().unwrap(), CONNECT_BACKOFF_MAX);
}

/// A served client ends a run of gone clients: after [`GONE_RUN_MAX`] of them and a client, the next gone clients are free again.
/// Mutant: `gone_run` is never reset, so every gone client after the first run costs a pause.
#[test]
fn a_served_client_resets_the_run_of_gone_clients() {
    let gone = || (0..GONE_RUN_MAX).map(|_| Err(io::ErrorKind::BrokenPipe));
    let s = script(
        &[],
        gone().chain([Ok(1)]).chain(gone()).chain([Ok(2)]).collect(),
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(w.served, vec![(1, true), (2, true)]);
    assert!(
        w.sleeps.is_empty(),
        "paused for gone clients after a served one: {:?}",
        w.sleeps
    );
}

/// A served client resets the connect pace: the pause after the next failed connect starts again at [`BACKOFF_START`]. Mutant: the
/// connect pace is never reset.
#[test]
fn a_served_client_resets_the_connect_pace() {
    let s = script(
        &[],
        vec![
            Err(io::ErrorKind::Other),
            Err(io::ErrorKind::Other),
            Ok(1),
            Err(io::ErrorKind::Other),
            Ok(2),
        ],
    );
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        w.sleeps,
        vec![BACKOFF_START, BACKOFF_START * 2, BACKOFF_START]
    );
}

/// P2: `next` failing 100 times is retried 100 times at the pace 250 ms doubling to 5 s, never faster.
#[test]
fn p2_a_failing_next_is_retried_at_a_bounded_pace() {
    let s = script(&[true; 100], vec![Ok(1)]);
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        s.lock().unwrap().next_calls,
        102,
        "100 failures, one success, then the instance for the next client"
    );
    assert_eq!(w.sleeps.len(), 100);
    assert_eq!(w.sleeps[0], BACKOFF_START);
    assert_eq!(w.sleeps[1], BACKOFF_START * 2);
    assert_eq!(w.sleeps[2], BACKOFF_START * 4);
    assert!(
        w.sleeps
            .iter()
            .all(|d| *d >= BACKOFF_START && *d <= BACKOFF_MAX)
    );
    assert!(
        w.sleeps[10..].iter().all(|d| *d == BACKOFF_MAX),
        "the pace stops at its maximum"
    );
    assert_eq!(
        w.served,
        vec![(1, true)],
        "the client after the failures is served"
    );
}

/// A served client resets the pace.
#[test]
fn a_served_client_resets_the_pace() {
    let s = script(&[true, true, false, true], vec![Ok(1), Ok(2)]);
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        w.sleeps,
        vec![BACKOFF_START, BACKOFF_START * 2, BACKOFF_START]
    );
}

/// P3: 100 failures and a recovery give the first line, at most one a minute, and the recovery line.
#[test]
fn p3_a_run_of_failures_is_noted_once_a_minute_and_on_recovery() {
    let s = script(&[true; 100], vec![Ok(1)]);
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    let w = hooks.0.lock().unwrap();
    let minutes = (w.elapsed.as_secs() / 60) as usize;
    assert!(
        minutes >= 5,
        "the run is long enough to cross minutes: {:?}",
        w.elapsed
    );
    assert!(
        w.notes.len() <= 1 + minutes + 1,
        "{} notes in {minutes} minutes: {:?}",
        w.notes.len(),
        w.notes
    );
    assert!(w.notes[0].contains("failed"), "{:?}", w.notes);
    assert!(
        w.notes
            .last()
            .is_some_and(|l| l.contains("works again after 100 failures")),
        "{:?}",
        w.notes
    );
    assert!(
        w.notes.iter().any(|l| l.contains("still failing")),
        "{:?}",
        w.notes
    );
}

/// No failure, no note.
#[test]
fn a_healthy_run_writes_no_note() {
    let s = script(&[], vec![Ok(1), Ok(2), Ok(3)]);
    let hooks = FakeHooks::new();
    run(&s, &Slots::new(32), &hooks);
    assert!(hooks.0.lock().unwrap().notes.is_empty());
}

/// P4: 33 clients that never leave: the 33rd is told Busy at once (the loop never waits for a slot), and after one ends the
/// next is served. The fake frees a slot only when the slot is dropped, never because a client "left".
#[test]
fn p4_the_33rd_client_is_busy_at_once_and_a_freed_slot_serves_the_next() {
    let s = script(&[], (1..=34).map(Ok).collect());
    let hooks = FakeHooks::new();
    let slots = Slots::new(32);
    // Run the first 33 only: script 33 clients, then wait.
    s.lock().unwrap().connect.truncate(33);
    run(&s, &slots, &hooks);
    {
        let w = hooks.0.lock().unwrap();
        assert_eq!(w.served.len(), 33, "the loop never waits for a slot");
        assert!(w.served[..32].iter().all(|(_, admitted)| *admitted));
        assert_eq!(w.served[32], (33, false), "the 33rd is busy");
        assert_eq!(slots.in_use(), 32);
    }
    hooks.0.lock().unwrap().kept.pop();
    assert_eq!(slots.in_use(), 31);
    s.lock().unwrap().connect.push_back(Ok(34));
    run(&s, &slots, &hooks);
    let w = hooks.0.lock().unwrap();
    assert_eq!(
        w.served[33],
        (34, true),
        "a freed slot serves the next client"
    );
}

/// What a [`Guarded`] test records: the order of the OS release and the slot's end.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<&'static str>>>);

struct Value(Log);
struct SlotMark(Log);

impl Release for Value {
    fn release(&mut self) {
        self.0.0.lock().unwrap().push("released");
    }
}
impl Drop for Value {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().push("value dropped");
    }
}
impl Drop for SlotMark {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().push("slot freed");
    }
}

fn guarded(log: &Log) -> Guarded<Value, SlotMark> {
    Guarded::new(Value(log.clone()), SlotMark(log.clone()))
}

const ORDER: [&str; 3] = ["released", "value dropped", "slot freed"];

/// P5, row 1: a normal end releases, drops the value, then frees the slot.
#[test]
fn p5_a_normal_return_releases_before_the_slot_is_free() {
    let log = Log::default();
    drop(guarded(&log));
    assert_eq!(*log.0.lock().unwrap(), ORDER);
}

/// P5, row 2: an error path.
#[test]
fn p5_an_error_return_releases_before_the_slot_is_free() {
    let log = Log::default();
    fn failing(log: &Log) -> Result<(), &'static str> {
        let _g = guarded(log);
        Err("the connection failed")
    }
    let result = failing(&log);
    assert!(result.is_err());
    assert_eq!(*log.0.lock().unwrap(), ORDER);
}

/// P5, row 3: a panic.
#[test]
fn p5_a_panic_releases_before_the_slot_is_free() {
    let log = Log::default();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _g = guarded(&log);
        panic!("a handler panicked");
    }));
    assert!(caught.is_err());
    assert_eq!(*log.0.lock().unwrap(), ORDER);
}

/// P5, row 4: a task cancelled while it waits (its future is dropped).
#[test]
fn p5_a_cancelled_task_releases_before_the_slot_is_free() {
    let log = Log::default();
    {
        let g = guarded(&log);
        let mut task = Box::pin(async move {
            let _held = g;
            std::future::pending::<()>().await;
        });
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(task.as_mut().poll(&mut cx), Poll::Pending));
        assert!(
            log.0.lock().unwrap().is_empty(),
            "nothing ends while the task waits"
        );
    }
    assert_eq!(*log.0.lock().unwrap(), ORDER);
}

/// `Slots` frees on drop and never goes below zero or above its cap.
#[test]
fn slots_count_what_is_held() {
    let slots = Slots::new(2);
    let a = slots.try_acquire().unwrap();
    let b = slots.try_acquire().unwrap();
    assert!(slots.try_acquire().is_none());
    drop(a);
    assert_eq!(slots.in_use(), 1);
    let c = slots.try_acquire().unwrap();
    assert_eq!(slots.in_use(), 2);
    drop((b, c));
    assert_eq!(slots.in_use(), 0);
}
