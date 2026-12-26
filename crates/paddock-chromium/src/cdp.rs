//! A minimal synchronous DevTools-protocol client: one thread owns the WebSocket, callers send a command and wait
//! for its reply; events go to a bounded log that callers wait on. Sessions and targets a caller watches are marked
//! gone when the browser reports them detached, destroyed or crashed (the user closed the window), whatever the log
//! has dropped since. Downloads the browser reported begun and not yet ended are kept too, whatever the log has dropped, so a
//! close can end them first ([`Connection::downloads_in_progress`]).

use crate::{Error, Result};
use paddock_env::{known, nobody_waits};
use paddock_jobs::time::{Clock, SystemClock};
use paddock_proc::Progress;
use paddock_proc::hang::{HangWatch, Verdict};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;

const MAX_MESSAGE: usize = 32 << 20;
const MAX_EVENTS: usize = 1024;
/// The most downloads in progress the connection keeps track of (a page that starts more is past any real use; the rest are
/// logged and not tracked).
const MAX_DOWNLOADS: usize = 1024;

/// How [`Connection::wait_event_or_lost`] ended.
#[derive(Debug, Clone)]
pub enum Waited {
    /// The event.
    Found(Event),
    /// Events after the mark left the bounded log before the awaited one was seen: it may have been among them.
    Lost,
    /// The time ran out, or the connection ended.
    TimedOut,
}

/// A protocol event.
#[derive(Debug, Clone)]
pub struct Event {
    /// Method name, e.g. `Page.loadEventFired`.
    pub method: String,
    /// The session it belongs to, if any.
    pub session: Option<String>,
    /// Event parameters.
    pub params: Value,
}

#[derive(Default)]
struct Events {
    seq: u64,
    log: VecDeque<(u64, Event)>,
    /// The guids of the downloads the browser reported begun (`Browser.downloadWillBegin`) and not yet ended
    /// (`Browser.downloadProgress` with a state other than `inProgress`). Chrome sends both only when downloads were set up with
    /// `eventsEnabled` (`Browser.setDownloadBehavior`). Under the same lock as the log, so its condition variable wakes a wait on it.
    downloads: BTreeSet<String>,
    /// How many downloads the browser reported begun so far.
    begun: u64,
    /// The `Browser.cancelDownload` commands not answered yet: command id to the download's guid ([`Connection::end_downloads`]).
    cancels: HashMap<u64, String>,
    /// The downloads in progress that were asked to end already, so none is cancelled twice.
    asked: HashSet<String>,
}

struct Inner {
    /// Every message the browser sent so far (answers and events, kept or not): the DevTools side of its progress.
    received: AtomicU64,
    /// How many waits for a download's end found it still in progress ([`Connection::wait_downloads_ended`]; tests wait on it).
    download_waits: AtomicU64,
    /// The time all bounded waits that ran out were allowed, in microseconds ([`Connection::expired_waits`]).
    expired_us: AtomicU64,
    /// What [`Connection::call_watched`] judges the browser by; [`Watch::default`] until the launcher sets it.
    watch: Mutex<Watch>,
    pending: Mutex<HashMap<u64, Sender<std::result::Result<Value, String>>>>,
    events: Mutex<Events>,
    cv: Condvar,
    closed: AtomicBool,
    /// Watched session and target ids; true once the browser said it is gone.
    watched: Mutex<HashMap<String, bool>>,
}

/// Events that end a page: its session detached, its target destroyed or crashed.
const GONE_EVENTS: &[&str] = &[
    "Target.detachedFromTarget",
    "Target.targetDestroyed",
    "Target.targetCrashed",
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a command's answer is waited for with ([`Connection::call_watched`], user decision 763, on the shared hang machinery of
/// decision 699): the browser's progress, the clock it is judged on, and the two limits of [`paddock_proc::hang`]. A command
/// ends only when the browser made no progress (no answer, no DevTools message, no CPU time and no I/O of its process tree)
/// for `stall`, or spun (CPU with no message and no I/O) for `spin`; a slow browser that works is never ended for being slow.
#[derive(Clone)]
pub struct Watch {
    /// The browser's process tree, read at most once per sampling interval; `None`: not measured this time (never idle).
    pub progress: Arc<dyn Fn() -> Option<Progress> + Send + Sync>,
    /// The clock the stall is judged on (a fake clock in tests).
    pub clock: Arc<dyn Clock>,
    /// No progress for this long is a browser that stopped working ([`paddock_proc::STALL`]).
    pub stall: Duration,
    /// CPU alone for this long is a browser that spins ([`paddock_proc::SPIN`]).
    pub spin: Duration,
}

impl Default for Watch {
    /// A browser whose process this connection does not know (attached, not launched): only its DevTools messages show
    /// progress, so a silent one is judged stalled after [`paddock_proc::STALL`] on the real clock.
    fn default() -> Watch {
        Watch {
            progress: Arc::new(|| Some(Progress::default())),
            clock: Arc::new(SystemClock),
            stall: paddock_proc::STALL,
            spin: paddock_proc::SPIN,
        }
    }
}

impl Watch {
    /// The detector of one wait: its stall and spin limits are this watch's, from time 0 (the wait's start).
    fn hang_watch(&self) -> HangWatch {
        HangWatch::new(self.stall, 0).spinning(self.spin)
    }
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch")
            .field("stall", &self.stall)
            .field("spin", &self.spin)
            .finish_non_exhaustive()
    }
}

/// The longest real wait for an answer between two looks at the browser's progress (the answer itself ends it at once).
const WATCH_SLICE: Duration = Duration::from_millis(100);

/// A watched wait writes an info line when it has waited this long, and again each time the wait doubles: what it waits
/// for, how long, and what moved meanwhile.
const NOTE_AFTER: Duration = Duration::from_secs(5);

/// One WebSocket connection to the browser endpoint. Dropping it ends the I/O thread.
pub struct Connection {
    out: Sender<String>,
    inner: Arc<Inner>,
    next: AtomicU64,
    /// A handle on the same socket, to read its options and to end its blocked read when the connection is dropped.
    socket: TcpStream,
}

impl Connection {
    /// Connects to `ws://127.0.0.1:<port><path>` (loopback only).
    pub fn connect(port: u16, path: &str) -> Result<Connection> {
        let stream = TcpStream::connect(("127.0.0.1", port))
            .map_err(|e| Error::Connection(e.to_string()))?;
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only the speed of small messages depends on it"
        )]
        let _ = stream.set_nodelay(true);
        let req = format!("ws://127.0.0.1:{port}{path}")
            .into_client_request()
            .map_err(|e| Error::Connection(e.to_string()))?;
        let mut cfg = WebSocketConfig::default();
        cfg.max_message_size = Some(MAX_MESSAGE);
        cfg.max_frame_size = Some(MAX_MESSAGE);
        let (ws, _) = tungstenite::client::client_with_config(req, stream, Some(cfg))
            .map_err(|e| Error::Connection(e.to_string()))?;
        let inner = Arc::new(Inner {
            received: AtomicU64::new(0),
            download_waits: AtomicU64::new(0),
            expired_us: AtomicU64::new(0),
            watch: Mutex::new(Watch::default()),
            pending: Mutex::new(HashMap::new()),
            events: Mutex::new(Events::default()),
            cv: Condvar::new(),
            closed: AtomicBool::new(false),
            watched: Mutex::new(HashMap::new()),
        });
        let socket = ws
            .get_ref()
            .try_clone()
            .map_err(|e| Error::Connection(e.to_string()))?;
        let writer = tungstenite::WebSocket::from_raw_socket(
            socket
                .try_clone()
                .map_err(|e| Error::Connection(e.to_string()))?,
            tungstenite::protocol::Role::Client,
            Some(cfg),
        );
        let (out, rx) = channel();
        let (i_read, i_write) = (inner.clone(), inner.clone());
        let (s_read, s_write) = (
            socket
                .try_clone()
                .map_err(|e| Error::Connection(e.to_string()))?,
            socket
                .try_clone()
                .map_err(|e| Error::Connection(e.to_string()))?,
        );
        std::thread::Builder::new()
            .name("cdp-read".into())
            .spawn(move || read_loop(ws, i_read, s_read))
            .map_err(|e| Error::Connection(e.to_string()))?;
        std::thread::Builder::new()
            .name("cdp-write".into())
            .spawn(move || write_loop(writer, rx, i_write, s_write))
            .map_err(|e| Error::Connection(e.to_string()))?;
        Ok(Connection {
            out,
            inner,
            next: AtomicU64::new(1),
            socket,
        })
    }

    /// Whether the connection ended (the browser closed it, or it was dropped).
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Starts watching a session or target id for its end (see [`Connection::is_gone`]).
    pub fn watch(&self, id: &str) {
        lock(&self.inner.watched)
            .entry(id.to_string())
            .or_insert(false);
    }

    /// Whether the browser reported a watched session or target detached, destroyed or crashed.
    pub fn is_gone(&self, id: &str) -> bool {
        lock(&self.inner.watched).get(id).copied().unwrap_or(false)
    }

    /// Sends a command and waits for its reply.
    pub fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.send(session, method, params)?
            .wait(timeout)
            .unwrap_or_else(|| {
                self.ran_out(timeout);
                Err(Error::Timeout("a command"))
            })
    }

    /// Sets what [`Connection::call_watched`] judges the browser by (the launcher: its process tree and its clock).
    pub fn set_watch(&self, watch: Watch) {
        *lock(&self.inner.watch) = watch;
    }

    /// How often a wait for a download's end found it in progress so far (tests let the download end only after one did).
    #[doc(hidden)]
    pub fn download_waits(&self) -> u64 {
        self.inner.download_waits.load(Ordering::Acquire)
    }

    /// The time that bounded waits which ran out were allowed, added up: what a browser that answers nothing cost the caller. A
    /// test checks a bound with it instead of a wall clock.
    #[doc(hidden)]
    pub fn expired_waits(&self) -> Duration {
        Duration::from_micros(self.inner.expired_us.load(Ordering::Acquire))
    }

    pub(crate) fn ran_out(&self, allowed: Duration) {
        let us = u64::try_from(allowed.as_micros()).unwrap_or(u64::MAX);
        self.inner.expired_us.fetch_add(us, Ordering::AcqRel);
    }

    /// Sends a command and waits for its reply for as long as the browser makes progress (user decision 763): no fixed
    /// deadline. It ends with the reply, with [`Error::Closed`] once the connection ended, or with [`Error::Stalled`] when the
    /// browser made no progress for the [`Watch`]'s stall window (or spun for its spin window). Every wait is logged at its
    /// start and end with the command's id, and once it is long, with what moved meanwhile.
    pub fn call_watched(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let watch = lock(&self.inner.watch).clone();
        // Read before the command goes out: a test that moves the clock once the browser holds the command must not land before it.
        let began = watch.clock.monotonic();
        let pending = self.send(session, method, params)?;
        let id = pending.id;
        let first_received = self.inner.received.load(Ordering::Acquire);
        log::debug!(
            "cdp.wait start id={id} method={method} stall_s={} spin_s={}",
            watch.stall.as_secs(),
            watch.spin.as_secs()
        );
        let mut hang = watch.hang_watch();
        let mut not_measured = 0u64;
        let mut note_at = NOTE_AFTER;
        let mut last_progress: Option<Progress> = None;
        let end = |outcome: &str, waited: Duration, received: u64| {
            log::debug!(
                "cdp.wait end id={id} method={method} outcome={outcome} waited_ms={} messages={}",
                waited.as_millis(),
                received.saturating_sub(first_received)
            );
        };
        loop {
            if let Some(reply) = pending.wait(WATCH_SLICE) {
                let outcome = match &reply {
                    Ok(_) => "answered",
                    Err(Error::Closed) => "closed",
                    Err(_) => "refused",
                };
                let waited = watch.clock.monotonic().saturating_sub(began);
                end(outcome, waited, self.inner.received.load(Ordering::Acquire));
                if waited >= NOTE_AFTER {
                    log::info!(
                        "The browser answered {method} (id {id}) after {:.1} s; it was working meanwhile",
                        waited.as_secs_f64()
                    );
                }
                return reply;
            }
            let waited = watch.clock.monotonic().saturating_sub(began);
            let now_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
            let received = self.inner.received.load(Ordering::Acquire);
            let verdict = hang.observe(now_us, received, || {
                let p = (watch.progress)();
                if p.is_some() {
                    last_progress = p;
                }
                p
            });
            match verdict {
                Verdict::Alive => {}
                Verdict::NotMeasured => {
                    not_measured += 1;
                    if not_measured == 1 {
                        log::info!(
                            "The browser's progress could not be read while waiting for {method} (id {id}); not measured is never idle, the wait goes on"
                        );
                    }
                }
                Verdict::Hung(quiet) | Verdict::Spinning(quiet) => {
                    let spinning = matches!(verdict, Verdict::Spinning(_));
                    end(
                        if spinning { "spinning" } else { "stalled" },
                        waited,
                        received,
                    );
                    log::warn!(
                        "The browser {} for {:.1} s while {method} (id {id}) was owed: waited {:.1} s, {} DevTools messages meanwhile, last reading {last_progress:?}",
                        if spinning {
                            "used CPU but sent nothing and did no I/O"
                        } else {
                            "made no progress"
                        },
                        quiet.as_secs_f64(),
                        waited.as_secs_f64(),
                        received.saturating_sub(first_received)
                    );
                    return Err(Error::Stalled {
                        method: method.to_string(),
                        quiet,
                        spinning,
                    });
                }
            }
            if waited >= note_at {
                note_at = note_at.saturating_mul(2);
                log::info!(
                    "Still waiting for {method} (id {id}) after {:.1} s: the browser is working ({} DevTools messages meanwhile, last reading {last_progress:?}, not measured {not_measured} times)",
                    waited.as_secs_f64(),
                    received.saturating_sub(first_received)
                );
            }
        }
    }

    /// Sends a command; its reply is waited for with [`Pending::wait`], for as long as the caller judges right.
    pub fn send(&self, session: Option<&str>, method: &str, params: Value) -> Result<Pending<'_>> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        lock(&self.inner.pending).insert(id, tx);
        let pending = Pending { conn: self, id, rx };
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        // The I/O thread ended (it clears what is pending as it goes).
        self.out.send(msg.to_string()).map_err(|_| Error::Closed)?;
        Ok(pending)
    }

    /// The sequence number to pass to [`Connection::wait_event`] so only later events count.
    pub fn mark(&self) -> u64 {
        lock(&self.inner.events).seq
    }

    /// The events after `since` still in the bounded log, oldest first, with their sequence numbers.
    pub fn events_since(&self, since: u64) -> Vec<(u64, Event)> {
        lock(&self.inner.events)
            .log
            .iter()
            .filter(|(s, _)| *s > since)
            .cloned()
            .collect()
    }

    /// The downloads the browser reported begun and not yet ended (their guids, in guid order). A browser asked to close
    /// while one is in progress may never quit: Chrome on macOS holds its quit on a modal "download in progress" alert that nobody
    /// answers (CI run 11032), so [`crate::Chromium::close_gracefully`] ends them first.
    pub fn downloads_in_progress(&self) -> Vec<String> {
        lock(&self.inner.events).downloads.iter().cloned().collect()
    }

    /// How many downloads the browser reported begun so far (tests wait for one to begin).
    #[doc(hidden)]
    pub fn downloads_begun(&self) -> u64 {
        lock(&self.inner.events).begun
    }

    /// Waits, at most `timeout`, until the browser reported each of `guids` ended, the connection ended, or `given_up` (looked
    /// at whenever the browser sent something); returns those still in progress.
    pub fn wait_downloads_ended(
        &self,
        guids: &[String],
        timeout: Duration,
        given_up: impl Fn() -> bool,
    ) -> Vec<String> {
        let end = Instant::now() + timeout;
        let mut g = lock(&self.inner.events);
        loop {
            let live: Vec<String> = guids
                .iter()
                .filter(|guid| g.downloads.contains(*guid))
                .cloned()
                .collect();
            if live.is_empty() || self.is_closed() || given_up() {
                return live;
            }
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                self.ran_out(timeout);
                return live;
            };
            self.inner.download_waits.fetch_add(1, Ordering::AcqRel);
            g = self
                .inner
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Asks the browser to cancel every download in progress that was not asked to end yet, all together; waits for nothing.
    pub fn cancel_downloads(&self) {
        self.ask_cancels(&mut lock(&self.inner.events));
    }

    fn ask_cancels(&self, g: &mut Events) {
        let fresh: Vec<String> = g
            .downloads
            .iter()
            .filter(|guid| !g.asked.contains(*guid))
            .cloned()
            .collect();
        // per-item: `Browser.cancelDownload` takes one guid and DevTools has no bulk form; nothing is waited for in between.
        for guid in fresh {
            let id = self.next.fetch_add(1, Ordering::Relaxed);
            let msg =
                json!({"id": id, "method": "Browser.cancelDownload", "params": {"guid": guid}});
            log::debug!("Cancelling the download {guid} (id {id})");
            g.cancels.insert(id, guid.clone());
            g.asked.insert(guid);
            // A failure means the writer ended; it marks the connection closed, which ends every wait.
            nobody_waits(self.out.send(msg.to_string()));
        }
    }

    /// [`Connection::cancel_downloads`], for the ones that begin meanwhile too, and waits until none is left: at most `timeout` for
    /// all of it, however many there are and whether or not the browser answers. Only the downloads' ends are waited for, never an
    /// answer. Returns the downloads still in progress (each asked to end, even with no time left).
    pub fn end_downloads(&self, timeout: Duration) -> Vec<String> {
        let end = Instant::now() + timeout;
        let mut g = lock(&self.inner.events);
        loop {
            if g.downloads.is_empty() || self.is_closed() {
                return g.downloads.iter().cloned().collect();
            }
            self.ask_cancels(&mut g);
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                self.ran_out(timeout);
                return g.downloads.iter().cloned().collect();
            };
            self.inner.download_waits.fetch_add(1, Ordering::AcqRel);
            g = self
                .inner
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// [`Connection::wait_event`] that also ends, with [`Waited::Lost`], once events after `since` have left the bounded
    /// log, so the one awaited may be among them: a caller that cannot tell then decides what that means.
    pub fn wait_event_or_lost(
        &self,
        since: u64,
        timeout: Duration,
        pred: impl Fn(&Event) -> bool,
    ) -> Waited {
        let end = Instant::now() + timeout;
        let mut g = lock(&self.inner.events);
        loop {
            if let Some((_, e)) = g.log.iter().find(|(s, e)| *s > since && pred(e)) {
                return Waited::Found(e.clone());
            }
            if g.log.front().is_some_and(|(s, _)| *s > since + 1) {
                return Waited::Lost;
            }
            if self.is_closed() {
                return Waited::TimedOut;
            }
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                self.ran_out(timeout);
                return Waited::TimedOut;
            };
            g = self
                .inner
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Waits for an event after `since` that `pred` accepts.
    pub fn wait_event(
        &self,
        since: u64,
        timeout: Duration,
        pred: impl Fn(&Event) -> bool,
    ) -> Option<Event> {
        let end = Instant::now() + timeout;
        let mut g = lock(&self.inner.events);
        loop {
            if let Some((_, e)) = g.log.iter().find(|(s, e)| *s > since && pred(e)) {
                return Some(e.clone());
            }
            if self.is_closed() {
                return None;
            }
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                self.ran_out(timeout);
                return None;
            };
            g = self
                .inner
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// A command sent with [`Connection::send`] whose reply has not been taken yet. Dropping it forgets the command (a late
/// reply is then ignored).
pub struct Pending<'a> {
    conn: &'a Connection,
    id: u64,
    rx: Receiver<std::result::Result<Value, String>>,
}

impl Pending<'_> {
    /// Waits up to `timeout` for the reply: `None` while there is none yet (the command stays pending), else the reply, or
    /// [`Error::Closed`] once the connection has ended.
    pub fn wait(&self, timeout: Duration) -> Option<Result<Value>> {
        match self.rx.recv_timeout(timeout) {
            Ok(Ok(v)) => Some(Ok(v)),
            Ok(Err(m)) => Some(Err(Error::Protocol(m))),
            Err(RecvTimeoutError::Disconnected) => Some(Err(Error::Closed)),
            Err(RecvTimeoutError::Timeout) if self.conn.is_closed() => Some(Err(Error::Closed)),
            Err(RecvTimeoutError::Timeout) => None,
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        lock(&self.conn.inner.pending).remove(&self.id);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::Release);
        // Ends the reader's blocked read at once (and with it the connection).
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a connection that has ended already is what is wanted"
        )]
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}

type Ws = tungstenite::WebSocket<TcpStream>;

/// The reader: one blocking read at a time, with no receive timeout. Winsock documents that a receive that times out leaves
/// the connection "in an indeterminate state" that "should be closed" (`SO_RCVTIMEO`, learn.microsoft.com, read
/// 2026-11-28), so the connection never polls with one; it is ended by closing the socket ([`Connection`]'s drop,
/// the writer's failure), which wakes this read. Chrome sends no pings, so the reader never has a reply to write.
fn read_loop(mut ws: Ws, inner: Arc<Inner>, socket: TcpStream) {
    let ended = loop {
        match ws.read() {
            Ok(Message::Text(t)) => {
                inner.received.fetch_add(1, Ordering::AcqRel);
                dispatch(&inner, t.as_str())
            }
            Ok(Message::Close(_)) => break "the browser closed it".to_string(),
            Ok(_) => {}
            Err(e) => break format!("a read failed: {e}"),
        }
    };
    end(&inner, &socket, &ended);
}

/// The writer: sends what callers queued, in order, until the connection ends or its owner is gone.
fn write_loop(mut ws: Ws, rx: Receiver<String>, inner: Arc<Inner>, socket: TcpStream) {
    // conformance: dropped-error — the only error is that the owner is gone, and then nothing is left to send.
    while let Ok(m) = rx.recv() {
        if let Err(e) = ws.send(Message::text(m)) {
            end(&inner, &socket, &format!("a write failed: {e}"));
            return;
        }
    }
}

/// Marks the connection ended (once), wakes every waiter and closes the socket, saying why when nobody asked for it.
fn end(inner: &Inner, socket: &TcpStream, why: &str) {
    if !inner.closed.swap(true, Ordering::AcqRel) {
        log::info!("The DevTools connection ended: {why}");
    }
    lock(&inner.pending).clear();
    wake(inner);
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a connection that has ended already is what is wanted"
    )]
    let _ = socket.shutdown(std::net::Shutdown::Both);
}

/// Wakes every waiter on the events after a change made outside their lock. A waiter looks (is the connection closed?) and
/// starts its wait under that lock, so taking it first means no waiter is between the two, where a wake-up would be lost.
fn wake(inner: &Inner) {
    drop(lock(&inner.events));
    inner.cv.notify_all();
}

/// Whether an event goes into the bounded log. Network events are only wanted for documents (a failed load's trace,
/// `page::trace`): a page's own requests would flood the log, so the rest is dropped here.
fn kept(method: &str, params: Option<&Value>) -> bool {
    !method.starts_with("Network.")
        || params.and_then(|p| p.get("type")).and_then(Value::as_str) == Some("Document")
}

fn dispatch(inner: &Inner, text: &str) {
    let Some(v) = known(
        "The browser sent a message that is no JSON, and it is left out",
        serde_json::from_str::<Value>(text),
    ) else {
        return;
    };
    if let Some(id) = v.get("id").and_then(Value::as_u64) {
        if let Some(tx) = lock(&inner.pending).remove(&id) {
            let r = match v.get("error") {
                Some(e) => Err(e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("error")
                    .to_string()),
                None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
            };
            nobody_waits(tx.send(r));
        } else {
            cancel_answered(inner, id, v.get("error"));
        }
    } else if let Some(m) = v.get("method").and_then(Value::as_str) {
        if GONE_EVENTS.contains(&m) {
            mark_gone(inner, v.get("params").unwrap_or(&Value::Null));
        }
        let tracked = track_download(inner, m, v.get("params").unwrap_or(&Value::Null));
        if !kept(m, v.get("params")) {
            if tracked {
                inner.cv.notify_all();
            }
            return;
        }
        let mut g = lock(&inner.events);
        g.seq += 1;
        let seq = g.seq;
        g.log.push_back((
            seq,
            Event {
                method: m.to_string(),
                session: v
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                params: v.get("params").cloned().unwrap_or(Value::Null),
            },
        ));
        if g.log.len() > MAX_EVENTS {
            g.log.pop_front();
        }
        drop(g);
        inner.cv.notify_all();
    }
}

/// The answer to a `Browser.cancelDownload`. Chrome refuses one with this message when it has no such download any more: the
/// download ended, so it counts as ended although no event said so. Any other refusal leaves it in progress.
fn cancel_answered(inner: &Inner, id: u64, error: Option<&Value>) {
    let mut g = lock(&inner.events);
    let Some(guid) = g.cancels.remove(&id) else {
        return;
    };
    let Some(error) = error else { return };
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    log::info!("The browser refused to cancel the download {guid}: {message}");
    if message.contains("No download item found") {
        g.downloads.remove(&guid);
        g.asked.remove(&guid);
        drop(g);
        inner.cv.notify_all();
    }
}

/// Keeps [`Events::downloads`] current from a browser event; true when it changed.
fn track_download(inner: &Inner, method: &str, params: &Value) -> bool {
    let Some(guid) = params.get("guid").and_then(Value::as_str) else {
        return false;
    };
    let mut g = lock(&inner.events);
    match method {
        "Browser.downloadWillBegin" if g.downloads.len() < MAX_DOWNLOADS => {
            log::debug!("A download began: {guid}");
            g.begun += 1;
            g.downloads.insert(guid.to_string())
        }
        "Browser.downloadWillBegin" => {
            log::warn!(
                "A download began past the {MAX_DOWNLOADS} the connection tracks and is not tracked: {guid}"
            );
            false
        }
        "Browser.downloadProgress" => match params.get("state").and_then(Value::as_str) {
            Some("inProgress") | None => false,
            Some(state) => {
                let ended = g.downloads.remove(guid);
                g.asked.remove(guid);
                if ended {
                    log::debug!("A download ended ({state}): {guid}");
                }
                ended
            }
        },
        _ => false,
    }
}

fn mark_gone(inner: &Inner, params: &Value) {
    let ids: HashSet<&str> = ["sessionId", "targetId"]
        .iter()
        .filter_map(|k| params.get(*k).and_then(Value::as_str))
        .collect();
    let mut w = lock(&inner.watched);
    for id in ids {
        if let Some(gone) = w.get_mut(id) {
            *gone = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first look (one per second of the wait) at which `watch`'s detector says something other than alive, for a browser whose
    /// DevTools stay silent and whose progress is `progress(second)`; `None` when it never does within `until_s`.
    fn first_verdict_s(
        watch: &Watch,
        until_s: u64,
        progress: impl Fn(u64) -> Progress,
    ) -> Option<(u64, Verdict)> {
        let mut hang = watch.hang_watch();
        (0..=until_s).find_map(
            |s| match hang.observe(s * 1_000_000, 0, || Some(progress(s))) {
                Verdict::Alive | Verdict::NotMeasured => None,
                v => Some((s, v)),
            },
        )
    }

    const STILL: Progress = Progress {
        cpu_micros: 9,
        io_bytes: 4,
    };

    /// A working browser is left alone until its limits, and ended at them: the limits are the watch's (browser_watch's default is
    /// [`paddock_proc::STALL`] and [`paddock_proc::SPIN`]), never nil.
    #[test]
    fn the_default_watch_ends_a_silent_idle_browser_at_the_stall_and_a_spinning_one_at_the_spin() {
        let w = Watch::default();
        let stall = paddock_proc::STALL.as_secs();
        let (at, v) =
            first_verdict_s(&w, stall * 2, |_| STILL).expect("a silent idle browser is hung");
        assert!(
            matches!(v, Verdict::Hung(_)) && (stall..=stall + 2).contains(&at),
            "{at} {v:?}"
        );
        let spin = paddock_proc::SPIN.as_secs();
        let (at, v) = first_verdict_s(&w, spin * 2, |s| Progress {
            cpu_micros: s,
            io_bytes: 4,
        })
        .expect("a spinning browser is ended");
        assert!(
            matches!(v, Verdict::Spinning(_)) && (spin..=spin + 2).contains(&at),
            "{at} {v:?}"
        );
    }

    /// A watch built with its own limits uses them (the stall and the spin are not fixed in the wait).
    #[test]
    fn a_watch_passes_its_own_limits_to_the_detector() {
        let w = Watch {
            stall: Duration::from_secs(10),
            spin: Duration::from_secs(20),
            ..Watch::default()
        };
        let (at, v) = first_verdict_s(&w, 100, |_| STILL).expect("hung");
        assert!(
            matches!(v, Verdict::Hung(_)) && (10..=12).contains(&at),
            "{at} {v:?}"
        );
        let (at, v) = first_verdict_s(&w, 100, |s| Progress {
            cpu_micros: s,
            io_bytes: 4,
        })
        .expect("spinning");
        assert!(
            matches!(v, Verdict::Spinning(_)) && (20..=22).contains(&at),
            "{at} {v:?}"
        );
    }

    /// A DevTools-like WebSocket server on loopback: accepts one client and hands its socket to `serve`.
    fn serve_one(
        serve: impl FnOnce(tungstenite::WebSocket<TcpStream>) + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve(tungstenite::accept(s).unwrap());
        });
        (port, h)
    }

    /// Microsoft's Winsock documentation for `SO_RCVTIMEO` (read 2026-11-28, learn.microsoft.com, "Socket options"):
    /// "If a blocking receive call times out, the connection is in an indeterminate state and should be closed." The
    /// connection polled its socket with a 20 ms receive timeout and kept using it, so on Windows a poll that raced a
    /// reply could lose bytes and end the connection (`Error::Closed`, `real_browser::a_new_tab_loads_a_page_at_once`,
    /// CI run 9276). The mechanism: no receive timeout is ever set.
    #[test]
    fn the_socket_has_no_receive_timeout() {
        let (port, server) = serve_one(|mut ws| {
            let _ = ws.read();
        });
        let conn = Connection::connect(port, "/").unwrap();
        assert_eq!(conn.socket.read_timeout().unwrap(), None);
        drop(conn);
        server.join().unwrap();
    }

    /// A frame that arrives in pieces is read whole, and a reply is matched to its command: the reader waits on the socket
    /// for as long as it takes (no poll of its own to race the bytes).
    #[test]
    fn a_frame_written_in_pieces_is_read_whole_and_a_command_gets_its_reply() {
        use std::io::Write;
        let (port, server) = serve_one(|mut ws| {
            let Ok(Message::Text(cmd)) = ws.read() else {
                panic!("the client sends its command first");
            };
            let id = serde_json::from_str::<Value>(cmd.as_str()).unwrap()["id"].clone();
            let event = json!({"method": "Page.loadEventFired", "params": {}, "sessionId": "S1"})
                .to_string();
            let reply = json!({"id": id, "result": {"ok": true}}).to_string();
            // Unmasked text frames (a server's), each written in three pieces, each flushed on its own.
            let raw = ws.get_mut();
            for payload in [event, reply] {
                let mut frame = vec![0x81, payload.len() as u8];
                frame.extend_from_slice(payload.as_bytes());
                for part in frame.chunks(frame.len() / 3 + 1) {
                    raw.write_all(part).unwrap();
                    raw.flush().unwrap();
                }
            }
            let _ = ws.read();
        });
        let conn = Connection::connect(port, "/").unwrap();
        let mark = conn.mark();
        let reply = conn
            .call(None, "Test.command", json!({}), Duration::from_secs(30))
            .unwrap();
        assert_eq!(reply["ok"], true);
        let seen = conn.wait_event(mark, Duration::from_secs(30), |e| {
            e.method == "Page.loadEventFired" && e.session.as_deref() == Some("S1")
        });
        assert!(seen.is_some(), "the event cut in pieces arrived whole");
        drop(conn);
        server.join().unwrap();
    }

    /// The connection ends when the browser closes it: pending commands fail with `Closed` at once and later ones too.
    #[test]
    fn a_connection_the_browser_closes_ends_what_is_pending() {
        let (port, server) = serve_one(|mut ws| {
            let _ = ws.read();
            let _ = ws.close(None);
            while ws.read().is_ok() {}
        });
        let conn = Connection::connect(port, "/").unwrap();
        let r = conn.call(None, "Test.command", json!({}), Duration::from_secs(30));
        assert!(matches!(r, Err(Error::Closed)), "{r:?}");
        assert!(matches!(
            conn.send(None, "Test.later", json!({})),
            Err(Error::Closed)
        ));
        drop(conn);
        server.join().unwrap();
    }

    fn inner() -> Inner {
        Inner {
            received: AtomicU64::new(0),
            download_waits: AtomicU64::new(0),
            expired_us: AtomicU64::new(0),
            watch: Mutex::new(Watch::default()),
            pending: Mutex::new(HashMap::new()),
            events: Mutex::new(Events::default()),
            cv: Condvar::new(),
            closed: AtomicBool::new(false),
            watched: Mutex::new(HashMap::new()),
        }
    }

    #[test]
    fn a_watched_session_or_target_is_gone_once_the_browser_says_so() {
        let i = inner();
        lock(&i.watched).insert("S1".into(), false);
        lock(&i.watched).insert("T1".into(), false);
        dispatch(
            &i,
            r#"{"method":"Target.detachedFromTarget","params":{"sessionId":"OTHER","targetId":"T9"}}"#,
        );
        assert!(!lock(&i.watched)["S1"], "another page closing is not ours");
        dispatch(
            &i,
            r#"{"method":"Target.detachedFromTarget","params":{"sessionId":"S1","targetId":"T1"}}"#,
        );
        assert!(lock(&i.watched)["S1"] && lock(&i.watched)["T1"]);
        assert!(
            !lock(&i.watched).contains_key("T9"),
            "unwatched ids are not kept"
        );
    }

    #[test]
    fn only_documents_network_events_are_logged() {
        let i = inner();
        for t in [
            r#"{"method":"Network.loadingFailed","params":{"type":"Document","canceled":true}}"#,
            r#"{"method":"Network.loadingFailed","params":{"type":"Script"}}"#,
            r#"{"method":"Network.dataReceived","params":{}}"#,
            r#"{"method":"Network.requestWillBeSentExtraInfo"}"#,
            r#"{"method":"Page.frameNavigated","params":{}}"#,
        ] {
            dispatch(&i, t);
        }
        let g = lock(&i.events);
        let kept: Vec<&str> = g.log.iter().map(|(_, e)| e.method.as_str()).collect();
        assert_eq!(kept, ["Network.loadingFailed", "Page.frameNavigated"]);
        assert_eq!(g.log[0].1.params["type"], "Document");
    }

    /// Regression (review P2): a connection that ends while a waiter is between its look and its wait must not wake before the wait
    /// starts. The waiter holds the events lock from one to the other (this test holds it), so the wake-up has to wait for it.
    #[test]
    fn the_wake_up_of_a_lost_connection_waits_for_a_waiter_that_is_about_to_wait() {
        let i = Arc::new(inner());
        let about_to_wait = lock(&i.events);
        let (woke, seen) = channel();
        let ending = std::thread::spawn({
            let i = i.clone();
            move || {
                wake(&i);
                let _ = woke.send(());
            }
        });
        // conformance: expiry-under-test — the wake-up must not come while the lock is held
        let early = seen.recv_timeout(Duration::from_millis(200));
        assert!(
            early.is_err(),
            "the wake-up came before the wait and is lost"
        );
        drop(about_to_wait);
        ending.join().unwrap();
    }

    /// A refused cancel ends the download only when the browser says that it has no such download.
    #[test]
    fn only_a_missing_download_item_makes_a_refused_cancel_an_end() {
        for (message, left) in [
            ("No download item found for the given GUID", 0),
            ("Not allowed", 1),
        ] {
            let i = inner();
            dispatch(
                &i,
                r#"{"method":"Browser.downloadWillBegin","params":{"guid":"G1"}}"#,
            );
            lock(&i.events).cancels.insert(7, "G1".into());
            dispatch(
                &i,
                &json!({"id": 7, "error": {"code": -32602, "message": message}}).to_string(),
            );
            let g = lock(&i.events);
            assert_eq!((g.downloads.len(), g.cancels.len()), (left, 0), "{message}");
        }
    }

    /// A download is in progress from the browser's `Browser.downloadWillBegin` until a `Browser.downloadProgress` that is
    /// not `inProgress`, whatever the bounded log has dropped meanwhile.
    #[test]
    fn a_download_is_in_progress_until_the_browser_reports_it_ended() {
        let i = inner();
        dispatch(
            &i,
            r#"{"method":"Browser.downloadWillBegin","params":{"guid":"G1","url":"http://a.test/z.zip"}}"#,
        );
        dispatch(
            &i,
            r#"{"method":"Browser.downloadWillBegin","params":{"guid":"G2","url":"http://a.test/y.zip"}}"#,
        );
        dispatch(
            &i,
            r#"{"method":"Browser.downloadProgress","params":{"guid":"G1","state":"inProgress"}}"#,
        );
        for n in 0..MAX_EVENTS + 1 {
            dispatch(
                &i,
                &format!(r#"{{"method":"Debug.event","params":{{"n":{n}}}}}"#),
            );
        }
        assert_eq!(
            lock(&i.events).downloads.iter().collect::<Vec<_>>(),
            ["G1", "G2"]
        );
        dispatch(
            &i,
            r#"{"method":"Browser.downloadProgress","params":{"guid":"G1","state":"canceled"}}"#,
        );
        dispatch(
            &i,
            r#"{"method":"Browser.downloadProgress","params":{"guid":"G2","state":"completed"}}"#,
        );
        assert!(lock(&i.events).downloads.is_empty());
    }

    #[test]
    fn a_destroyed_or_crashed_target_is_gone() {
        for m in ["Target.targetDestroyed", "Target.targetCrashed"] {
            let i = inner();
            lock(&i.watched).insert("T1".into(), false);
            dispatch(
                &i,
                &format!(r#"{{"method":"{m}","params":{{"targetId":"T1"}}}}"#),
            );
            assert!(lock(&i.watched)["T1"], "{m}");
        }
    }
}
