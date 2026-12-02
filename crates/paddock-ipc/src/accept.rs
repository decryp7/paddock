//! The accept loop of a service that makes one endpoint instance per client (Pitcrew's pipe and socket), as a pure core.
//!
//! Pipe-owner design, WP-2 (user decisions 201 and 210). The loop owns nothing of the OS: an [`Endpoint`] makes instances and
//! waits for clients, [`Hooks`] serve a connection, sleep, tell the time and take notes, and [`Slots`] count the connections
//! being served. Tests drive it with fakes on every OS (paused, virtual time); the Windows pipe and the Unix socket are two
//! small implementations of [`Endpoint`] in the service.
//!
//! The rules, each with a test:
//! - the loop has no error exit: a failed connect drops that instance and makes the next (at once when the client had only left,
//!   else after a pause of 250 ms doubling to 1 s), a failed `next` is retried at 250 ms doubling to 5 s (both reset by the next
//!   client), and it ends only when its task is cancelled;
//! - a client is never made to wait for a slot: with every slot taken it is handed over as [`Admission::Busy`] at once, to be
//!   told why and closed;
//! - failures are noted once at first, then at most once a minute with a count, and once on recovery ([`Notes`]);
//! - an end of a connection releases the OS side before the slot ([`Guarded`]): on return, error, panic and cancel alike.
//!
//! The order "connect, admit, serve, next" is free of the old gap: the pipe name is held by [`PipeName`](crate::endpoint) for
//! the life of the service, so an instance may be made after the client is handed over.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The first pause after a failure.
pub const BACKOFF_START: Duration = Duration::from_millis(250);
/// The longest pause after repeated failures of `next` (nothing can connect meanwhile, so it is a resource problem).
pub const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// The longest pause after a failed connect: below the 3 s in which the app retries a busy pipe, so a local loop that opens and
/// closes the endpoint cannot make the app give up (go-winio retries at once, Go's net/http sleeps 5 ms doubling to 1 s).
pub const CONNECT_BACKOFF_MAX: Duration = Duration::from_secs(1);
/// How many clients that were gone before the accept (`BrokenPipe`, `ConnectionAborted`) in a row the loop takes without a pause: a
/// client that left is not a failure, but an endpoint that answers nothing else must not spin.
pub const GONE_RUN_MAX: u32 = 16;
/// The least time between two notes of an unbroken run of failures.
pub const NOTE_EVERY: Duration = Duration::from_secs(60);

/// What the loop needs of an endpoint.
pub trait Endpoint {
    /// A made instance that waits for a client.
    type Instance: Send;
    /// A connected client, owned by the task that serves it.
    type Conn: Send + 'static;

    /// Makes the next instance. On Unix there is nothing to make.
    ///
    /// # Errors
    /// The OS refused (out of resources, access).
    fn next(&mut self) -> io::Result<Self::Instance>;

    /// Waits until a client is connected to `instance`. An instance that fails is dropped by the callee.
    ///
    /// # Errors
    /// The connect failed (most often a client that opened and closed first).
    fn connect(
        &mut self,
        instance: Self::Instance,
    ) -> impl Future<Output = io::Result<Self::Conn>> + Send;
}

/// What the loop is told about a client: it has a slot, or every slot is taken.
#[derive(Debug)]
pub enum Admission {
    /// Served; the slot is held until the value is dropped.
    Admitted(Slot),
    /// No slot: the client is told it is busy and closed at once.
    Busy,
}

/// What the loop needs of its surroundings.
pub trait Hooks<C> {
    /// Takes a connected client. Must not wait: it hands the client to a task.
    fn serve(&self, conn: C, admission: Admission);
    /// Waits for `d`.
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send;
    /// The time, for the pace of the notes.
    fn now(&self) -> Instant;
    /// A line for the service log.
    fn note(&self, line: String);
}

/// The number of connections being served, capped. Never waits: no slot is `None`. Clones share the count.
#[derive(Clone, Debug)]
pub struct Slots(Arc<SlotsInner>);

#[derive(Debug)]
struct SlotsInner {
    max: usize,
    used: AtomicUsize,
}

impl Slots {
    /// At most `max` connections at once.
    pub fn new(max: usize) -> Slots {
        Slots(Arc::new(SlotsInner {
            max,
            used: AtomicUsize::new(0),
        }))
    }

    /// A slot, or `None` when all `max` are taken.
    pub fn try_acquire(&self) -> Option<Slot> {
        let mut used = self.0.used.load(Ordering::Acquire);
        loop {
            if used >= self.0.max {
                return None;
            }
            match self.0.used.compare_exchange_weak(
                used,
                used + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Slot(self.0.clone())),
                Err(now) => used = now,
            }
        }
    }

    /// Connections being served now.
    pub fn in_use(&self) -> usize {
        self.0.used.load(Ordering::Acquire)
    }
}

/// One slot of [`Slots`]; dropping it frees the slot.
#[derive(Debug)]
pub struct Slot(Arc<SlotsInner>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The pause after repeated failures: [`BACKOFF_START`], doubling to a maximum ([`BACKOFF_MAX`] by default); a success resets it.
#[derive(Debug)]
pub struct Backoff {
    max: Duration,
    current: Option<Duration>,
}

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff::with_max(BACKOFF_MAX)
    }
}

impl Backoff {
    /// A pause that doubles from [`BACKOFF_START`] up to `max`.
    pub fn with_max(max: Duration) -> Backoff {
        Backoff { max, current: None }
    }

    /// The pause for the next failure.
    pub fn failed(&mut self) -> Duration {
        let next = self
            .current
            .map_or(BACKOFF_START, |d| (d * 2).min(self.max));
        self.current = Some(next);
        next
    }

    /// A client was served: the next failure starts again at [`BACKOFF_START`].
    pub fn succeeded(&mut self) {
        self.current = None;
    }
}

/// Whether a failed connect only says the client left before the accept (`ERROR_NO_DATA` is `BrokenPipe`, `ECONNABORTED` is
/// `ConnectionAborted`): the instance is replaced and nothing is exhausted.
fn client_gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionAborted
    )
}

/// The log lines of a run of failures: the first at once, then at most one per [`NOTE_EVERY`] with the count, and one on recovery.
#[derive(Debug, Default)]
pub struct Notes {
    episode: u64,
    unreported: u64,
    last: Option<Instant>,
}

impl Notes {
    /// A failure of `what` at `now`; the line to write, if one is due.
    pub fn failure(&mut self, now: Instant, what: &str, error: &io::Error) -> Option<String> {
        self.episode += 1;
        self.unreported += 1;
        let due = match self.last {
            None => true,
            Some(t) => now.saturating_duration_since(t) >= NOTE_EVERY,
        };
        if !due {
            return None;
        }
        let first = self.last.is_none();
        let count = std::mem::take(&mut self.unreported);
        self.last = Some(now);
        Some(if first {
            format!(
                "{what} failed: {error}; the service goes on and tries again after a short pause"
            )
        } else {
            format!(
                "{what} is still failing: {count} more failures in the last minute, the last: {error}"
            )
        })
    }

    /// A client was served after failures: the line to write, if there were any.
    pub fn recovered(&mut self) -> Option<String> {
        if self.episode == 0 {
            return None;
        }
        let line = format!("the endpoint works again after {} failures", self.episode);
        *self = Notes::default();
        Some(line)
    }
}

/// Accepts clients on `endpoint` for ever: connect, admit (never wait), serve, make the next instance. It has no error exit and
/// ends only when the task that runs it is cancelled.
pub async fn accept_loop<E, H>(endpoint: &mut E, slots: &Slots, hooks: &H) -> !
where
    E: Endpoint,
    H: Hooks<E::Conn>,
{
    let mut backoff = Backoff::default();
    let mut connect_backoff = Backoff::with_max(CONNECT_BACKOFF_MAX);
    let mut gone_run = 0u32;
    let mut notes = Notes::default();
    loop {
        let instance = match endpoint.next() {
            Ok(i) => i,
            Err(e) => {
                if let Some(line) =
                    notes.failure(hooks.now(), "making the next endpoint instance", &e)
                {
                    hooks.note(line);
                }
                hooks.sleep(backoff.failed()).await;
                continue;
            }
        };
        match endpoint.connect(instance).await {
            Ok(conn) => {
                backoff.succeeded();
                connect_backoff.succeeded();
                gone_run = 0;
                if let Some(line) = notes.recovered() {
                    hooks.note(line);
                }
                let admission = slots
                    .try_acquire()
                    .map_or(Admission::Busy, Admission::Admitted);
                hooks.serve(conn, admission);
            }
            // A client that left before the accept: take the next one at once (a run of them is paced below).
            Err(e) if client_gone(&e) && gone_run < GONE_RUN_MAX => gone_run += 1,
            Err(e) => {
                if let Some(line) = notes.failure(hooks.now(), "a client connection", &e) {
                    hooks.note(line);
                }
                hooks.sleep(connect_backoff.failed()).await;
            }
        }
    }
}

/// What a [`Guarded`] value gives back to the OS before its slot is freed: a pipe is disconnected, so a client that keeps its own
/// handle cannot keep the instance alive.
pub trait Release {
    /// Ends the connection. Called once, from `Drop`.
    fn release(&mut self);
}

/// An OS connection and its slot, ended in one order on every path: [`Release::release`], then the value is dropped, then the
/// slot is freed. A return, an error, a panic and a cancelled task all drop it.
#[derive(Debug)]
pub struct Guarded<T: Release, P> {
    value: T,
    // Declared after `value`: fields drop in declaration order, so the slot is freed after the value.
    slot: P,
}

impl<T: Release, P> Guarded<T, P> {
    /// Takes the value and its slot.
    pub fn new(value: T, slot: P) -> Guarded<T, P> {
        Guarded { value, slot }
    }

    /// The value.
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.value
    }

    /// The value, shared.
    pub fn get(&self) -> &T {
        &self.value
    }

    /// The slot, to be replaced early (a connection that is only going to be refused gives its slot back before it lingers).
    pub fn slot_mut(&mut self) -> &mut P {
        &mut self.slot
    }
}

impl<T: Release, P> Drop for Guarded<T, P> {
    fn drop(&mut self) {
        self.value.release();
    }
}

#[cfg(test)]
mod tests;
