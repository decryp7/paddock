//! The loopback transport: newline-delimited JSON over a TCP connection to 127.0.0.1, after a handshake line carrying the
//! client's key (ADR 0007 rule 1). Only loopback peers are served; no remote listener exists.
//!
//! ```text
//! client -> {"key":"pmk_..."}\n        server -> {"ok":true,"client":"Pitwall"}\n
//!                                        or {"ok":false,"code":"key"|"handshake"|"busy","error":"..."}\n and close
//! then the same lines as stdio.
//! ```
//!
//! A client says "the key was refused" only for `code` `key`; `handshake` means the key line did not arrive in a usable form
//! and `busy` that every place is taken.

use crate::keys::KeyVerifier;
use crate::lines::{Line, read_line, serve_lines};
use crate::server::{Server, Session};
const fn at_most(shipped: std::time::Duration) -> std::time::Duration {
    shipped
}
use paddock_ipc::endlog::{self, ConnId, DrainOutcome, End, EndCode, Phase, ReasonOutcome};
use serde_json::{Value, json};
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Longest handshake line.
const HANDSHAKE_MAX: usize = 512;
/// A client that does not send its key within this is dropped.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How many refused connections are drained (what the client sent read and dropped before the socket closes) at once, busy
/// and key refusals together. Not tied to the number of places: a client that reconnects at once after a refusal is refused
/// again before the drain of its previous connection has run on a loaded machine, and with no drain place left its key line
/// is left unread, which resets the connection (CI run 7761). A drain is a thread in a read for at most
/// [`REFUSAL_DRAIN_TIME`] (ADR 0072 §7). Beyond this bound a refusal waits for a place to be given back ([`DrainPool`]); only
/// when none comes within [`REFUSAL_DRAIN_TIME`] is the connection closed undrained, and its drain line says `poolFull`
/// (`stopped` when the listener stops meanwhile).
const DRAIN_PLACES: usize = 16;
/// How long one blocking read waits before the connection looks at the stop flag again. Shutting a socket down wakes a
/// blocked read on Linux and macOS, but not on Windows, where only the system's own connection timeout (about two minutes)
/// would end it; so reads are cut into slices and [`Serving::stop`] is noticed within one.
const STOP_SLICE: Duration = Duration::from_millis(100);
/// The most a refused client's input is read and dropped before its socket closes (ADR 0072 §7, "drain after a refusal").
/// A key line is under 1 KiB; a client that keeps writing beyond this is cut off (and may then see a reset).
const REFUSAL_DRAIN_BYTES: usize = 64 << 10;
/// How long a refusal's drain waits for the client's end once its key line was read (ADR 0072 §7).
const REFUSAL_DRAIN_TIME: Duration = Duration::from_secs(2);
/// How long [`Serving::stop`] waits for the accept thread and every connection's thread together (ADR 0076 D4: a group's
/// stop bound, 2 s); a thread still running then is reported as overrun and left to end on its own.
const STOP_BOUND: Duration = Duration::from_secs(2);
/// The longest the accept thread's poll waits without an event: the backstop that lets it see the stop flag even if the
/// stop's wake-up never reaches it (ADR 0076: every owned thread ends within a bound).
const ACCEPT_BACKSTOP: Duration = Duration::from_secs(1);

/// The read half of a connection: reads in [`STOP_SLICE`]s, ends (as end of input) once the server stops, and fails with
/// `TimedOut` when its deadline (the handshake's) has passed. A read that a signal interrupted is read again. On Linux a
/// read on a socket with a receive timeout fails with EINTR when a signal handler runs on its thread, even under SA_RESTART
/// (signal(7)); macOS restarts it under SA_RESTART. Passing EINTR on ended connections and turned right keys down in the
/// Linux field case of 2026-11-07; which signal reached the connection's thread there is still to be confirmed.
struct Watched {
    stream: TcpStream,
    stop: Arc<AtomicBool>,
    deadline: Option<Instant>,
    /// The receive timeout set on the socket now: [`STOP_SLICE`], or less when the deadline is nearer.
    slice: Duration,
    /// How many reads a signal interrupted (and were read again), for the connection's log line. Shared so a test can wait
    /// until a signal has landed inside a read.
    interrupted: Arc<AtomicU64>,
    /// How many read slices ended without data, for the connection's log line: a silent client costs one per
    /// [`STOP_SLICE`], so a count far above that says the socket does not block (a busy loop).
    empty_slices: u64,
}

impl Watched {
    fn new(stream: TcpStream, stop: Arc<AtomicBool>) -> io::Result<Watched> {
        stream.set_read_timeout(Some(STOP_SLICE))?;
        Ok(Watched {
            stream,
            stop,
            deadline: None,
            slice: STOP_SLICE,
            interrupted: Arc::default(),
            empty_slices: 0,
        })
    }
}

/// Why a connection's read half could not be set up.
#[derive(Debug)]
enum Setup {
    /// The socket was cloned but would not take its read timeout: the client has already left (macOS answers `EINVAL` once the
    /// connection was reset), so there is nothing to serve or drain.
    Gone(io::Error),
    /// The socket could not be cloned (no descriptor left): a failure of this side.
    Failed(io::Error),
}

/// The read half of `stream`, watched for `stop`. Built BEFORE a refusal is written: the client may leave the moment it has
/// read it, and a socket the client already reset cannot take a timeout any more.
fn read_half(stream: &TcpStream, stop: Arc<AtomicBool>) -> Result<Watched, Setup> {
    let cloned = stream.try_clone().map_err(Setup::Failed)?;
    Watched::new(cloned, stop).map_err(Setup::Gone)
}

impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return Ok(0);
            }
            // The deadline is checked before every read, an interrupted one included, and a slice never runs past it: a
            // storm of signals cannot stretch it.
            let slice = match self.deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    left.min(STOP_SLICE)
                }
                None => STOP_SLICE,
            };
            if slice != self.slice {
                self.stream.set_read_timeout(Some(slice))?;
                self.slice = slice;
            }
            let read = self.stream.read(buf);
            if read
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::Interrupted)
            {
                self.interrupted.fetch_add(1, Ordering::SeqCst);
                continue;
            }
            // A slice that ended without data is `WouldBlock` on Unix and `TimedOut` on Windows.
            let slice_ended = read.as_ref().is_err_and(|e| {
                let kind = e.kind();
                kind == io::ErrorKind::WouldBlock || kind == io::ErrorKind::TimedOut
            });
            if slice_ended {
                self.empty_slices += 1;
            } else {
                return read;
            }
        }
    }
}

/// The live connections, for [`Serving::stop`]. Each connection's thread owns the only strong handle to its socket, so
/// ending the thread closes the connection: it never depends on `shutdown`, which fails (ENOTCONN on macOS) once the
/// client has half-closed. Finished threads are pruned on the next accept.
type Conns = Arc<Mutex<Vec<Member>>>;

/// A thread of the listener (the accept, a connection or a drain), the socket it serves, and the latch it sets when its
/// work has ended, so a stop waits for it with a bound (ADR 0076).
struct Member {
    role: String,
    stream: Weak<TcpStream>,
    handle: JoinHandle<()>,
    ended: Arc<Latch>,
}

/// How a member ended within a stop's bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ended,
    Panicked,
    Overran,
}

impl Member {
    /// Starts `work` on its own thread as the member `role`, serving `stream`.
    fn spawn(
        role: String,
        stream: Weak<TcpStream>,
        work: impl FnOnce() + Send + 'static,
    ) -> Member {
        let ended = Arc::new(Latch::default());
        let set = SetOnDrop(ended.clone());
        let handle = std::thread::spawn(move || {
            // Set when the work returns or unwinds.
            let _set = set;
            work();
        });
        Member {
            role,
            stream,
            handle,
            ended,
        }
    }

    /// Waits until the member's work has ended, at most until `until`; a member still running then is left to end on its
    /// own (its handle dropped) and reported as overrun.
    fn end_within(self, until: Instant) -> Outcome {
        if !self.ended.wait_until(until) {
            return Outcome::Overran;
        }
        // The work has returned: the join waits only for the thread's own exit.
        match self.handle.join() {
            Ok(()) => Outcome::Ended,
            // conformance: dropped-error — a panic: the hook logged it, and `Panicked` says that it was one
            Err(_) => Outcome::Panicked,
        }
    }
}

/// Starts `work` as a member of `list` (see [`Member::spawn`]).
fn spawn_member(
    list: &mut Vec<Member>,
    role: String,
    stream: Weak<TcpStream>,
    work: impl FnOnce() + Send + 'static,
) {
    list.push(Member::spawn(role, stream, work));
}

/// Set once, when a member's work has ended; waited for with a deadline.
#[derive(Default)]
struct Latch {
    set: Mutex<bool>,
    changed: std::sync::Condvar,
}

impl Latch {
    fn set(&self) {
        *self
            .set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Whether the latch was set by `until`.
    fn wait_until(&self, until: Instant) -> bool {
        let mut set = self
            .set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*set {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            set = self
                .changed
                .wait_timeout(set, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// Sets its latch when dropped, also during an unwind.
struct SetOnDrop(Arc<Latch>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.set();
    }
}

/// One of the `max_connections` places, held by a connection's thread and given back when it is dropped, which the thread
/// does before it ends the connection: a client that has seen its connection end can connect again at once. (Counting
/// finished threads instead freed the place only some time after the client saw the end, so a prompt reconnect was
/// refused with "too many".)
struct Place(Arc<AtomicUsize>);

impl Place {
    /// Takes a place if fewer than `max` are taken.
    fn take(taken: &Arc<AtomicUsize>, max: usize) -> Option<Place> {
        taken
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < max).then_some(n + 1)
            })
            // conformance: dropped-error — the only error is that every place is taken, and `None` says that.
            .ok()
            .map(|_| Place(taken.clone()))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The pool of [`DRAIN_PLACES`] refusal drains. A refusal that finds every place taken waits for one to be given back
/// instead of closing its connection undrained: a drain whose thread has not run yet holds its place although its client
/// has already left, and on a loaded runner the next refusals came before those threads ran, so closing at once reset
/// connections with their key line unread (CI run 10915, Windows, os error 10053; run 7761, macOS, before the pool).
#[derive(Default)]
struct DrainPool {
    /// How many drains hold a place now.
    taken: Mutex<usize>,
    /// Notified each time a place is given back.
    freed: std::sync::Condvar,
}

/// A place of the [`DrainPool`], given back (and a waiting refusal woken) when it is dropped.
struct DrainPlace(Arc<DrainPool>);

/// Why a refusal got no drain place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoPlace {
    /// Every place stayed taken for the whole wait.
    Full,
    /// The listener stopped.
    Stopped,
}

impl NoPlace {
    /// The drain's end for the log: a refused connection closed undrained.
    fn drain_end(self) -> DrainEnd {
        match self {
            NoPlace::Full => DrainEnd::PoolFull,
            NoPlace::Stopped => DrainEnd::Stopped,
        }
    }
}

impl DrainPool {
    /// Takes a place, waiting for one to be given back for at most `wait` and only while `stop` is unset. The wait looks at
    /// `stop` before each try and at least once a [`STOP_SLICE`], so a stop is not held up by it.
    fn take_within(
        pool: &Arc<DrainPool>,
        wait: Duration,
        stop: &AtomicBool,
    ) -> Result<DrainPlace, NoPlace> {
        let until = Instant::now() + wait;
        let mut taken = pool
            .taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(NoPlace::Stopped);
            }
            if *taken < DRAIN_PLACES {
                *taken += 1;
                return Ok(DrainPlace(pool.clone()));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(NoPlace::Full);
            }
            taken = pool
                .freed
                .wait_timeout(taken, left.min(STOP_SLICE))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for DrainPlace {
    fn drop(&mut self) {
        *self
            .0
            .taken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        self.0.freed.notify_all();
    }
}

/// The bounds of one listener (ADR 0072 §7, ADR 0076 D4) and its pool of [`DRAIN_PLACES`] refusal drains. Tests shorten
/// or lengthen the times.
struct Bounds {
    /// The refusal drains that run now.
    drains: Arc<DrainPool>,
    /// How long a client has to send its key line ([`HANDSHAKE_TIMEOUT`] when serving).
    handshake: Duration,
    /// How long a refusal's drain waits for the client's end ([`REFUSAL_DRAIN_TIME`] when serving).
    drain_time: Duration,
    /// How long a refusal waits for a drain place when every one is taken ([`REFUSAL_DRAIN_TIME`] when serving: a drain
    /// that runs gives its place back within its drain time, so only drains that have not run for that long leave a
    /// refused connection undrained).
    drain_place_wait: Duration,
    /// How long a stop waits for the listener's threads ([`STOP_BOUND`] when serving).
    stop: Duration,
    /// The test-only act gate ([`ActGate`]; none when serving).
    #[cfg(any(test, feature = "test-support"))]
    act_gate: Option<ActGate>,
}

/// A test-only act gate (ADR 0122 §4, rule 99): called on the accept thread with each accepted connection before the listener
/// reads it or refuses it, so an endings rig can hold the listener until the client's bytes are queued and measure them
/// (`paddock_ipc::testing::endings::QueueGate`). It must return; the listener goes on when it does.
#[cfg(any(test, feature = "test-support"))]
pub type ActGate = Arc<dyn Fn(&TcpStream) + Send + Sync>;

impl Bounds {
    fn serving() -> Bounds {
        Bounds {
            drains: Arc::default(),
            handshake: at_most(HANDSHAKE_TIMEOUT),
            drain_time: REFUSAL_DRAIN_TIME,
            drain_place_wait: REFUSAL_DRAIN_TIME,
            stop: STOP_BOUND,
            #[cfg(any(test, feature = "test-support"))]
            act_gate: None,
        }
    }
}

/// A running loopback server. Dropping it (or [`Serving::stop`]) closes the listener and every connection and joins every thread.
pub struct Serving {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    /// Wakes the accept thread's poll for the stop.
    waker: Arc<mio::Waker>,
    /// How long the stop waits for the threads.
    stop_bound: Duration,
    accept: Option<Member>,
    conns: Conns,
}

impl Serving {
    /// Where it listens.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops serving and waits for every thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        // Runs once: `stop` and then `Drop` both come here.
        let Some(accept) = self.accept.take() else {
            return;
        };
        let began = Instant::now();
        let until = began + self.stop_bound;
        self.stop.store(true, Ordering::SeqCst);
        // The accept waits on a poll, woken here by its own event, never by a connection to the listener (CI stress on
        // 2026-11-10: with no port left that connection failed and `stop` waited for ever); its backstop timeout ends the
        // wait even without the wake-up.
        if !accept.handle.is_finished()
            && let Err(e) = self.waker.wake()
        {
            log::warn!(
                "paddock_mcp: the loopback listener could not be woken to stop: {e} ({:?}); it sees the stop within {} ms",
                e.kind(),
                ACCEPT_BACKSTOP.as_millis()
            );
        }
        let (mut ended, mut panicked, mut overran) = (0, Vec::new(), Vec::new());
        let mut tally = |role: String, outcome| match outcome {
            Outcome::Ended => ended += 1,
            Outcome::Panicked => panicked.push(role),
            Outcome::Overran => overran.push(role),
        };
        // The accept thread ends first, so the list taken below holds every connection it started; one it accepts while
        // the stop runs is closed instead of served (`Accepting::serve`).
        let role = accept.role.clone();
        tally(role, accept.end_within(until));
        let members = std::mem::take(
            &mut *self
                .conns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for member in members {
            // Wakes a blocked read on Linux and macOS; elsewhere the read notices `stop` within a slice. A connection whose
            // thread has already ended has no socket left to shut down.
            if let Some(stream) = member.stream.upgrade() {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a client that left first has shut it already; a thread that does not end is counted below"
                )]
                let _ = stream.shutdown(Shutdown::Both);
            }
            let role = member.role.clone();
            tally(role, member.end_within(until));
        }
        let line = format!(
            "paddock_mcp: the loopback listener on port {} stopped in {} ms (bound {} ms): {ended} thread(s) ended, {} panicked, {} overran",
            self.addr.port(),
            began.elapsed().as_millis(),
            self.stop_bound.as_millis(),
            panicked.len(),
            overran.len()
        );
        if panicked.is_empty() && overran.is_empty() {
            log::info!("{line}");
        } else {
            log::warn!(
                "{line} ({}); a thread that overran ends on its own once its read or call returns",
                panicked
                    .iter()
                    .map(|r| format!("{r} panicked"))
                    .chain(overran.iter().map(|r| format!("{r} overran")))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Why a connection was turned down, as the refusal line's `code`: a client says "refused the key" only for [`Refusal::Key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// The key is missing, wrong or revoked.
    Key,
    /// The key line never arrived in a usable form (the connection ended, it was too long, it timed out or could not be read).
    Handshake,
    /// Every place is taken.
    Busy,
}

impl Refusal {
    fn code(self) -> &'static str {
        match self {
            Refusal::Key => "key",
            Refusal::Handshake => "handshake",
            Refusal::Busy => "busy",
        }
    }
}

/// A handshake that failed: the refusal the client was sent, why it ended (the end line's code), whether the refusal line was
/// written, and the cause for the log (never the key).
#[derive(Debug)]
struct Refused {
    end: EndCode,
    sent: ReasonOutcome,
    cause: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.cause)
    }
}

/// Writes the refusal line in one write: written piece by piece (as `writeln!` of a JSON value does), a close in between left
/// the client a cut-off line.
fn refuse(stream: &mut impl Write, refusal: Refusal, why: &str) -> ReasonOutcome {
    let line = format!(
        "{}\n",
        json!({"ok": false, "code": refusal.code(), "error": why})
    );
    ReasonOutcome::of_write(stream.write_all(line.as_bytes()).is_ok())
}

/// How a refused connection's drain ended (ADR 0072 §2 step 5), in the ADR's words for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainEnd {
    /// The client ended its side: everything it sent was read, so the close cannot reset.
    Eof,
    /// [`REFUSAL_DRAIN_BYTES`] were read and the client was still writing.
    BytesCap,
    /// The drain's time ran out with the client still connected.
    TimeCap,
    /// The listener stopped.
    Stopped,
    /// A read failed with this kind (a reset by the client, or any other error of the socket).
    Failed(io::ErrorKind),
    /// Every place of the drain pool was taken, so the connection closed without reading what the client sent.
    PoolFull,
}

impl DrainEnd {
    fn word(self) -> String {
        match self {
            DrainEnd::Eof => "eof".into(),
            DrainEnd::BytesCap => "bytesCap".into(),
            DrainEnd::TimeCap => "timeCap".into(),
            DrainEnd::Stopped => "stopped".into(),
            DrainEnd::Failed(kind) => format!("failed ({kind:?})"),
            DrainEnd::PoolFull => "poolFull".into(),
        }
    }
}

/// Reads and drops a refused client's input, its buffered part included, until the client's end, [`REFUSAL_DRAIN_BYTES`],
/// `until` or a stop. Closing a socket with received bytes unread resets the connection, and the reset can overtake or
/// discard the refusal (or, being one unacknowledged segment, never reach the client, which then waits for an end that never
/// comes); so a refused connection is half-closed, drained, and only then closed. Returns the bytes read and how it ended.
fn drain(reader: &mut BufReader<Watched>, until: Instant) -> (usize, DrainEnd) {
    reader.get_mut().deadline = Some(until);
    let mut buf = [0u8; 8192];
    let mut read = 0;
    loop {
        let room = REFUSAL_DRAIN_BYTES - read;
        if room == 0 {
            return (read, DrainEnd::BytesCap);
        }
        let take = room.min(buf.len());
        match reader.read(&mut buf[..take]) {
            Ok(0) if reader.get_ref().stop.load(Ordering::SeqCst) => {
                return (read, DrainEnd::Stopped);
            }
            Ok(0) => return (read, DrainEnd::Eof),
            Ok(n) => read += n,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return (read, DrainEnd::TimeCap),
            Err(e) => return (read, DrainEnd::Failed(e.kind())),
        }
    }
}

/// The end code of a failed read: a client that went away is `closed`, anything else is this side's.
fn end_of_read_error(kind: io::ErrorKind) -> EndCode {
    match kind {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::UnexpectedEof => EndCode::Closed,
        _ => EndCode::Internal,
    }
}

/// The drain outcome in the end line's words ([`DrainEnd::word`] keeps the kind of a failed read for the drain line).
fn drain_outcome(end: DrainEnd) -> DrainOutcome {
    match end {
        DrainEnd::Eof => DrainOutcome::Eof,
        DrainEnd::BytesCap => DrainOutcome::ByteCap,
        DrainEnd::TimeCap => DrainOutcome::TimeCap,
        DrainEnd::Stopped => DrainOutcome::Stopped,
        DrainEnd::Failed(_) => DrainOutcome::Failed,
        DrainEnd::PoolFull => DrainOutcome::PoolFull,
    }
}

/// What a refused connection's end line needs besides its drain: the id, the code and whether the refusal was written.
#[derive(Clone, Copy)]
struct Refusing {
    id: u64,
    accepted: Instant,
    code: EndCode,
    sent: ReasonOutcome,
}

/// The connection's end line (ADR 0072 §6, WP-7; ER-27), through paddock-ipc's one implementation.
#[allow(clippy::too_many_arguments)]
fn log_end(
    id: u64,
    accepted: Instant,
    code: EndCode,
    phase: Phase,
    reason: ReasonOutcome,
    drain: DrainOutcome,
    bytes: usize,
    detail: &str,
) {
    endlog::log_end(&End {
        reason,
        drain,
        bytes,
        open_ms: accepted.elapsed().as_millis(),
        detail,
        ..End::new(ConnId::Accept(id), "an MCP client", phase, code)
    });
}

/// Logs how a refused connection's drain ended and how long after the accept (ADR 0072 §6; ER-27: a client that saw a reset
/// is explained by the app's log), then the connection's end line.
fn log_drain(r: Refusing, (read, end): (usize, DrainEnd)) {
    let id = r.id;
    let line = format!(
        "paddock_mcp: connection a{id} drained {read} byte(s) after its refusal: drain {} after {} ms",
        end.word(),
        r.accepted.elapsed().as_millis()
    );
    match end {
        DrainEnd::Eof => log::info!("{line}"),
        DrainEnd::PoolFull => log::warn!(
            "{line}; all {DRAIN_PLACES} drains are busy and none was given back within the wait for a place, so it closed without reading what the client sent (the client may see a reset)"
        ),
        _ => log::warn!("{line}; the client may see a reset"),
    }
    log_end(
        id,
        r.accepted,
        r.code,
        Phase::Hello,
        r.sent,
        drain_outcome(end),
        read,
        "refused",
    );
}

/// Reads the key line, waiting at most `timeout` ([`HANDSHAKE_TIMEOUT`] when serving), and answers it. `Err` holds the cause
/// for the log (never the key).
fn handshake(
    stream: &mut impl Write,
    reader: &mut BufReader<Watched>,
    keys: &dyn KeyVerifier,
    timeout: Duration,
) -> Result<String, Refused> {
    const SEND: &str = "send {\"key\": \"...\"} as the first line";
    reader.get_mut().deadline = Some(Instant::now() + timeout);
    let (why, cause, end) = match read_line(reader, HANDSHAKE_MAX) {
        Ok(Line::Text(t)) => {
            let key = serde_json::from_str::<Value>(&t)
                // conformance: dropped-error — the refusal below says that the first line holds no key.
                .ok()
                .and_then(|v| v.get("key").and_then(Value::as_str).map(str::to_string));
            let Some(client) = key.as_deref().and_then(|k| keys.verify(k)) else {
                let sent = refuse(
                    stream,
                    Refusal::Key,
                    "the key is missing, wrong or revoked; issue a new one in the app's MCP settings",
                );
                return Err(Refused {
                    end: EndCode::Auth,
                    sent,
                    cause: if key.is_some() {
                        "the key is wrong or revoked".into()
                    } else {
                        "the first line holds no key".into()
                    },
                });
            };
            reader.get_mut().deadline = None;
            // One write, as the refusal (`refuse`).
            paddock_env::warned(
                "paddock_mcp: a client was not told that its key is right",
                stream.write_all(format!("{}\n", json!({"ok": true, "client": client})).as_bytes()),
            );
            return Ok(client);
        }
        Ok(Line::Eof) if reader.get_ref().stop.load(Ordering::SeqCst) => (
            "the app is stopping AI access".to_string(),
            "the listener stopped before the key line".to_string(),
            EndCode::Stopping,
        ),
        Ok(Line::Eof) => (
            format!("the connection ended before the key line; {SEND}"),
            "the client sent no key line before closing its side".to_string(),
            EndCode::Closed,
        ),
        Ok(Line::TooLong) => (
            format!("the first line is longer than {HANDSHAKE_MAX} bytes; {SEND}"),
            format!("the first line was longer than {HANDSHAKE_MAX} bytes"),
            EndCode::Protocol,
        ),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => (
            format!("no key line within {} s; {SEND}", timeout.as_secs()),
            format!("no key line within {} s", timeout.as_secs()),
            EndCode::Timeout,
        ),
        Err(e) => (
            "the app could not read the key line; try again".to_string(),
            format!("reading the key line failed: {e} ({:?})", e.kind()),
            end_of_read_error(e.kind()),
        ),
    };
    let sent = refuse(stream, Refusal::Handshake, &why);
    Err(Refused { end, sent, cause })
}

/// Serves one accepted connection: the handshake, then the lines, and one log line for how it ended (ER-27: a client that saw
/// nothing must be explainable from the app's log alone). The log names the client by its key's label, never the key.
///
/// A refused connection gives its place back, half-closes and is drained on this thread under a place of the drain pool
/// (`drains`); with none left it closes at once. A paired one gives its place back when it ends; the caller then closes it.
fn serve_connection(
    id: u64,
    server: &Server,
    stream: &TcpStream,
    keys: &dyn KeyVerifier,
    stop: Arc<AtomicBool>,
    place: Place,
    bounds: &Bounds,
) {
    let began = Instant::now();
    let read_half = match read_half(stream, stop.clone()) {
        Ok(r) => r,
        Err(setup) => {
            let (code, detail, e) = match setup {
                Setup::Gone(e) => (EndCode::Closed, "the client left before it was served", e),
                Setup::Failed(e) => (EndCode::Internal, "could not be served", e),
            };
            log::warn!(
                "paddock_mcp: connection a{id} could not be served: {e} ({:?}); {detail}",
                e.kind()
            );
            log_end(
                id,
                began,
                code,
                Phase::Hello,
                ReasonOutcome::Unsent,
                DrainOutcome::None,
                0,
                detail,
            );
            return;
        }
    };
    let mut reader = BufReader::new(read_half);
    let mut writer: &TcpStream = stream;
    let client = match handshake(&mut writer, &mut reader, keys, bounds.handshake) {
        Ok(client) => client,
        Err(Refused {
            end, sent, cause, ..
        }) => {
            log::warn!(
                "paddock_mcp: connection a{id} refused after {} ms: {cause}; {} read(s) interrupted by a signal and read again; {} empty read slice(s)",
                began.elapsed().as_millis(),
                reader.get_ref().interrupted.load(Ordering::SeqCst),
                reader.get_ref().empty_slices
            );
            let refusing = Refusing {
                id,
                accepted: began,
                code: end,
                sent,
            };
            // The place goes back before the client can see the end; the drain holds a drain place instead, waiting for one
            // when every one is taken (`DrainPool`).
            drop(place);
            let draining = DrainPool::take_within(
                &bounds.drains,
                bounds.drain_place_wait,
                &reader.get_ref().stop,
            );
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a client that left first has shut it already; nobody is left to see the end"
            )]
            let _ = stream.shutdown(Shutdown::Write);
            match draining {
                Ok(draining) => {
                    log_drain(
                        refusing,
                        drain(&mut reader, Instant::now() + bounds.drain_time),
                    );
                    drop(draining);
                }
                Err(none) => log_drain(refusing, (0, none.drain_end())),
            }
            return;
        }
    };
    log::info!("paddock_mcp: connection a{id} paired with client {client}");
    let ended = serve_lines(server, &Session::new(&client), &mut reader, &mut writer);
    // Given back before the caller closes the connection: a client that has seen its end can connect again at once.
    drop(place);
    let interrupted = reader.get_ref().interrupted.load(Ordering::SeqCst);
    let ms = began.elapsed().as_millis();
    // No closing notification is written today, so the reason never reaches the client (`reason=unsent`).
    let (code, detail) = match &ended {
        Ok(()) if stop.load(Ordering::SeqCst) => {
            (EndCode::Stopping, "the listener stopped".to_string())
        }
        Ok(()) => (EndCode::Closed, "the client closed its side".to_string()),
        Err(e) => (end_of_read_error(e.kind()), format!("{:?}", e.kind())),
    };
    log_end(
        id,
        began,
        code,
        Phase::Open,
        ReasonOutcome::Unsent,
        DrainOutcome::None,
        0,
        &detail,
    );
    match ended {
        Ok(()) => log::info!(
            "paddock_mcp: connection a{id} ({client}) ended after {ms} ms: {}; {interrupted} read(s) interrupted by a signal and read again",
            if stop.load(Ordering::SeqCst) {
                "the listener stopped"
            } else {
                "the client closed its side"
            }
        ),
        Err(e) => log::warn!(
            "paddock_mcp: connection a{id} ({client}) failed after {ms} ms: {e} ({:?}); {interrupted} read(s) interrupted by a signal and read again",
            e.kind()
        ),
    }
}

/// Drains a connection refused before its key line was read (busy): its key line and anything after it are read and
/// dropped under the refusal drain's bounds ([`REFUSAL_DRAIN_TIME`] in all, ADR 0072 §7; the [`drain`] byte cap).
fn drain_unread(refusing: Refusing, read_half: Result<Watched, Setup>, bounds: &Bounds) {
    match read_half {
        Ok(read_half) => log_drain(
            refusing,
            drain(
                &mut BufReader::new(read_half),
                Instant::now() + bounds.drain_time,
            ),
        ),
        // The client read its refusal and left before the drain was set up: its end is the end of the drain, as `eof`.
        Err(Setup::Gone(e)) => {
            log::info!(
                "paddock_mcp: connection a{} had already left when its drain was set up: {e} ({:?}); nothing to drain",
                refusing.id,
                e.kind()
            );
            log_drain(refusing, (0, DrainEnd::Eof));
        }
        Err(Setup::Failed(e)) => {
            log::warn!(
                "paddock_mcp: connection a{} could not be drained after its refusal: {e} ({:?}); the client may see a reset",
                refusing.id,
                e.kind()
            );
            log_end(
                refusing.id,
                refusing.accepted,
                refusing.code,
                Phase::Hello,
                refusing.sent,
                DrainOutcome::Failed,
                0,
                "the refused connection could not be drained",
            );
        }
    }
}

/// Refuses any address that is not loopback: there is no remote MCP listener.
fn check_loopback(addr: &SocketAddr) -> io::Result<()> {
    if addr.ip().is_loopback() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the MCP listener must be bound to 127.0.0.1 (local only)",
        ))
    }
}

/// Serves `server` on `listener`, which must be bound to a loopback address. At most `max_connections` clients at once.
pub fn serve_loopback(
    server: Arc<Server>,
    keys: Arc<dyn KeyVerifier>,
    listener: TcpListener,
    max_connections: usize,
) -> io::Result<Serving> {
    serve_with(server, keys, listener, max_connections, Bounds::serving())
}

/// [`serve_loopback`] whose accept thread calls `gate` with each accepted connection before it reads or refuses it. Test only
/// (rule 99; ADR 0122 §4): a shipped build has no gate.
#[cfg(any(test, feature = "test-support"))]
pub fn serve_loopback_with_act_gate(
    server: Arc<Server>,
    keys: Arc<dyn KeyVerifier>,
    listener: TcpListener,
    max_connections: usize,
    gate: ActGate,
) -> io::Result<Serving> {
    let bounds = Bounds {
        act_gate: Some(gate),
        ..Bounds::serving()
    };
    serve_with(server, keys, listener, max_connections, bounds)
}

/// [`serve_loopback`] with the bounds given (tests shorten or lengthen them).
fn serve_with(
    server: Arc<Server>,
    keys: Arc<dyn KeyVerifier>,
    listener: TcpListener,
    max_connections: usize,
    bounds: Bounds,
) -> io::Result<Serving> {
    let addr = listener.local_addr()?;
    check_loopback(&addr)?;
    // The accept waits on a poll that `stop` wakes with its own event: it never depends on a connection to the listener,
    // which cannot be made when the system has no port left (every ephemeral port in TIME_WAIT) and would otherwise leave
    // the accept, and `stop` with it, waiting for ever.
    listener.set_nonblocking(true)?;
    let mut listener = mio::net::TcpListener::from_std(listener);
    let mut poll = mio::Poll::new()?;
    poll.registry()
        .register(&mut listener, LISTENER, mio::Interest::READABLE)?;
    let waker = Arc::new(mio::Waker::new(poll.registry(), WAKE)?);
    let stop = Arc::new(AtomicBool::new(false));
    let conns: Conns = Arc::default();
    let accepting = Accepting {
        server,
        keys,
        max_connections,
        stop: stop.clone(),
        conns: conns.clone(),
        taken: Arc::new(AtomicUsize::new(0)),
        stop_bound: bounds.stop,
        bounds: Arc::new(bounds),
    };
    let stop_bound = accepting.stop_bound;
    let accept = Member::spawn("the accept thread".into(), Weak::new(), move || {
        accepting.run(&mut poll, &listener)
    });
    Ok(Serving {
        addr,
        stop,
        waker,
        stop_bound,
        accept: Some(accept),
        conns,
    })
}

/// What the accept loop does after an accept failed (not `WouldBlock`, which ends a round).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcceptFailure {
    /// Accept the next client at once.
    Again,
    /// Wait a slice and try again: the failure is the listener's or the system's (out of descriptors or memory).
    Pause,
}

/// EPROTO on Linux: accept(2) reports a protocol error of the pending connection, the client's (Rust names it no kind).
#[cfg(target_os = "linux")]
const EPROTO: i32 = 71;

/// Classifies a failed accept: a signal, or a client that gave up while it waited in the backlog (`ConnectionAborted`, and
/// EPROTO on Linux, accept(2); `ConnectionReset` on Windows, WSAECONNRESET), is not the listener's, so the next client is
/// accepted at once.
fn accept_failure(e: &io::Error) -> AcceptFailure {
    #[cfg(target_os = "linux")]
    if e.raw_os_error() == Some(EPROTO) {
        return AcceptFailure::Again;
    }
    match e.kind() {
        io::ErrorKind::Interrupted
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset => AcceptFailure::Again,
        _ => AcceptFailure::Pause,
    }
}

/// Logs a failed accept (not `WouldBlock`) and says what the accept loop does next.
fn on_accept_error(e: &io::Error) -> AcceptFailure {
    let next = accept_failure(e);
    match next {
        AcceptFailure::Again if e.kind() == io::ErrorKind::Interrupted => {}
        AcceptFailure::Again => log::debug!(
            "paddock_mcp: a client gave up before its connection was accepted: {e} ({:?})",
            e.kind()
        ),
        AcceptFailure::Pause => log::warn!(
            "paddock_mcp: accepting a connection failed: {e} ({:?}); trying again in {} ms",
            e.kind(),
            STOP_SLICE.as_millis()
        ),
    }
    next
}

/// The poll token of the listener.
const LISTENER: mio::Token = mio::Token(0);
/// The poll token of [`Serving::stop`]'s wake-up.
const WAKE: mio::Token = mio::Token(1);

/// The accept thread's state: what every accepted connection is served with.
struct Accepting {
    server: Arc<Server>,
    keys: Arc<dyn KeyVerifier>,
    max_connections: usize,
    stop: Arc<AtomicBool>,
    conns: Conns,
    taken: Arc<AtomicUsize>,
    stop_bound: Duration,
    bounds: Arc<Bounds>,
}

impl Accepting {
    /// Accepts until the stop. The listener is non-blocking: each wake-up of the poll (a client in the backlog, the stop, the
    /// retry after a failed accept, or the backstop timeout) accepts until the backlog is empty.
    fn run(&self, poll: &mut mio::Poll, listener: &mio::net::TcpListener) {
        let mut events = mio::Events::with_capacity(8);
        let mut retry = None;
        loop {
            if let Err(e) = poll.poll(&mut events, Some(retry.unwrap_or(ACCEPT_BACKSTOP))) {
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                log::error!(
                    "paddock_mcp: the loopback listener stopped accepting: waiting for clients failed: {e} ({:?}); turn AI access off and on again",
                    e.kind()
                );
                return;
            }
            retry = None;
            loop {
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                match listener.accept() {
                    Ok((stream, peer)) => {
                        // mio accepts in non-blocking mode; the connection's reads and writes block (in slices).
                        let stream = TcpStream::from(stream);
                        match stream.set_nonblocking(false) {
                            Ok(()) => self.serve(stream, peer),
                            Err(e) => {
                                log::warn!(
                                    "paddock_mcp: an accepted connection could not be served: {e} ({:?}); it is closed",
                                    e.kind()
                                );
                                let id = endlog::next_accept_number();
                                log_end(
                                    id,
                                    Instant::now(),
                                    EndCode::Internal,
                                    Phase::Hello,
                                    ReasonOutcome::Unsent,
                                    DrainOutcome::None,
                                    0,
                                    "could not be switched to blocking reads",
                                );
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        if on_accept_error(&e) == AcceptFailure::Pause {
                            // No new readiness event would come for the client still in the backlog: try again after a
                            // slice instead of spinning.
                            retry = Some(STOP_SLICE);
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Serves one accepted connection on its own thread: paired or refused with `key`/`handshake` by
    /// [`serve_connection`], or refused `busy` here and drained.
    fn serve(&self, mut stream: TcpStream, peer: SocketAddr) {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(gate) = &self.bounds.act_gate {
            gate(&stream);
        }
        let accepted = Instant::now();
        let id = endlog::next_accept_number();
        if !peer.ip().is_loopback() {
            log_end(
                id,
                accepted,
                EndCode::Auth,
                Phase::Hello,
                ReasonOutcome::Unsent,
                DrainOutcome::None,
                0,
                "not a loopback client",
            );
            return;
        }
        let mut list = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Checked under the lock the stop takes the list with: a connection accepted while the listener stops gets no thread
        // the stop would not wait for; it is closed here.
        if self.stop.load(Ordering::SeqCst) {
            log::info!(
                "paddock_mcp: a connection from port {} closed: the listener is stopping",
                peer.port()
            );
            log_end(
                id,
                accepted,
                EndCode::Stopping,
                Phase::Hello,
                ReasonOutcome::Unsent,
                DrainOutcome::None,
                0,
                "the listener is stopping",
            );
            return;
        }
        let (done, live): (Vec<_>, Vec<_>) = std::mem::take(&mut *list)
            .into_iter()
            .partition(|m| m.handle.is_finished());
        *list = live;
        for m in done {
            paddock_env::warned(
                "paddock_mcp: a connection ended badly",
                m.handle.join().map_err(|_| "its thread panicked"),
            );
        }
        // conformance: dropped-error — port 0 in the line says that it is not known
        let peer = stream.peer_addr().map_or(0, |p| p.port());
        let max_connections = self.max_connections;
        let Some(place) = Place::take(&self.taken, max_connections) else {
            log::warn!(
                "paddock_mcp: connection a{id} from port {peer} refused: all {max_connections} places are taken"
            );
            // Before the refusal is written: the client may leave the moment it has read it (see `read_half`).
            let watched = read_half(&stream, self.stop.clone());
            let sent = refuse(
                &mut stream,
                Refusal::Busy,
                "too many MCP clients are connected",
            );
            let refusing = Refusing {
                id,
                accepted,
                code: EndCode::Busy,
                sent,
            };
            // The client sees the refusal and then the end at once, but the socket is closed only once the client's input is
            // drained: a socket closed with unread data is reset, and the reset can reach the client before the refusal
            // (2026-11-07). The drain has its own thread, at most [`DRAIN_PLACES`] at a time; with every place taken the
            // accept waits for one (`DrainPool`), so drains that have not run yet slow the next accept instead of resetting
            // this client. The stop's lock is not needed by a drain, so holding the list here cannot keep a place from
            // coming back, and the wait sees the stop within a slice.
            let drain = DrainPool::take_within(
                &self.bounds.drains,
                self.bounds.drain_place_wait,
                &self.stop,
            );
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a client that left first has shut it already; nobody is left to see the end"
            )]
            let _ = stream.shutdown(Shutdown::Write);
            match drain {
                Ok(draining) => {
                    let stream = Arc::new(stream);
                    let kept = Arc::downgrade(&stream);
                    let bounds = self.bounds.clone();
                    spawn_member(
                        &mut list,
                        format!("the drain of connection a{id}"),
                        kept,
                        move || {
                            drain_unread(refusing, watched, &bounds);
                            drop(draining);
                            drop(stream);
                        },
                    );
                }
                Err(none) => log_drain(refusing, (0, none.drain_end())),
            }
            return;
        };
        log::info!("paddock_mcp: connection a{id} from port {peer} accepted");
        let stream = Arc::new(stream);
        let kept = Arc::downgrade(&stream);
        let (server, keys, stop, bounds) = (
            self.server.clone(),
            self.keys.clone(),
            self.stop.clone(),
            self.bounds.clone(),
        );
        spawn_member(&mut list, format!("connection a{id}"), kept, move || {
            // Gives the place back before the client can see the end of its connection; then the last handle (the read half
            // is already closed) is closed here, which ends it.
            serve_connection(id, &server, &stream, keys.as_ref(), stop, place, &bounds);
            drop(stream);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_answer_is_waited_for_in_a_test() {
        assert_eq!(Bounds::serving().handshake, paddock_testkit::HANG_GUARD);
    }

    /// A connected pair on loopback: (the server's end, the client's end).
    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (l.accept().unwrap().0, client)
    }

    #[test]
    fn a_watched_read_ends_once_the_server_stops_and_fails_after_its_deadline() {
        let (server_end, mut client) = pair();
        let stop = Arc::new(AtomicBool::new(false));
        let mut w = Watched::new(server_end, stop.clone()).unwrap();
        let mut buf = [0u8; 8];
        // Data is read as usual.
        client.write_all(b"hi").unwrap();
        assert_eq!(w.read(&mut buf).unwrap(), 2);
        // Empty slices go on until the deadline (here within the second slice), then the read fails.
        w.deadline = Some(Instant::now() + STOP_SLICE + STOP_SLICE / 2);
        assert_eq!(
            w.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        // Once the server stops, the read ends as end of input although the client is still connected.
        w.deadline = None;
        stop.store(true, Ordering::SeqCst);
        assert_eq!(w.read(&mut buf).unwrap(), 0);
    }

    /// Signal tests share SIGUSR2 and its handler, so they take turns.
    #[cfg(unix)]
    static SIGNAL_TESTS: Mutex<()> = Mutex::new(());

    /// A SIGUSR2 handler with `flags`, put back to the one before when dropped.
    #[cfg(unix)]
    struct Handler {
        before: libc::sigaction,
    }

    #[cfg(unix)]
    static HANDLED: AtomicUsize = AtomicUsize::new(0);

    #[cfg(unix)]
    extern "C" fn on_signal(_: libc::c_int) {
        HANDLED.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(unix)]
    impl Handler {
        fn install(flags: libc::c_int) -> Handler {
            // SAFETY: a handler that only touches an atomic, for a signal nothing else in this test binary uses; the
            // previous action is kept and put back on drop.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
                action.sa_flags = flags;
                libc::sigemptyset(&mut action.sa_mask);
                let mut before: libc::sigaction = std::mem::zeroed();
                assert_eq!(libc::sigaction(libc::SIGUSR2, &action, &mut before), 0);
                Handler { before }
            }
        }
    }

    #[cfg(unix)]
    impl Drop for Handler {
        fn drop(&mut self) {
            // SAFETY: puts back the action read in `install`.
            unsafe { libc::sigaction(libc::SIGUSR2, &self.before, std::ptr::null_mut()) };
        }
    }

    /// Sends SIGUSR2 to `thread` until `done` holds, each once the previous one was handled (conditions, not times). The bound
    /// is only a hang guard.
    #[cfg(unix)]
    fn signal_until(thread: libc::pthread_t, done: impl Fn() -> bool) {
        let base = HANDLED.load(Ordering::SeqCst);
        for n in 1..=10_000_000 {
            if done() {
                return;
            }
            // SAFETY: the caller's thread is not joined yet, so its handle is valid.
            unsafe { libc::pthread_kill(thread, libc::SIGUSR2) };
            while HANDLED.load(Ordering::SeqCst) < base + n && !done() {
                std::thread::yield_now();
            }
        }
    }

    /// A read slice with a handler of `flags` running on the reading thread: the signal is not the end of the input, and the
    /// key line sent afterwards is read.
    #[cfg(unix)]
    fn a_signal_during_a_read_slice_is_survived(flags: libc::c_int) {
        use std::os::unix::thread::JoinHandleExt;
        let _turn = SIGNAL_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _handler = Handler::install(flags);
        let (server_end, mut client) = pair();
        let w = Watched::new(server_end, Arc::new(AtomicBool::new(false))).unwrap();
        let interrupted = w.interrupted.clone();
        let reader = std::thread::spawn(move || {
            let mut r = BufReader::new(w);
            read_line(&mut r, HANDSHAKE_MAX).map_err(|e| e.kind())
        });
        signal_until(reader.as_pthread_t(), || {
            reader.is_finished() || interrupted.load(Ordering::SeqCst) > 0
        });
        client.write_all(b"{\"key\":\"pmk_x\"}\n").unwrap();
        let line = reader.join().unwrap();
        assert!(
            interrupted.load(Ordering::SeqCst) > 0,
            "precondition (ER-33): no signal landed inside a read, so this run did not test the case"
        );
        assert_eq!(
            line,
            Ok(Line::Text("{\"key\":\"pmk_x\"}".into())),
            "a signal during a read is not the end of the input"
        );
    }

    /// The mechanism of the Linux field case of 2026-11-07: a signal handled while a connection's thread waits in a read
    /// slice made the read fail with `Interrupted`, which the handshake took for "no key line" and the serving loop for the
    /// end of the connection. Without SA_RESTART every Unix interrupts the read.
    #[cfg(unix)]
    #[test]
    fn a_signal_that_lands_during_a_read_slice_is_not_the_end_of_the_input() {
        a_signal_during_a_read_slice_is_survived(0);
    }

    /// A storm of signals does not stretch the handshake's deadline: an interrupted read checks it too, so a client that
    /// sends nothing is timed out on time however often the reading thread is interrupted (review of 31f2bb60b, P2).
    #[cfg(unix)]
    #[test]
    fn a_storm_of_signals_does_not_stretch_the_handshake_deadline() {
        use std::os::unix::thread::JoinHandleExt;
        let _turn = SIGNAL_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _handler = Handler::install(0);
        let (server_end, _client) = pair();
        let stop = Arc::new(AtomicBool::new(false));
        let mut w = Watched::new(server_end, stop.clone()).unwrap();
        // clock: expires — a peer that never sends: the read's own deadline (3 slices) is the subject, signals must not stretch it
        w.deadline = Some(Instant::now() + STOP_SLICE * 3);
        let reader = std::thread::spawn(move || {
            let mut r = BufReader::new(w);
            read_line(&mut r, HANDSHAKE_MAX).map_err(|e| e.kind())
        });
        // The storm goes on until the read ends, or (only a hang guard) far past the deadline.
        let guard = Instant::now() + paddock_testkit::HANG_GUARD;
        signal_until(reader.as_pthread_t(), || {
            reader.is_finished() || Instant::now() > guard
        });
        let ended_by_itself = reader.is_finished();
        stop.store(true, Ordering::SeqCst);
        let line = reader.join().unwrap();
        assert!(
            ended_by_itself,
            "the read went on past its deadline while signals came"
        );
        assert_eq!(line, Err(io::ErrorKind::TimedOut));
    }

    /// Linux interrupts a read with a receive timeout even under SA_RESTART (signal(7)), which most handlers use.
    #[cfg(target_os = "linux")]
    #[test]
    fn under_sa_restart_linux_still_interrupts_a_read_slice_and_it_is_survived() {
        a_signal_during_a_read_slice_is_survived(libc::SA_RESTART);
    }

    /// Field case C: a handshake whose key line could not be read was refused with "send {\"key\": ...} as the first line",
    /// and the bridge reported that as a refused key. A refusal says whether it was the key.
    #[test]
    fn a_handshake_tells_a_lost_key_line_from_a_wrong_key() {
        let keys = crate::keys::KeyStore::new();
        keys.issue("host", 1).unwrap();
        let refusal = |client_sends: &[u8]| -> Value {
            let (server_end, mut client) = pair();
            client.write_all(client_sends).unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let mut reader =
                BufReader::new(Watched::new(server_end, Arc::new(AtomicBool::new(false))).unwrap());
            let mut out = Vec::new();
            assert!(handshake(&mut out, &mut reader, &keys, paddock_testkit::HANG_GUARD).is_err());
            serde_json::from_slice(&out).unwrap()
        };
        let lost = refusal(b"");
        assert_eq!(lost["ok"], false);
        assert_eq!(lost["code"], "handshake", "{lost}");
        assert!(
            lost["error"]
                .as_str()
                .unwrap()
                .contains("ended before the key line"),
            "{lost}"
        );
        let long = refusal(&[b'x'; HANDSHAKE_MAX + 1]);
        assert_eq!(long["code"], "handshake", "{long}");
        assert!(
            long["error"].as_str().unwrap().contains("longer than"),
            "{long}"
        );
        let wrong = refusal(b"{\"key\":\"pmk_wrong\"}\n");
        assert_eq!(wrong["code"], "key", "{wrong}");
        let no_key = refusal(b"{\"hello\":1}\n");
        assert_eq!(no_key["code"], "key", "{no_key}");
        // A listener that is stopping says so instead of asking for a key.
        let (server_end, _client) = pair();
        let mut reader =
            BufReader::new(Watched::new(server_end, Arc::new(AtomicBool::new(true))).unwrap());
        let mut out = Vec::new();
        assert!(
            handshake(&mut out, &mut reader, &keys, paddock_testkit::HANG_GUARD)
                .unwrap_err()
                .cause
                .contains("listener stopped")
        );
        let stopping: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(stopping["code"], "handshake", "{stopping}");
        assert!(
            stopping["error"].as_str().unwrap().contains("stopping"),
            "{stopping}"
        );
    }

    #[test]
    fn only_loopback_addresses_are_accepted() {
        for ok in ["127.0.0.1:1", "[::1]:1", "127.5.5.5:9"] {
            assert!(check_loopback(&ok.parse().unwrap()).is_ok(), "{ok}");
        }
        for bad in ["0.0.0.0:1", "192.168.1.5:1", "[::]:1", "8.8.8.8:53"] {
            assert!(
                check_loopback(&bad.parse().unwrap())
                    .unwrap_err()
                    .to_string()
                    .contains("local only"),
                "{bad}"
            );
        }
    }

    use crate::test_log::{LOGGED, install as capture_logs, wait_for_line};

    /// Waits for the line about connection `id` that holds `text`.
    fn wait_logged(id: u64, text: &str) -> String {
        let prefix = format!("paddock_mcp: connection a{id} ");
        wait_for_line(
            |l| l.starts_with(&prefix) && l.contains(text),
            paddock_testkit::HANG_GUARD,
        )
        .unwrap_or_else(|| panic!("no line for connection a{id} with {text:?}"))
    }

    /// The id the listener gave the connection whose client end is `client`, from its "accepted" or "refused" line (logged
    /// before the client can read anything).
    fn id_by_port(client: &TcpStream) -> u64 {
        let needle = format!(" from port {} ", client.local_addr().unwrap().port());
        let line = wait_for_line(|l| l.contains(&needle), paddock_testkit::HANG_GUARD).unwrap();
        line["paddock_mcp: connection a".len()..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    /// A key-refused or busy client's view: everything until the end, which must be one whole refusal line with `code`.
    fn read_refusal_then_end(s: &mut TcpStream, code: &str) {
        s.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        let mut received = Vec::new();
        let end = s.read_to_end(&mut received);
        let text = String::from_utf8_lossy(&received);
        assert!(
            end.is_ok(),
            "the end after the refusal, not {end:?} after {text:?}"
        );
        assert!(
            text.ends_with('\n')
                && text.lines().count() == 1
                && text.contains(&format!("\"code\":\"{code}\"")),
            "one whole {code} refusal: {text:?}"
        );
    }

    /// The serving bounds with this handshake and drain time.
    fn bounds(handshake: Duration, drain_time: Duration) -> Bounds {
        Bounds {
            handshake,
            drain_time,
            ..Bounds::serving()
        }
    }

    /// A busy client that read its refusal and left (reset) before the drain was set up is not a failed drain: the end line says
    /// `drain=eof` (bug of the WP-7 review: `drain=failed` on 3 of 20 runs of the ending test on macOS).
    #[test]
    fn a_busy_client_that_left_before_the_drain_was_set_up_ends_as_eof_not_failed() {
        capture_logs();
        let id = endlog::next_accept_number();
        let refusing = Refusing {
            id,
            accepted: Instant::now(),
            code: EndCode::Busy,
            sent: ReasonOutcome::Sent,
        };
        let gone = io::Error::from(io::ErrorKind::InvalidInput);
        drain_unread(refusing, Err(Setup::Gone(gone)), &Bounds::serving());
        let needle = format!("connection ended id=a{id} ");
        let line = wait_for_line(|l| l.contains(&needle), paddock_testkit::HANG_GUARD)
            .expect("an end line");
        assert!(
            line.contains("code=busy") && line.contains("reason=sent"),
            "{line}"
        );
        assert!(line.contains("drain=eof"), "{line}");
        // A failure of this side (no descriptor for the clone) stays a failed drain.
        let id = endlog::next_accept_number();
        let refusing = Refusing { id, ..refusing };
        let none = io::Error::from(io::ErrorKind::OutOfMemory);
        drain_unread(refusing, Err(Setup::Failed(none)), &Bounds::serving());
        let needle = format!("connection ended id=a{id} ");
        let line = wait_for_line(|l| l.contains(&needle), paddock_testkit::HANG_GUARD)
            .expect("an end line");
        assert!(line.contains("drain=failed"), "{line}");
    }

    /// The cause, measured: on macOS a socket the client has reset takes no read timeout any more, so the read half set up
    /// after the refusal was written fails (ER-28: the failing step is `set_read_timeout`, not the clone).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_refuses_a_read_timeout_on_a_reset_socket() {
        let (server_end, client) = pair();
        reset_on_close(&client);
        drop(client);
        let stop = Arc::new(AtomicBool::new(false));
        paddock_testkit::wait_until_within(
            "the reset to reach the socket",
            paddock_testkit::HANG_GUARD,
            || matches!(read_half(&server_end, stop.clone()), Err(Setup::Gone(_))),
        );
    }

    /// A listener whose one place is held by a paired client, so the next client is refused `busy`.
    fn busy_listener(bounds: Bounds) -> (Serving, TcpStream) {
        let keys = Arc::new(crate::keys::KeyStore::new());
        let (_, key) = keys.issue("holder", 1).unwrap();
        let serving = serve_with(
            test_server(),
            keys,
            TcpListener::bind("127.0.0.1:0").unwrap(),
            1,
            bounds,
        )
        .unwrap();
        let mut holder = TcpStream::connect(serving.addr()).unwrap();
        holder
            .write_all(format!("{}\n", json!({"key": key})).as_bytes())
            .unwrap();
        let mut ok = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(holder.try_clone().unwrap()), &mut ok)
            .unwrap();
        assert!(ok.contains("\"ok\":true"), "{ok}");
        (serving, holder)
    }

    /// The captured line about connection `id` that holds `text`, if any.
    fn logged(id: u64, text: &str) -> Option<String> {
        let prefix = format!("paddock_mcp: connection a{id} ");
        LOGGED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|l| l.starts_with(&prefix) && l.contains(text))
            .cloned()
    }

    /// The id the listener gave the connection whose client end is `client` (from its "accepted" line).
    fn id_of(client: &TcpStream) -> u64 {
        let port = client.local_addr().unwrap().port();
        let needle = format!(" from port {port} accepted");
        let lines = LOGGED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let line = lines
            .iter()
            .find(|l| l.ends_with(&needle))
            .unwrap_or_else(|| panic!("no accepted line for port {port}"));
        line["paddock_mcp: connection a".len()..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    fn test_server() -> Arc<Server> {
        Arc::new(Server::new(
            "demo",
            "1",
            Arc::new(paddock_jobs::FakeClock::at_wall_ms(5)),
            Arc::new(crate::audit::AuditLog::new(10)),
            Arc::new(paddock_log::Redactor::new()),
        ))
    }

    /// A client that sends `first` and reads every line until the listener ends the connection.
    fn talk_until_the_end(addr: SocketAddr, first: &str) -> (TcpStream, Vec<String>) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(format!("{first}\n").as_bytes()).unwrap();
        s.shutdown(Shutdown::Write).unwrap();
        let lines = std::io::BufRead::lines(BufReader::new(s.try_clone().unwrap()))
            .map_while(Result::ok)
            .collect();
        (s, lines)
    }

    /// Stopping wakes the accept with one connection to the listener's own address, and only while the listener is still
    /// open. `stop` used to run the shutdown a second time from `Drop`, whose wake connection went to the closed port: on
    /// Windows a refused loopback connect is retried for about 2 s (every listener stop took 2 s there, CI run 7810), and a
    /// process that had meanwhile taken the port got a stranger's connection.
    #[test]
    fn a_stopped_listener_never_connects_to_its_old_port_again() {
        let serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        let addr = serving.addr();
        let mut serving = serving;
        serving.shutdown();
        // Whoever binds the freed port next (here the test) must not be reached by this listener's stop.
        let next_owner =
            TcpListener::bind(addr).expect("the stopped listener's port is free again");
        next_owner.set_nonblocking(true).unwrap();
        drop(serving);
        let reached = next_owner.accept();
        assert!(
            matches!(&reached, Err(e) if e.kind() == io::ErrorKind::WouldBlock),
            "the stop of a stopped listener connected to its old port: {reached:?}"
        );
    }

    /// An accept thread that has already ended (here: it saw the stop flag on a connection, as after a panic or an error it
    /// would have ended too) holds no listener, so the stop must not make its wake connection: it would go to a closed port,
    /// about 2 s on Windows, or to whoever took the port since.
    #[test]
    fn a_listener_whose_accept_already_ended_is_stopped_without_a_connection() {
        let mut serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        let addr = serving.addr();
        // The accept thread ends by itself: it sees the stop at its next wake-up. (A connection used to wake it here; the accept
        // now checks the stop before it accepts, so that connection was left in the closing listener's backlog and could be
        // reset while it connected.)
        serving.stop.store(true, Ordering::SeqCst);
        serving.waker.wake().unwrap();
        paddock_testkit::wait_until("the accept thread ended by itself", || {
            serving
                .accept
                .as_ref()
                .is_some_and(|m| m.handle.is_finished())
        });
        let next_owner =
            TcpListener::bind(addr).expect("the ended accept thread's port is free again");
        next_owner.set_nonblocking(true).unwrap();
        serving.shutdown();
        let reached = next_owner.accept();
        assert!(
            matches!(&reached, Err(e) if e.kind() == io::ErrorKind::WouldBlock),
            "the stop connected to a port its listener no longer holds: {reached:?}"
        );
    }

    #[test]
    fn every_connection_leaves_a_log_line_that_says_how_it_ended() {
        capture_logs();
        let keys = Arc::new(crate::keys::KeyStore::new());
        let (_, closer) = keys.issue("log-test closer", 1).unwrap();
        let (_, stays) = keys.issue("log-test stays", 1).unwrap();
        let serving = serve_loopback(
            test_server(),
            keys,
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        // A wrong key: refused, and the log says it was the key (never the key itself).
        let (wrong, replies) = talk_until_the_end(serving.addr(), r#"{"key":"pmk_wrong"}"#);
        assert!(replies[0].contains("\"code\":\"key\""), "{replies:?}");
        let line = logged(id_of(&wrong), "refused after").unwrap();
        assert!(line.contains("the key is wrong or revoked"), "{line}");
        assert!(!line.contains("pmk_"), "no key material in the log: {line}");
        // A client that closes its side after pairing.
        let (closed, replies) =
            talk_until_the_end(serving.addr(), &json!({"key": closer}).to_string());
        assert!(replies[0].contains("\"ok\":true"), "{replies:?}");
        let id = id_of(&closed);
        assert!(logged(id, "paired with client log-test closer").is_some());
        let line = logged(id, "(log-test closer) ended after").unwrap();
        assert!(line.contains("the client closed its side"), "{line}");
        assert!(line.contains("0 read(s) interrupted"), "{line}");
        // A client still connected when the listener stops.
        let mut open = TcpStream::connect(serving.addr()).unwrap();
        open.write_all(format!("{}\n", json!({"key": stays})).as_bytes())
            .unwrap();
        let mut ok = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(open.try_clone().unwrap()), &mut ok)
            .unwrap();
        assert!(ok.contains("\"ok\":true"), "{ok}");
        let id = id_of(&open);
        serving.stop();
        let line = logged(id, "(log-test stays) ended after").unwrap();
        assert!(line.contains("the listener stopped"), "{line}");
    }

    /// Makes closing `s` reset the connection (SO_LINGER 0), as a client that crashes does.
    #[cfg(unix)]
    fn reset_on_close(s: &TcpStream) {
        use std::os::fd::AsRawFd;
        let linger = libc::linger {
            l_onoff: 1,
            l_linger: 0,
        };
        // SAFETY: a valid socket and a correctly sized option value.
        let r = unsafe {
            libc::setsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_LINGER,
                (&raw const linger).cast::<libc::c_void>(),
                libc::socklen_t::try_from(std::mem::size_of::<libc::linger>()).unwrap(),
            )
        };
        assert_eq!(r, 0, "SO_LINGER");
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_reset_by_its_client_is_logged_as_failed_with_the_cause() {
        capture_logs();
        let keys = Arc::new(crate::keys::KeyStore::new());
        let (_, key) = keys.issue("log-test reset", 1).unwrap();
        let serving = serve_loopback(
            test_server(),
            keys,
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        let mut s = TcpStream::connect(serving.addr()).unwrap();
        s.write_all(format!("{}\n", json!({"key": key})).as_bytes())
            .unwrap();
        let mut ok = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(s.try_clone().unwrap()), &mut ok).unwrap();
        assert!(ok.contains("\"ok\":true"), "{ok}");
        let id = id_of(&s);
        reset_on_close(&s);
        drop(s);
        // Waits for the condition (the connection's line), not a time; stopping first could end the read before the reset
        // arrives.
        let line = wait_logged(id, "(log-test reset) ");
        serving.stop();
        assert!(line.contains("failed after"), "{line}");
        assert!(line.contains("ConnectionReset"), "{line}");
    }

    #[cfg(unix)]
    #[test]
    fn a_key_line_that_cannot_be_read_is_refused_as_a_handshake_problem() {
        let keys = crate::keys::KeyStore::new();
        let (server_end, client) = pair();
        // Set up the read side first: a socket that was already reset may refuse its options (macOS: EINVAL).
        let mut reader =
            BufReader::new(Watched::new(server_end, Arc::new(AtomicBool::new(false))).unwrap());
        reset_on_close(&client);
        (&client).write_all(b"{").unwrap();
        drop(client);
        let mut out = Vec::new();
        let cause =
            handshake(&mut out, &mut reader, &keys, paddock_testkit::HANG_GUARD).unwrap_err();
        assert!(
            cause.cause.contains("reading the key line failed"),
            "{cause}"
        );
        let refusal: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(refusal["code"], "handshake", "{refusal}");
        assert!(
            refusal["error"]
                .as_str()
                .unwrap()
                .contains("could not read the key line"),
            "{refusal}"
        );
    }

    #[test]
    fn a_client_that_sends_no_key_line_in_time_is_refused_as_a_handshake_problem() {
        let keys = crate::keys::KeyStore::new();
        let (server_end, _client) = pair();
        let mut reader =
            BufReader::new(Watched::new(server_end, Arc::new(AtomicBool::new(false))).unwrap());
        let mut out = Vec::new();
        // A zero timeout ends the wait after the first empty slice.
        let cause = handshake(&mut out, &mut reader, &keys, Duration::ZERO).unwrap_err();
        assert!(cause.cause.contains("no key line within 0 s"), "{cause}");
        let refusal: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(refusal["code"], "handshake", "{refusal}");
    }

    /// More refused clients than drain places: the extra one is closed at once, and with nothing unread it still reads its
    /// refusal and the end. Silent clients hold the one place and every drain (each waits for its client's key line).
    #[test]
    fn a_refused_client_beyond_the_drains_still_reads_its_refusal() {
        capture_logs();
        let keys = Arc::new(crate::keys::KeyStore::new());
        let (_, key) = keys.issue("holder", 1).unwrap();
        // Drains far longer than the test, so the silent clients below hold every drain place however slow the machine is,
        // and no wait for a place, so the next refusal finds none.
        let serving = serve_with(
            test_server(),
            keys,
            TcpListener::bind("127.0.0.1:0").unwrap(),
            1,
            Bounds {
                drain_place_wait: Duration::ZERO,
                ..bounds(paddock_testkit::HANG_GUARD, Duration::from_secs(600))
            },
        )
        .unwrap();
        let mut holder = TcpStream::connect(serving.addr()).unwrap();
        holder
            .write_all(format!("{}\n", json!({"key": key})).as_bytes())
            .unwrap();
        let mut ok = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(holder.try_clone().unwrap()), &mut ok)
            .unwrap();
        assert!(ok.contains("\"ok\":true"), "{ok}");
        let read_refusal = |s: &TcpStream| {
            let lines: Vec<String> =
                std::io::BufRead::lines(BufReader::new(s.try_clone().unwrap()))
                    .map_while(Result::ok)
                    .collect();
            assert_eq!(lines.len(), 1, "the refusal, then the end: {lines:?}");
            assert!(lines[0].contains("\"code\":\"busy\""), "{lines:?}");
        };
        // The first refused clients keep every drain busy: they send nothing and stay connected.
        let drained: Vec<TcpStream> = (0..DRAIN_PLACES)
            .map(|_| {
                let s = TcpStream::connect(serving.addr()).unwrap();
                read_refusal(&s);
                s
            })
            .collect();
        let extra = TcpStream::connect(serving.addr()).unwrap();
        read_refusal(&extra);
        // The log says so (ER-27): a client closed without a drain may see a reset, which its own logs cannot explain.
        // In the drain line's words (ADR 0072 §6): `poolFull`.
        let line = wait_logged(id_by_port(&extra), "drained");
        assert!(line.contains("drain poolFull after "), "{line}");
        assert!(line.contains("drains are busy"), "{line}");
        drop(drained);
        drop(serving);
    }

    /// Regression (CI run 10915, Windows, `transports::a_client_turned_down_for_lack_of_places_reads_the_refusal_not_a_reset`
    /// failed at attempt 48 with os error 10053 before the refusal): every busy refusal starts a drain thread, and on a loaded
    /// runner those threads had not run yet when the next refusals came, so with every drain place taken the next connection
    /// was closed at once with its key line unread, an abortive close that discarded the refusal. Drains that have not run are
    /// silent refused clients here, which hold the places the same way. The act gate holds the listener until the late
    /// client's key line has arrived, so the old close is always one with unread data. A refusal that finds every drain place
    /// taken waits for one (the place wait is far beyond the test's guard, so a freed place is the only way on).
    #[test]
    fn a_refused_client_that_finds_every_drain_taken_reads_the_refusal_then_the_end() {
        capture_logs();
        let armed = Arc::new(AtomicBool::new(false));
        let gate_armed = armed.clone();
        let gate: ActGate = Arc::new(move |s: &TcpStream| {
            if gate_armed.load(Ordering::SeqCst) {
                s.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
                    .unwrap();
                let _ = s.peek(&mut [0u8; 1]);
            }
        });
        let (serving, _holder) = busy_listener(Bounds {
            drain_time: Duration::from_secs(600),
            drain_place_wait: Duration::from_secs(600),
            act_gate: Some(gate),
            ..Bounds::serving()
        });
        let mut pending: Vec<TcpStream> = (0..DRAIN_PLACES)
            .map(|_| {
                let mut s = TcpStream::connect(serving.addr()).unwrap();
                read_refusal_then_end(&mut s, "busy");
                s
            })
            .collect();
        armed.store(true, Ordering::SeqCst);
        let mut late = TcpStream::connect(serving.addr()).unwrap();
        late.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        late.write_all(b"{\"key\":\"pmk_late\"}\n").unwrap();
        id_by_port(&late);
        armed.store(false, Ordering::SeqCst);
        // One of the earlier clients leaves: its drain ends and gives its place to the late client's.
        drop(pending.pop());
        // The listener is done with the late client once it has refused the next one: the old close (and its reset) has
        // happened before the late client reads anything.
        let next = TcpStream::connect(serving.addr()).unwrap();
        id_by_port(&next);
        let mut reader = BufReader::new(late);
        let mut line = String::new();
        let read = std::io::BufRead::read_line(&mut reader, &mut line);
        assert!(read.is_ok(), "the refusal was lost: {read:?}");
        assert!(line.contains("\"code\":\"busy\""), "{line}");
        line.clear();
        let end = std::io::BufRead::read_line(&mut reader, &mut line);
        assert!(matches!(end, Ok(0)), "then the end, not {end:?} ({line:?})");
        drop(pending);
        drop(next);
        drop(serving);
    }

    /// A refusal waiting for a drain place does not hold up a stop (ADR 0076: every owned thread ends within a bound): the
    /// wait sees the stop, the connection is closed undrained and its drain line says `stopped`, not `poolFull`. The place
    /// wait and the drains are far beyond the test's guard, so only the stop can end the wait.
    #[test]
    fn a_refusal_waiting_for_a_drain_place_ends_at_the_stop() {
        capture_logs();
        let (serving, _holder) = busy_listener(Bounds {
            drain_time: Duration::from_secs(600),
            drain_place_wait: Duration::from_secs(600),
            ..Bounds::serving()
        });
        let pending: Vec<TcpStream> = (0..DRAIN_PLACES)
            .map(|_| {
                let mut s = TcpStream::connect(serving.addr()).unwrap();
                read_refusal_then_end(&mut s, "busy");
                s
            })
            .collect();
        let late = TcpStream::connect(serving.addr()).unwrap();
        // Logged before the refusal is written and the accept waits for a place.
        let id = id_by_port(&late);
        let (stopped, returned) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            serving.stop();
            let _ = stopped.send(());
        });
        assert!(
            returned.recv_timeout(paddock_testkit::HANG_GUARD).is_ok(),
            "the stop waited for the place"
        );
        let line = wait_logged(id, "drained");
        assert!(line.contains("drain stopped after "), "{line}");
        drop(pending);
        drop(late);
    }

    /// Regression (CI run 7761, macOS, under load): a client reconnecting at once after its refusal was refused again while
    /// the drain of its previous connection had not yet run, so with the one drain place taken the new connection was closed
    /// with its key line unread, and the client read a reset after the refusal instead of the end. A drain that has not run
    /// yet is a silent refused client here, which holds a drain place the same way.
    #[test]
    fn a_refused_client_that_sends_its_key_while_an_earlier_drain_is_pending_reads_the_refusal_then_the_end()
     {
        let keys = Arc::new(crate::keys::KeyStore::new());
        let (_, key) = keys.issue("holder", 1).unwrap();
        let serving = serve_loopback(
            test_server(),
            keys,
            TcpListener::bind("127.0.0.1:0").unwrap(),
            1,
        )
        .unwrap();
        let hello = format!("{}\n", json!({"key": key}));
        let mut holder = TcpStream::connect(serving.addr()).unwrap();
        holder.write_all(hello.as_bytes()).unwrap();
        let mut ok = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(holder.try_clone().unwrap()), &mut ok)
            .unwrap();
        assert!(ok.contains("\"ok\":true"), "{ok}");
        let pending_drain = TcpStream::connect(serving.addr()).unwrap();
        let mut first = String::new();
        std::io::BufRead::read_line(
            &mut BufReader::new(pending_drain.try_clone().unwrap()),
            &mut first,
        )
        .unwrap();
        assert!(first.contains("\"code\":\"busy\""), "{first}");
        for attempt in 0..20 {
            let mut s = TcpStream::connect(serving.addr()).unwrap();
            s.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
                .unwrap();
            s.write_all(hello.as_bytes()).unwrap();
            let mut reader = BufReader::new(s);
            let mut line = String::new();
            let read = std::io::BufRead::read_line(&mut reader, &mut line);
            assert!(
                read.is_ok(),
                "attempt {attempt}: the refusal was lost: {read:?}"
            );
            assert!(
                line.contains("\"code\":\"busy\""),
                "attempt {attempt}: {line}"
            );
            line.clear();
            let end = std::io::BufRead::read_line(&mut reader, &mut line);
            assert!(
                matches!(end, Ok(0)),
                "attempt {attempt}: then the end, not {end:?}"
            );
        }
        drop(pending_drain);
        drop(serving);
    }

    /// Regression (CI run 7868, macOS, `client-keeps-writing` of the ending harness): a client refused for its key that kept
    /// writing had its bytes left unread when the listener closed the connection, so the close was a reset. A reset is one
    /// unacknowledged segment: the client usually read a cut-off refusal and `ConnectionReset`, and when the reset did not
    /// reach it, nothing more until its own guard ran out ("unanswered", 2 in 2400 local runs under load). Refusing now
    /// half-closes and drains (ADR 0072 §2, I18): the client reads the whole refusal and then the end, and the log says how
    /// the drain ended. The drain's time is far beyond the test's guard, so the client's end is the only way it can end.
    #[test]
    fn a_refused_client_that_keeps_writing_reads_the_whole_refusal_then_the_end() {
        capture_logs();
        let serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            bounds(paddock_testkit::HANG_GUARD, Duration::from_secs(600)),
        )
        .unwrap();
        let mut s = TcpStream::connect(serving.addr()).unwrap();
        // The key line and, without waiting for the answer, more bytes (a pipelined request), under the drain's byte cap.
        s.write_all(b"{\"key\":\"pmk_wrong\"}\n").unwrap();
        let junk = [0x5au8; 4096];
        for _ in 0..12 {
            if s.write_all(&junk).is_err() {
                break; // The old close resets under a writing client; the read below reports it.
            }
        }
        read_refusal_then_end(&mut s, "key");
        let id = id_of(&s);
        // The client has read the end; it ends its side, which ends the listener's drain.
        s.shutdown(Shutdown::Write).unwrap();
        let line = wait_logged(id, "drained");
        assert!(line.contains("drain eof after "), "{line}");
        drop(serving);
    }

    /// A key-refused client that stays connected and silent is drained until the drain's time cap (zero here), and the line
    /// says so with the connection's age (ADR 0072 §6).
    #[test]
    fn a_refused_client_that_stays_connected_is_drained_until_the_time_cap() {
        capture_logs();
        let serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            bounds(paddock_testkit::HANG_GUARD, Duration::ZERO),
        )
        .unwrap();
        let mut s = TcpStream::connect(serving.addr()).unwrap();
        s.write_all(b"{\"key\":\"pmk_wrong\"}\n").unwrap();
        read_refusal_then_end(&mut s, "key");
        let line = wait_logged(id_of(&s), "drained");
        assert!(line.contains("drain timeCap after "), "{line}");
        assert!(line.contains(" ms"), "{line}");
        drop(s);
        drop(serving);
    }

    /// Review P2s of 05a6a1bdf and 593b750c7: a busy-refused client was drained under the handshake's 10 s, and then still
    /// waited 10 s for its key line, while ADR 0072 §7 bounds a refusal's whole drain by 2 s. A busy client that sends
    /// nothing and stays connected is drained for the drain time (zero here) and no longer (the handshake's ten minutes here:
    /// a drain still bound to the handshake never ends in the test's guard).
    #[test]
    fn a_busy_client_is_drained_for_the_refusal_drain_time_only() {
        capture_logs();
        let (serving, _holder) = busy_listener(bounds(Duration::from_secs(600), Duration::ZERO));
        let mut s = TcpStream::connect(serving.addr()).unwrap();
        read_refusal_then_end(&mut s, "busy");
        let line = wait_logged(id_by_port(&s), "drained");
        assert!(line.contains("drain timeCap after "), "{line}");
        drop(s);
        drop(serving);
    }

    /// Review P2 of 593b750c7: mio accepts in non-blocking mode, and a connection left so would read with no wait at all, a
    /// busy loop for every silent client that no other test sees. A silent client is read in slices of [`STOP_SLICE`]: over a
    /// 300 ms handshake that is 3 or 4 slices, not thousands.
    #[test]
    fn a_silent_client_is_read_in_slices_not_in_a_busy_loop() {
        capture_logs();
        let serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            bounds(Duration::from_millis(300), Duration::ZERO),
        )
        .unwrap();
        let mut s = TcpStream::connect(serving.addr()).unwrap();
        read_refusal_then_end(&mut s, "handshake");
        let line = wait_logged(id_of(&s), "refused after");
        let slices: u64 = line
            .split("; ")
            .find_map(|part| part.strip_suffix(" empty read slice(s)"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no slice count: {line}"));
        assert!(
            slices <= 6,
            "a silent client cost {slices} empty reads in 300 ms (a busy loop): {line}"
        );
        drop(s);
        drop(serving);
    }

    /// Review P2 of 593b750c7 (ADR 0076): the accept thread must see the stop even when no wake-up reaches it; its poll has
    /// a backstop timeout. Here the stop flag is set and nothing wakes the poll.
    #[test]
    fn the_accept_thread_sees_the_stop_without_a_wake_up() {
        let mut serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        serving.stop.store(true, Ordering::SeqCst);
        paddock_testkit::wait_until_within(
            "the accept thread to end by itself",
            paddock_testkit::HANG_GUARD,
            || {
                serving
                    .accept
                    .as_ref()
                    .is_some_and(|m| m.handle.is_finished())
            },
        );
        serving.shutdown();
    }

    /// Review P2 of 593b750c7 (ADR 0076 D4): a stop waits for the listener's threads within its bound, then returns and
    /// logs what overran, instead of waiting for ever on a thread that does not end.
    #[test]
    fn a_stop_returns_within_its_bound_and_names_a_thread_that_overran() {
        capture_logs();
        let serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            Bounds {
                stop: Duration::from_millis(100),
                ..Bounds::serving()
            },
        )
        .unwrap();
        // A member that ends only when the test lets it (a stand-in for a thread stuck in a handler).
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        spawn_member(
            &mut serving.conns.lock().unwrap(),
            "a stuck test thread".into(),
            Weak::new(),
            move || {
                let _ = stuck.recv();
            },
        );
        let port = serving.addr().port();
        let (done, stopped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            serving.stop();
            let _ = done.send(());
        });
        let returned = stopped.recv_timeout(paddock_testkit::HANG_GUARD);
        drop(release);
        assert!(
            returned.is_ok(),
            "stop waited past its bound for a thread that did not end"
        );
        let line = wait_for_line(
            |l| l.contains(&format!("listener on port {port} stopped")),
            paddock_testkit::HANG_GUARD,
        )
        .expect("a line for the stop");
        assert!(
            line.contains("1 overran (a stuck test thread overran)"),
            "{line}"
        );
    }

    /// Review P2s of 593b750c7 and 7e76cc53c: a client that gave up while it waited in the backlog makes `accept` fail with
    /// `ConnectionAborted` (ECONNABORTED; EPROTO on Linux) or, on Windows, `ConnectionReset` (WSAECONNRESET): that is the
    /// client's, so the next client is accepted at once. Only a failure of the listener or the system (out of descriptors)
    /// waits a slice. Called through the accept loop's own handler, so the wiring is what is tested.
    #[test]
    fn a_client_that_gave_up_does_not_pause_the_accept() {
        for kind in [
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::Interrupted,
        ] {
            assert_eq!(
                on_accept_error(&io::Error::from(kind)),
                AcceptFailure::Again,
                "{kind:?}"
            );
        }
        #[cfg(target_os = "linux")]
        assert_eq!(
            on_accept_error(&io::Error::from_raw_os_error(EPROTO)),
            AcceptFailure::Again
        );
        // EMFILE: the process is out of descriptors.
        #[cfg(unix)]
        assert_eq!(
            on_accept_error(&io::Error::from_raw_os_error(24)),
            AcceptFailure::Pause
        );
        assert_eq!(
            on_accept_error(&io::Error::from(io::ErrorKind::OutOfMemory)),
            AcceptFailure::Pause
        );
    }

    /// The accept thread's state of a listener on `serving`'s connection list and stop flag, for calling `serve` directly.
    fn accepting_of(serving: &Serving) -> Accepting {
        Accepting {
            server: test_server(),
            keys: Arc::new(crate::keys::KeyStore::new()),
            max_connections: 4,
            stop: serving.stop.clone(),
            conns: serving.conns.clone(),
            taken: Arc::default(),
            stop_bound: serving.stop_bound,
            bounds: Arc::new(Bounds::serving()),
        }
    }

    /// Review P2 of 7e76cc53c: a connection the accept thread takes while the listener stops is not served (no thread that
    /// the stop could miss); it is closed and logged.
    #[test]
    fn a_connection_accepted_during_the_stop_is_closed_not_served() {
        capture_logs();
        let serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        let accepting = accepting_of(&serving);
        let (server_end, mut client) = pair();
        serving.stop.store(true, Ordering::SeqCst);
        accepting.serve(server_end, client.local_addr().unwrap());
        assert!(
            serving.conns.lock().unwrap().is_empty(),
            "a thread was started for a connection accepted during the stop"
        );
        client
            .set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        let mut rest = Vec::new();
        let end = client.read_to_end(&mut rest);
        assert!(
            matches!(end, Ok(0)) || end.is_err(),
            "the connection is closed: {end:?}"
        );
        let port = client.local_addr().unwrap().port();
        wait_for_line(
            |l| {
                l.contains(&format!(
                    "from port {port} closed: the listener is stopping"
                ))
            },
            paddock_testkit::HANG_GUARD,
        )
        .expect("a line for the connection closed during the stop");
        drop(serving);
    }

    #[test]
    fn a_caller_from_another_computer_is_closed_not_served() {
        capture_logs();
        let serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        let (server_end, mut client) = pair();
        // An address for documentation (RFC 5737): nobody has it.
        accepting_of(&serving).serve(server_end, SocketAddr::from(([192, 0, 2, 1], 4242)));
        assert!(serving.conns.lock().unwrap().is_empty(), "it is served");
        client
            .set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        let mut heard = Vec::new();
        client.read_to_end(&mut heard).unwrap();
        assert!(heard.is_empty(), "{heard:?}");
        drop(serving);
    }

    /// Review P2 of 7e76cc53c: the stop took the connection list before the accept thread had ended, so a connection the
    /// accept thread added meanwhile was neither waited for nor counted. A stand-in accept thread adds one (stuck) as soon
    /// as it sees the stop; the stop must count it.
    #[test]
    fn a_member_added_while_the_accept_thread_ends_is_waited_for() {
        capture_logs();
        let mut serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            Bounds {
                stop: Duration::from_millis(300),
                ..Bounds::serving()
            },
        )
        .unwrap();
        let (stop, conns) = (serving.stop.clone(), serving.conns.clone());
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let stand_in = Member::spawn("the accept thread".into(), Weak::new(), move || {
            paddock_testkit::wait_until_within("the stop", paddock_testkit::HANG_GUARD, || {
                stop.load(Ordering::SeqCst)
            });
            spawn_member(
                &mut conns.lock().unwrap(),
                "a connection accepted during the stop".into(),
                Weak::new(),
                move || {
                    let _ = stuck.recv();
                },
            );
        });
        let real = serving.accept.replace(stand_in).unwrap();
        let port = serving.addr().port();
        serving.stop();
        drop(release);
        // The real accept thread sees the stop at its backstop.
        let _ = real.end_within(Instant::now() + paddock_testkit::HANG_GUARD);
        let line = wait_for_line(
            |l| l.contains(&format!("listener on port {port} stopped")),
            paddock_testkit::HANG_GUARD,
        )
        .expect("a line for the stop");
        assert!(
            line.contains("1 overran (a connection accepted during the stop overran)"),
            "{line}"
        );
    }

    /// Review P2 of 7e76cc53c: a member whose work panics still sets its latch (on the unwind), so the stop reports it as
    /// panicked at once instead of waiting for the bound and calling it overrun.
    #[test]
    fn a_member_that_panicked_is_reported_without_waiting_for_the_bound() {
        capture_logs();
        let serving = serve_with(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
            Bounds {
                stop: Duration::from_secs(600),
                ..Bounds::serving()
            },
        )
        .unwrap();
        spawn_member(
            &mut serving.conns.lock().unwrap(),
            "a panicking test thread".into(),
            Weak::new(),
            || panic!("a test member panics on purpose"),
        );
        let port = serving.addr().port();
        let (done, stopped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            serving.stop();
            let _ = done.send(());
        });
        assert!(
            stopped.recv_timeout(paddock_testkit::HANG_GUARD).is_ok(),
            "the stop waited for a member that had panicked (its bound is 600 s)"
        );
        let line = wait_for_line(
            |l| l.contains(&format!("listener on port {port} stopped")),
            paddock_testkit::HANG_GUARD,
        )
        .expect("a line for the stop");
        assert!(line.contains("1 panicked"), "{line}");
        assert!(line.contains("a panicking test thread panicked"), "{line}");
    }

    /// Review P2 of 05a6a1bdf: `stop` woke the blocking accept by connecting to the listener, so when that connection could
    /// not be made (every ephemeral port in TIME_WAIT, as in a 6-process stress run; here a closed port stands in for it) the
    /// accept never woke and `stop` waited for ever. Stopping must not depend on a connection.
    #[test]
    fn a_stop_returns_although_no_connection_to_the_listener_can_be_made() {
        let mut serving = serve_loopback(
            test_server(),
            Arc::new(crate::keys::KeyStore::new()),
            TcpListener::bind("127.0.0.1:0").unwrap(),
            4,
        )
        .unwrap();
        // A port nobody listens on: a connection there is refused.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        serving.addr = closed.local_addr().unwrap();
        drop(closed);
        let (done, stopped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            serving.stop();
            let _ = done.send(());
        });
        assert!(
            stopped.recv_timeout(paddock_testkit::HANG_GUARD).is_ok(),
            "stop did not return without a wake connection"
        );
    }
}
