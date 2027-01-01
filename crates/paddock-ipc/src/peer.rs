//! One connection between two processes after the handshake: either side calls the other with [`Peer::call`] (one
//! answer) or [`Peer::stream`] (items with credits, then one answer), sends events with [`Peer::push`], and answers the
//! other side's calls with its [`Handler`]. Debrief's peer (calls both ways, streams, credits, cancel) on threads, plus
//! Dyno's pushes; no async runtime.
//!
//! Threads: a reader dispatches incoming frames (answers to waiting callers, calls to a thread per call, pushes to the
//! push thread) and never blocks on them, so a handler may call back into the other side; a writer sends queued frames.
//!
//! Failure semantics: a typed error is [`IpcError::Remote`] (the other side is fine); a broken connection is
//! [`IpcError::Closed`]; a deadline the callee ignored (it did not end the call within [`PeerOptions::cancel_grace`] after
//! the cancel) is [`IpcError::Timeout`]; one frame over the limit fails that call only ([`IpcError::TooLarge`], or a
//! `tooLarge` failure the other side receives); a frame that breaks the protocol (garbled, a repeated handshake, more
//! items than credits, a length beyond any limit) closes the connection and every call on it fails.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::endlog::{ConnId, EndCode, Phase};
use crate::error::{IpcError, ProtocolError, RemoteError, codes, panic_message};
use crate::frame::{self, Frame, FrameError, FrameHead, FrameKind, FrameLimit};
use crate::handshake::Connection;
use crate::identity::{PeerError, PeerSource, RawPeer};
use crate::slot::{CallSlot, SlotSender, slot};
use crate::writeq::{Out, Push, WriteQueue};
use paddock_jobs::time::{Clock, Deadline, SystemClock};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// How long a callee has to end a call after a cancel before the call counts as hung.
pub const CANCEL_GRACE: Duration = Duration::from_secs(2);
/// Items a stream may have in flight before the caller grants more (see [`Peer::stream`]).
pub const DEFAULT_CREDIT: u32 = 4;

/// Answers the other side's calls. Runs on a thread per call; a panic is contained and answered with [`codes::PANIC`].
///
/// A handler that lets only some accounts do something asks who is calling, for each such call:
/// [`caller_of`](crate::caller_of)`(ctx.peer(), &rule)`. Its error says that the caller isn't known, and then the answer is no.
/// `is_admin()` is on Windows also yes for an administrator's program without raised rights. For a change that needs raised rights,
/// ask there for `elevated() == Some(true)`.
pub trait Handler: Send + Sync + 'static {
    /// The answer to `body`, or a typed failure.
    fn call(&self, ctx: &CallCtx, body: &[u8]) -> Result<Vec<u8>, RemoteError>;
}

/// A handler that refuses every call (the side that only calls).
pub struct NoCalls;

impl Handler for NoCalls {
    fn call(&self, _ctx: &CallCtx, _body: &[u8]) -> Result<Vec<u8>, RemoteError> {
        Err(RemoteError::new(
            codes::UNIMPLEMENTED,
            "this side answers no calls",
        ))
    }
}

impl<F> Handler for F
where
    F: Fn(&CallCtx, &[u8]) -> Result<Vec<u8>, RemoteError> + Send + Sync + 'static,
{
    fn call(&self, ctx: &CallCtx, body: &[u8]) -> Result<Vec<u8>, RemoteError> {
        self(ctx, body)
    }
}

/// A handler over typed requests and replies (postcard): a request that does not decode is [`codes::INVALID`].
pub fn typed<Req, Rep, F>(f: F) -> impl Handler
where
    Req: DeserializeOwned,
    Rep: Serialize,
    F: Fn(&CallCtx, Req) -> Result<Rep, RemoteError> + Send + Sync + 'static,
{
    move |ctx: &CallCtx, body: &[u8]| -> Result<Vec<u8>, RemoteError> {
        encode_reply(&f(ctx, decode_request(body)?)?)
    }
}

type PushFn = Arc<dyn Fn(Vec<u8>) + Send + Sync>;

/// How a peer runs.
#[derive(Clone)]
pub struct PeerOptions {
    /// Names the other side in messages ("plugin \"x\"", "the agent").
    pub label: String,
    /// Calls of the other side handled at once; more wait in [`PeerOptions::call_queue`], and past that are refused with
    /// [`codes::BUSY`].
    pub max_concurrent_calls: usize,
    /// Calls over [`PeerOptions::max_concurrent_calls`] that wait their turn, first come first served (0: none wait, they
    /// are refused at once). A waiting call can be cancelled and ends with the connection.
    pub call_queue: usize,
    /// The most request bytes that wait in the call queue at once; a call that would exceed it is refused with
    /// [`codes::BUSY`] (default 16 MiB, the default frame limit, so one connection cannot park an unbounded amount).
    pub call_queue_bytes: usize,
    /// Frames this side has queued for its writer thread; a full queue blocks the sender (IP1 item 2). Default 256. The
    /// reader thread's control frames (refusals, cancels) get a reserve beyond it of `max_concurrent_calls + call_queue + 16`
    /// frames, so a queue that is merely full does not close the link.
    pub write_queue: usize,
    /// The bytes of those frames; one frame larger than this goes in when the queue is empty. Default 32 MiB, twice the
    /// default frame limit, so a connection whose peer stops reading holds a bounded amount of memory.
    pub write_queue_bytes: usize,
    /// How long a sender waits for room in a full write queue, on [`PeerOptions::clock`], before its call fails with
    /// [`IpcError::Timeout`] (the other side stopped reading). Default 30 s.
    pub write_stall: Duration,
    /// How long a callee has to end a call after a cancel ([`CANCEL_GRACE`]).
    pub cancel_grace: Duration,
    /// Pushes waiting for the push callback; newer ones are dropped and counted when it falls behind.
    pub push_queue: usize,
    /// The clock call timeouts and the cancel grace run on (a `FakeClock` in tests).
    pub clock: Arc<dyn Clock>,
    on_push: Option<PushFn>,
}

impl fmt::Debug for PeerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerOptions")
            .field("label", &self.label)
            .field("max_concurrent_calls", &self.max_concurrent_calls)
            .field("call_queue", &self.call_queue)
            .field("call_queue_bytes", &self.call_queue_bytes)
            .field("write_queue", &self.write_queue)
            .field("write_queue_bytes", &self.write_queue_bytes)
            .field("write_stall", &self.write_stall)
            .field("cancel_grace", &self.cancel_grace)
            .field("push_queue", &self.push_queue)
            .field("on_push", &self.on_push.is_some())
            .finish()
    }
}

impl PeerOptions {
    /// 64 concurrent calls, [`CANCEL_GRACE`], a push queue of 64 and pushes ignored.
    pub fn new(label: impl Into<String>) -> PeerOptions {
        PeerOptions {
            label: label.into(),
            max_concurrent_calls: 64,
            call_queue: 0,
            call_queue_bytes: 16 << 20,
            write_queue: 256,
            write_queue_bytes: 32 << 20,
            write_stall: Duration::from_secs(30),
            cancel_grace: CANCEL_GRACE,
            push_queue: 64,
            clock: Arc::new(SystemClock),
            on_push: None,
        }
    }

    /// Calls `f` for every push, in order, on a thread of its own (a panic in it is contained).
    pub fn on_push(mut self, f: impl Fn(Vec<u8>) + Send + Sync + 'static) -> PeerOptions {
        self.on_push = Some(Arc::new(f));
        self
    }
}

/// What a call's caller receives.
enum Event {
    Item(Vec<u8>),
    Reply(Vec<u8>),
    Fail(RemoteError),
    Closed(IpcError),
}

/// A call this side made and is waiting for: the answering end of its completion slot (ADR 0106) and its stream credits.
/// Dropped without an end (taken out by a close that then failed), it logs that once and ends the call with the close's
/// recorded reason (ER-27); a call its own caller gave up is [`Pending::abandon`]ed instead.
struct Pending {
    tx: SlotSender<Event>,
    id: u64,
    /// The peer, for its label and its close reason when the call has to be ended on drop (weak: the map is the peer's).
    peer: Weak<Inner>,
    streams: bool,
    granted: u64,
    received: u64,
}

impl Pending {
    /// Puts `event` in the call's slot; an item keeps the call open, anything else ends it. An event after the end (a late
    /// answer after a close) is dropped.
    fn post(&self, event: Event) {
        let last = !matches!(event, Event::Item(_));
        #[expect(
            clippy::let_underscore_untyped,
            reason = "false only for an event after the call's end, which has no reader by design (one completion)"
        )]
        let _ = self.tx.post(event, last);
    }

    /// Ends a call its own caller gave up (timed out, dropped its stream, could not send it): nobody reads its slot.
    fn abandon(self) {
        self.tx.abandon();
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.tx.is_ended() {
            return;
        }
        // Only a close that took the call out and then failed gets here: say so, and end the call with that close's reason.
        let (label, why) = match self.peer.upgrade() {
            Some(inner) => (inner.opts.label.clone(), recorded_reason(&inner)),
            None => (String::from("a peer that is gone"), None),
        };
        let why = why.unwrap_or_else(|| IpcError::Closed(GONE.into()));
        let line = format!(
            "{label}: call {} was taken out by a close that did not put its end; it ends with the close's reason: {why}",
            self.id
        );
        #[cfg(test)]
        lock(&tests::DROPPED_ENDS).push(line.clone());
        log::warn!("{line}");
        self.post(Event::Closed(why));
    }
}

/// The reason a close recorded (once it started), read without a `Peer`.
fn recorded_reason(inner: &Inner) -> Option<IpcError> {
    match &*lock(&inner.closed) {
        Closing::Started(why) | Closing::Done(why) => Some(why.clone()),
        Closing::Open => None,
    }
}

/// The end a dropped [`Pending`] puts: its connection is gone.
fn gone_event() -> Event {
    Event::Closed(IpcError::Closed(GONE.into()))
}

/// A call of the other side this side is handling.
struct Served {
    state: Mutex<ServedState>,
    cv: Condvar,
}

struct ServedState {
    credit: u64,
    streams: bool,
    cancelled: bool,
}

struct Inner {
    id: u64,
    /// When the peer started, for the end line's `open_ms`.
    started: std::time::Instant,
    opts: PeerOptions,
    limit: FrameLimit,
    peer_pid: Option<u32>,
    out: WriteQueue,
    closer: crate::endpoint::Closer,
    pending: Mutex<HashMap<u64, Pending>>,
    served: Mutex<HashMap<u64, Arc<Served>>>,
    /// Running calls and the calls waiting for a free slot (lock before `served`).
    gate: Mutex<Gate>,
    next: AtomicU64,
    dropped_pushes: AtomicU64,
    closed: Mutex<Closing>,
    /// Signalled when the close is done.
    closed_cv: Condvar,
    /// Run once, after the close is reported done ([`Peer::when_closed`]); taken by `report_done` (lock after `closed`).
    close_watchers: Mutex<Vec<CloseWatcher>>,
    /// A test's look at the peer at the end of `mark_closed`, on whichever thread closed it: after the served calls were
    /// cancelled and the close was reported done (so `wait_closed` can return before it runs).
    #[cfg(test)]
    after_cancel: Mutex<Option<tests::Hook>>,
    /// A test's look at the peer while a close is under way: its reason taken, its calls not yet ended. It must not close the
    /// peer: a close from the closing thread would wait for itself.
    #[cfg(test)]
    while_closing: Mutex<Option<tests::Hook>>,
    /// A test's look at the closing thread after it recorded its reason, before it shuts the outgoing queue.
    #[cfg(test)]
    before_shut: Mutex<Option<tests::Hook>>,
    /// A test's look at a second closer as it starts waiting for the close under way (runs with the close state locked).
    #[cfg(test)]
    close_waits: Mutex<Option<tests::Hook>>,
    /// A test's look at the closing thread after the pending calls left the map, before their end is posted to them.
    #[cfg(test)]
    after_drain: Mutex<Option<tests::Hook>>,
    /// A test's look at a caller that has sent its call and is about to wait on its slot.
    #[cfg(test)]
    before_wait: Mutex<Option<tests::Hook>>,
}

/// How far the connection has closed.
#[derive(Clone)]
enum Closing {
    Open,
    /// One closer took the reason and is ending the calls; every other closer waits until it is done.
    Started(IpcError),
    /// Closed, every call ended: the only state `closed`, `is_closed` and `wait_closed` report as closed (a close seen
    /// earlier let another closer return while a queued call could still start).
    Done(IpcError),
}

impl Closing {
    fn done(&self) -> Option<&IpcError> {
        match self {
            Closing::Done(why) => Some(why),
            Closing::Open | Closing::Started(_) => None,
        }
    }
}

/// Reports a started close done when dropped: at its end, or when ending the calls unwinds.
struct DoneOnDrop<'a> {
    peer: &'a Peer,
    why: Option<IpcError>,
}

impl Drop for DoneOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(why) = self.why.take() {
            self.peer.report_done(why);
        }
    }
}

/// Code a peer's owner runs once its close is done ([`Peer::when_closed`]).
pub(crate) type CloseWatcher = Box<dyn FnOnce() + Send>;

/// The calls running now and those waiting for a slot.
#[derive(Default)]
struct Gate {
    running: usize,
    /// Request bytes waiting in `waiting`.
    queued_bytes: usize,
    waiting: std::collections::VecDeque<(u64, Vec<u8>, Arc<Served>)>,
}

static NEXT_PEER: AtomicU64 = AtomicU64::new(1);
/// Why a call ended when its connection went without saying why (not expected: every close posts its reason).
/// Frames the reader thread's control frames may use beyond the write queue's bound, on top of one per call the peer runs or
/// queues (see [`PeerOptions::write_queue`]).
const CONTROL_RESERVE: usize = 16;

const GONE: &str = "the connection is gone";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every guarded value here stays consistent if a holder panicked.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A live connection (cheap to clone). Dropping a clone does not close it: call [`Peer::close`], or it closes when the
/// other side goes away.
#[derive(Clone)]
pub struct Peer {
    inner: Arc<Inner>,
}

impl fmt::Debug for Peer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Peer")
            .field("label", &self.inner.opts.label)
            .finish()
    }
}

#[cfg(test)]
thread_local! {
    /// A test's seam: the next `spawn` on this thread fails as if the OS had no thread left.
    static FAIL_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), IpcError> {
    #[cfg(test)]
    if FAIL_SPAWN.with(|f| f.replace(false)) {
        return Err(IpcError::Spawn(
            "cannot start an IPC thread: test seam".into(),
        ));
    }
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(drop)
        .map_err(|e| IpcError::Spawn(format!("cannot start an IPC thread: {e}")))
}

impl Peer {
    /// Starts the reader, the writer and (with a push callback) the push thread on an authenticated connection.
    pub fn start(
        conn: Connection,
        handler: Arc<dyn Handler>,
        opts: PeerOptions,
    ) -> Result<Peer, IpcError> {
        let writer = match conn.stream.try_clone() {
            Ok(w) => w,
            Err(e) => {
                let e = IpcError::from(e);
                crate::endlog::log_end(&crate::endlog::End {
                    detail: &e.to_string(),
                    ..crate::endlog::End::new(
                        crate::endlog::next_accept_id(),
                        &opts.label,
                        Phase::Hello,
                        EndCode::Internal,
                    )
                });
                return Err(e);
            }
        };
        Self::start_with_writer(conn, handler, opts, writer)
    }

    /// [`Peer::start`] with the stream the writer thread writes to given (a test stands in a writer that fails while the
    /// reader is still reading).
    pub(crate) fn start_with_writer(
        conn: Connection,
        handler: Arc<dyn Handler>,
        opts: PeerOptions,
        writer: impl Write + Send + 'static,
    ) -> Result<Peer, IpcError> {
        let (label, started) = (opts.label.clone(), std::time::Instant::now());
        let started_peer = Self::start_inner(conn, handler, opts, writer);
        // A peer that could not start never runs its reader, so nothing else logs its end: one line here (WP-7).
        if let Err(e) = &started_peer {
            crate::endlog::log_end(&crate::endlog::End {
                open_ms: started.elapsed().as_millis(),
                detail: &e.to_string(),
                ..crate::endlog::End::new(
                    crate::endlog::next_accept_id(),
                    &label,
                    Phase::Hello,
                    EndCode::Internal,
                )
            });
        }
        started_peer
    }

    fn start_inner(
        conn: Connection,
        handler: Arc<dyn Handler>,
        opts: PeerOptions,
        mut writer: impl Write + Send + 'static,
    ) -> Result<Peer, IpcError> {
        let peer_pid = conn.peer_pid();
        let mut reader = conn.stream;
        let closer = reader.closer()?;
        let (push_tx, push_rx) = mpsc::sync_channel::<Vec<u8>>(opts.push_queue.max(1));
        let on_push = opts.on_push.clone();
        let out = WriteQueue::new(
            opts.write_queue,
            opts.write_queue_bytes,
            opts.max_concurrent_calls
                .saturating_add(opts.call_queue)
                .saturating_add(CONTROL_RESERVE),
            opts.write_stall,
            opts.clock.clone(),
        );
        let peer = Peer {
            inner: Arc::new(Inner {
                id: NEXT_PEER.fetch_add(1, Ordering::Relaxed),
                started: std::time::Instant::now(),
                opts,
                limit: conn.limit,
                peer_pid,
                out,
                closer,
                pending: Mutex::new(HashMap::new()),
                served: Mutex::new(HashMap::new()),
                gate: Mutex::new(Gate::default()),
                next: AtomicU64::new(1),
                dropped_pushes: AtomicU64::new(0),
                closed: Mutex::new(Closing::Open),
                closed_cv: Condvar::new(),
                close_watchers: Mutex::new(Vec::new()),
                #[cfg(test)]
                after_cancel: Mutex::new(None),
                #[cfg(test)]
                while_closing: Mutex::new(None),
                #[cfg(test)]
                before_shut: Mutex::new(None),
                #[cfg(test)]
                close_waits: Mutex::new(None),
                #[cfg(test)]
                after_drain: Mutex::new(None),
                #[cfg(test)]
                before_wait: Mutex::new(None),
            }),
        };
        if let Some(f) = on_push {
            spawn("paddock-ipc-push", move || {
                // conformance: dropped-error — the error says that the reader has ended, and with it every push
                while let Ok(body) = push_rx.recv() {
                    if catch_unwind(AssertUnwindSafe(|| f(body))).is_err() {
                        paddock_proc::cleanup::report("a push handler", &"the handler panicked");
                    }
                }
            })?;
        }
        let w = peer.clone();
        spawn("paddock-ipc-writer", move || w.write_loop(&mut writer))?;
        let r = peer.clone();
        let pushes = r.inner.opts.on_push.is_some().then_some(push_tx);
        spawn("paddock-ipc-reader", move || {
            r.read_loop(&mut reader, &handler, pushes.as_ref())
        })?;
        Ok(peer)
    }

    /// This connection's number, unique in the process (subscriptions and logs key on it).
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// The label of the other side.
    pub fn label(&self) -> &str {
        &self.inner.opts.label
    }

    /// The largest frame this connection carries.
    pub fn limit(&self) -> FrameLimit {
        self.inner.limit
    }

    /// The other side's process id, when the handshake learned it (host side). Not an identity: see [`PeerSource`].
    pub fn peer_pid(&self) -> Option<u32> {
        self.inner.peer_pid
    }

    /// Why the connection is closed, if it is (once closed, every pending call has failed and every served call is cancelled).
    pub fn closed(&self) -> Option<IpcError> {
        lock(&self.inner.closed).done().cloned()
    }

    /// Whether the connection is closed: every pending call has failed and every served call is cancelled (a close still
    /// ending the calls is not closed yet).
    pub fn is_closed(&self) -> bool {
        self.closed().is_some()
    }

    /// Waits until the connection is closed, every call ended (at most `timeout`; `None`: as long as it takes); returns whether
    /// it is.
    pub fn wait_closed(&self, timeout: Option<Duration>) -> bool {
        let g = lock(&self.inner.closed);
        match timeout {
            None => {
                let _g = self
                    .inner
                    .closed_cv
                    .wait_while(g, |c| c.done().is_none())
                    .unwrap_or_else(|p| p.into_inner());
                true
            }
            Some(t) => {
                let (g, _) = self
                    .inner
                    .closed_cv
                    .wait_timeout_while(g, t, |c| c.done().is_none())
                    .unwrap_or_else(|p| p.into_inner());
                g.done().is_some()
            }
        }
    }

    /// Closes the connection: pending calls fail, served calls see a cancel, the other side sees the end of the stream.
    pub fn close(&self) {
        self.fail(
            EndCode::Stopping,
            IpcError::Closed(format!(
                "the connection to {} was closed by this side",
                self.label()
            )),
        );
    }

    /// Pushes this side dropped because its push callback fell behind.
    pub fn dropped_pushes(&self) -> u64 {
        self.inner.dropped_pushes.load(Ordering::Relaxed)
    }

    /// Records the reason, shuts the outgoing queue and ends every call, in that order; returns only when the close is done, also
    /// when another thread started it.
    ///
    /// The reason comes before the shut queue: that stops the writer, which shuts the socket, and the reader, reading the end, comes
    /// here too. Were the reason not recorded yet, the log and every caller would get the reader's ("the other side closed") for a
    /// close this side decided (CI run 11116). The queue shuts before the served calls are cancelled: one that answers its cancel at
    /// once must find it shut, or its "cancelled" answer reaches the caller before the end of the stream (CI run 7761, Windows).
    ///
    /// A second closer waits: had it returned once it saw the reason recorded, a call waiting in the queue could still start, as the
    /// first had not yet removed it. So the close is reported only when it is done.
    fn mark_closed(&self, code: EndCode, why: IpcError) {
        {
            let mut c = lock(&self.inner.closed);
            match &*c {
                Closing::Open => *c = Closing::Started(why.clone()),
                Closing::Started(_) => {
                    // Waits for the other closer, which takes no lock a closer may hold while it waits here.
                    #[cfg(test)]
                    if let Some(f) = lock(&self.inner.close_waits).as_ref() {
                        f(self);
                    }
                    drop(
                        self.inner
                            .closed_cv
                            .wait_while(c, |c| c.done().is_none())
                            .unwrap_or_else(|p| p.into_inner()),
                    );
                    return;
                }
                Closing::Done(_) => return,
            }
        }
        // Reports the close done even if ending the calls panics, so no other closer waits forever.
        let done = DoneOnDrop {
            peer: self,
            why: Some(why.clone()),
        };
        #[cfg(test)]
        if let Some(f) = lock(&self.inner.before_shut).as_ref() {
            f(self);
        }
        self.inner.out.shutdown();
        #[cfg(test)]
        if let Some(f) = lock(&self.inner.while_closing).as_ref() {
            f(self);
        }
        // Out of the maps first: a call no longer listed is never started from the queue and gets no reply.
        let pending: Vec<Pending> = lock(&self.inner.pending).drain().map(|(_, p)| p).collect();
        let served: Vec<Arc<Served>> = lock(&self.inner.served).drain().map(|(_, s)| s).collect();
        #[cfg(test)]
        if let Some(f) = lock(&self.inner.after_drain).as_ref() {
            f(self);
        }
        for s in &served {
            lock(&s.state).cancelled = true;
            s.cv.notify_all();
        }
        // The one end line of this connection (WP-7), written by the closer that took the reason.
        // No closing frame is written today, so the reason never reaches the peer (`reason=unsent`; WP-2 changes that).
        crate::endlog::log_end(&crate::endlog::End {
            detail: &why.to_string(),
            open_ms: self.inner.started.elapsed().as_millis(),
            pending: pending.len(),
            served: served.len(),
            ..crate::endlog::End::new(ConnId::Peer(self.inner.id), self.label(), Phase::Open, code)
        });
        drop(done);
        // After the close is reported: a caller woken by its failure finds the connection closed.
        for p in pending {
            p.post(Event::Closed(why.clone()));
        }
        #[cfg(test)]
        if let Some(f) = lock(&self.inner.after_cancel).as_ref() {
            f(self);
        }
    }

    /// Marks the close done and wakes the closers waiting for it, then runs the close watchers (no lock of this peer held).
    fn report_done(&self, why: IpcError) {
        *lock(&self.inner.closed) = Closing::Done(why);
        self.inner.closed_cv.notify_all();
        let watchers = std::mem::take(&mut *lock(&self.inner.close_watchers));
        for w in watchers {
            w();
        }
    }

    /// Runs `f` once when the close is done (at once, on this thread, if it already is): on the closing thread, with no lock
    /// of this peer held, so `f` may take its owner's locks. A watcher must not close a peer or wait for one.
    pub(crate) fn when_closed(&self, f: CloseWatcher) {
        {
            let closed = lock(&self.inner.closed);
            if closed.done().is_none() {
                // Under the close lock: `report_done` sets Done before it takes the watchers, so none is missed or run twice.
                lock(&self.inner.close_watchers).push(f);
                return;
            }
        }
        f();
    }

    /// Why the connection closed (every close records its reason first, so this is the reason while the close is under way too).
    fn closed_reason(&self) -> IpcError {
        recorded_reason(&self.inner).unwrap_or_else(|| IpcError::Closed(GONE.into()))
    }

    /// Sends a frame, waiting for room in the write queue for at most `limit` (a call's own timeout) or the stall.
    ///
    /// A stalled send is a frame dropped, and a connection that dropped a frame cannot go on (a lost reply leaves a caller
    /// waiting, a lost credit stalls a stream, a lost cancel keeps a callee running): it is closed with the reason, which
    /// fails every pending call, and the owner reconnects. Only a call's own limit running out fails just that call (the one exception, a timed-out call's cancel, closes the
    /// link in [`Peer::cancel`] too: the callee would run on unheard).
    fn send_within(&self, f: &Frame, limit: Option<Duration>) -> Result<(), IpcError> {
        let bytes = frame::encode(f, self.inner.limit).map_err(IpcError::from)?;
        match self.inner.out.push(bytes, limit) {
            Push::Queued => Ok(()),
            Push::Closed => Err(self.closed_reason()),
            Push::Expired => Err(IpcError::Timeout),
            Push::Stalled | Push::Full => Err(self.stalled()),
        }
    }

    fn send(&self, f: &Frame) -> Result<(), IpcError> {
        self.send_within(f, None)
    }

    /// Sends a frame from the reader thread, which must never wait for the writer (a full queue would stop it reading, and two
    /// full sides would wait for each other): no room means the other side stopped reading, and the connection closes.
    fn send_nowait(&self, f: &Frame) -> Result<(), IpcError> {
        let bytes = frame::encode(f, self.inner.limit).map_err(IpcError::from)?;
        match self.inner.out.try_push(bytes) {
            Push::Queued => Ok(()),
            Push::Closed => Err(self.closed_reason()),
            _ => {
                // Not time (nothing waited): even the reserve for control frames is used up.
                let (frames, _) = self.inner.out.queued();
                self.fail(
                    EndCode::Stalled,
                    IpcError::Closed(format!(
                        "{} had {frames} frames unread when a reply was due",
                        self.label()
                    )),
                );
                Err(IpcError::Timeout)
            }
        }
    }

    /// The other side is not reading: closes the connection with that reason and returns the error of the send.
    fn stalled(&self) -> IpcError {
        self.fail(
            EndCode::Stalled,
            IpcError::Closed(format!(
                "{} stopped reading for {} s",
                self.label(),
                self.inner.opts.write_stall.as_secs()
            )),
        );
        IpcError::Timeout
    }

    /// Closes the connection for `why`: the reason is recorded, the queue shuts (so whoever sees the close can no longer queue a
    /// frame), pending calls fail with the reason, and the socket closes. A close already under way keeps its own reason.
    fn fail(&self, code: EndCode, why: IpcError) {
        self.mark_closed(code, why);
        self.inner.closer.close();
    }

    fn begin(
        &self,
        body: Vec<u8>,
        credit: u32,
        limit: Option<Duration>,
    ) -> Result<(u64, CallSlot<Event>), IpcError> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (rx, tx) = slot(gone_event);
        lock(&self.inner.pending).insert(
            id,
            Pending {
                tx,
                id,
                peer: Arc::downgrade(&self.inner),
                streams: credit > 0,
                granted: u64::from(credit),
                received: 0,
            },
        );
        if let Err(e) = self.send_within(&Frame::Call { id, credit, body }, limit) {
            let given_up = lock(&self.inner.pending).remove(&id);
            if let Some(p) = given_up {
                p.abandon();
            }
            return Err(e);
        }
        Ok((id, rx))
    }

    fn cancel(&self, id: u64) {
        // Waits for room no longer than the callee's grace. A cancel that cannot be queued then is a frame dropped: the callee
        // would run on while the link looks healthy, so the connection closes like for any other dropped frame.
        let grace = self.inner.opts.cancel_grace;
        if self.send_within(&Frame::Cancel { id }, Some(grace)) == Err(IpcError::Timeout)
            && !self.is_closed()
        {
            self.fail(
                EndCode::Stalled,
                IpcError::Closed(format!(
                    "{} could not take the cancel of call {id} within {} s",
                    self.label(),
                    grace.as_secs()
                )),
            );
        }
    }

    /// The next event of a call, waiting at most `timeout` on the peer's clock (`None`: as long as it takes, which ends
    /// because a close or a dropped [`Pending`] always puts an end); `None` when the time passed first. The wait is on the
    /// call's own slot, never a look-up in the map, so an end put at any moment reaches it (ADR 0106, CI run 8214).
    fn wait_event(&self, rx: &CallSlot<Event>, timeout: Option<Duration>) -> Option<Event> {
        #[cfg(test)]
        if let Some(f) = lock(&self.inner.before_wait).as_ref() {
            f(self);
        }
        match timeout {
            None => Some(rx.take()),
            Some(t) => rx.take_within(&*self.inner.opts.clock, t, || {}),
        }
    }

    /// Calls the other side and waits for its answer (at most `timeout`; `None` waits as long as the connection lives).
    /// After the timeout a cancel is sent; a callee that does not end the call within [`PeerOptions::cancel_grace`], or
    /// that ends it with a cancellation, makes this [`IpcError::Timeout`]. A request over the frame limit fails at once
    /// with [`IpcError::TooLarge`] and nothing is sent.
    pub fn call(&self, body: Vec<u8>, timeout: Option<Duration>) -> Result<Vec<u8>, IpcError> {
        // One timeout for the whole call: the wait for room in `begin` counts against the wait for the answer.
        let deadline = timeout.map(|t| Deadline::after(self.inner.opts.clock.clone(), t));
        let (id, rx) = self.begin(body, 0, timeout)?;
        let left = deadline.as_ref().and_then(Deadline::remaining);
        let event = match self.wait_event(&rx, left) {
            Some(e) => e,
            None => {
                self.cancel(id);
                let late = self.wait_event(&rx, Some(self.inner.opts.cancel_grace));
                let given_up = lock(&self.inner.pending).remove(&id);
                if let Some(p) = given_up {
                    p.abandon();
                }
                return match late {
                    Some(Event::Reply(b)) => Ok(b),
                    Some(Event::Closed(e)) => Err(e),
                    _ => Err(IpcError::Timeout),
                };
            }
        };
        match event {
            Event::Reply(b) => Ok(b),
            Event::Fail(e) => Err(IpcError::Remote(e)),
            Event::Closed(e) => Err(e),
            // `deliver` refuses items for calls that do not stream before they get here.
            Event::Item(_) => Err(IpcError::Protocol(GONE.into())),
        }
    }

    /// [`Peer::call`] with a typed request and reply (postcard).
    pub fn request<Req: Serialize, Rep: DeserializeOwned>(
        &self,
        req: &Req,
        timeout: Option<Duration>,
    ) -> Result<Rep, IpcError> {
        let body = crate::wire::encode(req).map_err(IpcError::Protocol)?;
        let reply = self.call(body, timeout)?;
        crate::wire::decode(&reply)
            .map_err(|e| IpcError::Protocol(format!("{} answered with {e}", self.label())))
    }

    /// Starts a streamed call: the callee sends items (at most `credit` ahead of what this side took) and then one answer.
    pub fn stream(&self, body: Vec<u8>, credit: u32) -> Result<CallStream, IpcError> {
        let credit = credit.max(1);
        let (id, rx) = self.begin(body, credit, None)?;
        Ok(CallStream {
            peer: self.clone(),
            id,
            rx,
            window: credit,
            outstanding: credit,
            done: false,
        })
    }

    /// [`Peer::stream`] with a typed request.
    pub fn stream_request<Req: Serialize>(
        &self,
        req: &Req,
        credit: u32,
    ) -> Result<CallStream, IpcError> {
        let body = crate::wire::encode(req).map_err(IpcError::Protocol)?;
        self.stream(body, credit)
    }

    /// Sends an event the other side's push callback receives (no answer). An event over the frame limit fails here.
    pub fn push(&self, body: Vec<u8>) -> Result<(), IpcError> {
        self.send(&Frame::Push { body })
    }

    /// [`Peer::push`] with a typed event.
    pub fn push_value<T: Serialize>(&self, event: &T) -> Result<(), IpcError> {
        self.push(crate::wire::encode(event).map_err(IpcError::Protocol)?)
    }

    fn deliver(&self, id: u64, event: Event, last: bool) -> Result<(), IpcError> {
        let mut pending = lock(&self.inner.pending);
        let Some(p) = pending.get_mut(&id) else {
            // A late answer to a call that timed out or was cancelled.
            return Ok(());
        };
        if let Event::Item(_) = event {
            if !p.streams {
                let e = self.protocol_error(ProtocolError::ItemForNonStreamingCall);
                p.post(Event::Closed(e.clone()));
                return Err(e);
            }
            p.received += 1;
            if p.received > p.granted {
                return Err(self.protocol_error(ProtocolError::ItemWithoutCredit {
                    received: p.received,
                    granted: p.granted,
                }));
            }
        }
        p.post(event);
        if last {
            pending.remove(&id);
        }
        Ok(())
    }

    /// The connection-closing error for something the other side did that the protocol forbids.
    fn protocol_error(&self, e: ProtocolError) -> IpcError {
        IpcError::Protocol(format!("{} {e}", self.label()))
    }

    fn grant(&self, id: u64, n: u32) {
        match lock(&self.inner.pending).get_mut(&id) {
            Some(p) => p.granted += u64::from(n),
            None => return,
        }
        paddock_proc::cleanup::logged(
            "returning credit to the peer",
            self.send(&Frame::Credit { id, n }),
        );
    }

    /// Answers a call this side cannot run now with `busy`.
    fn refuse_call(&self, id: u64, message: &str) {
        paddock_proc::cleanup::logged(
            "refusing a call as busy",
            // Called by the reader thread: it never waits for the writer.
            self.send_nowait(&Frame::Fail {
                id,
                error: RemoteError::new(codes::BUSY, message),
            }),
        );
    }

    fn serve_call(
        &self,
        handler: &Arc<dyn Handler>,
        id: u64,
        credit: u32,
        body: Vec<u8>,
    ) -> Result<(), IpcError> {
        let opts = &self.inner.opts;
        let started_now = {
            let mut gate = lock(&self.inner.gate);
            let mut served = lock(&self.inner.served);
            // Ids of one side's calls are unique while the call lives (running or waiting): a repeat is a protocol
            // error, not a call to answer (the answer would be taken for the first call's).
            if served.contains_key(&id) {
                return Err(self.protocol_error(ProtocolError::RepeatedCallId { id }));
            }
            if served.len() >= opts.max_concurrent_calls.saturating_add(opts.call_queue) {
                drop(served);
                drop(gate);
                self.refuse_call(id, "too many calls are running; try again");
                return Ok(());
            }
            let call = Arc::new(Served {
                state: Mutex::new(ServedState {
                    credit: u64::from(credit),
                    streams: credit > 0,
                    cancelled: false,
                }),
                cv: Condvar::new(),
            });
            served.insert(id, call.clone());
            if gate.running < opts.max_concurrent_calls {
                gate.running += 1;
                Some(call)
            } else if gate.queued_bytes.saturating_add(body.len()) > opts.call_queue_bytes {
                served.remove(&id);
                drop(served);
                drop(gate);
                self.refuse_call(id, "too many calls are waiting; try again");
                return Ok(());
            } else {
                gate.queued_bytes += body.len();
                gate.waiting.push_back((id, body.clone(), call));
                None
            }
        };
        let Some(first) = started_now else {
            return Ok(());
        };
        let (peer, handler) = (self.clone(), handler.clone());
        let started = spawn("paddock-ipc-call", move || {
            let mut next = Some((id, body, first));
            while let Some((id, body, served)) = next {
                peer.run_call(&handler, id, body, served);
                next = peer.next_waiting();
            }
        });
        if let Err(e) = started {
            lock(&self.inner.served).remove(&id);
            lock(&self.inner.gate).running -= 1;
            self.refuse_call(id, &e.to_string());
        }
        Ok(())
    }

    /// The next waiting call that is still wanted (the connection did not end it); frees the slot when there is none.
    fn next_waiting(&self) -> Option<(u64, Vec<u8>, Arc<Served>)> {
        let mut gate = lock(&self.inner.gate);
        while let Some((id, body, served)) = gate.waiting.pop_front() {
            gate.queued_bytes -= body.len();
            if !lock(&self.inner.served).contains_key(&id) {
                continue;
            }
            // The caller gave up while the call waited: it is answered as cancelled and never runs.
            if lock(&served.state).cancelled {
                lock(&self.inner.served).remove(&id);
                paddock_proc::cleanup::logged(
                    "answering a cancelled call",
                    self.send(&Frame::Fail {
                        id,
                        error: CallCtx::cancelled_error(),
                    }),
                );
                continue;
            }
            return Some((id, body, served));
        }
        gate.running -= 1;
        None
    }

    fn run_call(&self, handler: &Arc<dyn Handler>, id: u64, body: Vec<u8>, served: Arc<Served>) {
        let ctx = CallCtx {
            peer: self.clone(),
            id,
            served,
        };
        let result =
            catch_unwind(AssertUnwindSafe(|| handler.call(&ctx, &body))).unwrap_or_else(|p| {
                Err(RemoteError::new(
                    codes::PANIC,
                    format!("it panicked: {}", panic_message(p.as_ref())),
                ))
            });
        lock(&self.inner.served).remove(&id);
        let reply = match result {
            Ok(body) => Frame::Reply { id, body },
            Err(error) => Frame::Fail { id, error },
        };
        if let Err(IpcError::TooLarge { len, max }) = self.send(&reply) {
            // The answer does not fit in a frame: this call fails, the connection stays.
            paddock_proc::cleanup::logged(
                "failing a call whose answer is too large",
                self.send(&Frame::Fail {
                    id,
                    error: RemoteError::new(
                        codes::TOO_LARGE,
                        format!(
                            "the answer could not be sent: {len} bytes exceed the limit of {max} bytes"
                        ),
                    ),
                }),
            );
        }
    }

    /// One frame over the limit was skipped: fail the call it belonged to, and nothing else.
    fn on_skipped(&self, len: usize, max: usize, head: Option<FrameHead>) -> Result<(), IpcError> {
        // An incoming frame over this side's limit is the other side's doing, never this side's request (IP1 item 1).
        let too_large = IpcError::ReplyTooLarge { len, max };
        match head {
            Some(FrameHead {
                kind: FrameKind::Call,
                id: Some(id),
            }) => {
                paddock_proc::cleanup::logged(
                    "failing a call whose request is too large",
                    self.send_nowait(&Frame::Fail {
                        id,
                        error: RemoteError::new(
                            codes::TOO_LARGE,
                            format!(
                                "the request of {len} bytes exceeds this side's limit of {max} bytes"
                            ),
                        ),
                    }),
                );
                Ok(())
            }
            Some(FrameHead {
                kind: FrameKind::Reply | FrameKind::Item | FrameKind::Fail,
                id: Some(id),
            }) => {
                let streams = lock(&self.inner.pending).remove(&id).map(|p| {
                    p.post(Event::Closed(too_large));
                    p.streams
                });
                if streams == Some(true) {
                    // On the reader thread: no waiting for the writer.
                    paddock_proc::cleanup::logged(
                        "cancelling a stream whose reply was too large",
                        self.send_nowait(&Frame::Cancel { id }),
                    );
                }
                Ok(())
            }
            Some(FrameHead {
                kind: FrameKind::Push,
                ..
            }) => {
                self.inner.dropped_pushes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            _ => Err(IpcError::Protocol(format!(
                "{}: {}",
                self.label(),
                FrameError::TooLarge { len, max }
            ))),
        }
    }

    fn on_frame(
        &self,
        handler: &Arc<dyn Handler>,
        pushes: Option<&mpsc::SyncSender<Vec<u8>>>,
        f: Frame,
    ) -> Result<(), IpcError> {
        match f {
            Frame::Call { id, credit, body } => self.serve_call(handler, id, credit, body),
            Frame::Reply { id, body } => self.deliver(id, Event::Reply(body), true),
            Frame::Item { id, body } => self.deliver(id, Event::Item(body), false),
            Frame::Fail { id, error } => self.deliver(id, Event::Fail(error), true),
            Frame::Cancel { id } => {
                if let Some(s) = lock(&self.inner.served).get(&id) {
                    lock(&s.state).cancelled = true;
                    s.cv.notify_all();
                }
                Ok(())
            }
            Frame::Credit { id, n } => {
                if let Some(s) = lock(&self.inner.served).get(&id) {
                    let mut st = lock(&s.state);
                    st.credit = st.credit.saturating_add(u64::from(n));
                    s.cv.notify_all();
                }
                Ok(())
            }
            Frame::Push { body } => {
                if let Some(tx) = pushes
                    && tx.try_send(body).is_err()
                {
                    self.inner.dropped_pushes.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
            Frame::Hello { .. } | Frame::Welcome { .. } => Err(IpcError::Protocol(format!(
                "{} repeated the handshake on an open connection",
                self.label()
            ))),
        }
    }

    fn write_loop(&self, w: &mut impl Write) {
        // `Out::Shutdown` ends the loop after everything queued before it.
        while let Out::Frame(bytes) = self.inner.out.pop() {
            if let Err(e) = w.write_all(&bytes) {
                self.fail(
                    EndCode::Closed,
                    IpcError::Closed(format!("the connection to {} broke ({e})", self.label())),
                );
                return;
            }
        }
        self.inner.closer.close();
    }

    fn read_loop(
        &self,
        r: &mut impl std::io::Read,
        handler: &Arc<dyn Handler>,
        pushes: Option<&mpsc::SyncSender<Vec<u8>>>,
    ) {
        let (code, why) = loop {
            let step = match frame::read_frame(r, self.inner.limit) {
                Ok(f) => self.on_frame(handler, pushes, f),
                Err(FrameError::Skipped { len, max, head }) => self.on_skipped(len, max, head),
                Err(FrameError::Closed) => {
                    break (
                        EndCode::Closed,
                        IpcError::Closed(format!("{} closed the connection", self.label())),
                    );
                }
                Err(FrameError::Io(e)) => {
                    break (
                        EndCode::Closed,
                        IpcError::Closed(format!("the connection to {} broke ({e})", self.label())),
                    );
                }
                Err(e) => {
                    break (
                        EndCode::Protocol,
                        IpcError::Protocol(format!("{}: {e}", self.label())),
                    );
                }
            };
            if let Err(e) = step {
                let code = match &e {
                    IpcError::Protocol(_) => EndCode::Protocol,
                    IpcError::Closed(_) => EndCode::Closed,
                    _ => EndCode::Internal,
                };
                break (code, e);
            }
        };
        self.fail(code, why);
    }
}

/// What a streamed call yields.
#[derive(Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// One item.
    Item(Vec<u8>),
    /// The call's answer; the stream is complete.
    Done(Vec<u8>),
    /// Nothing arrived within the timeout given to [`CallStream::next`]; the call is still running.
    Idle,
}

/// The caller's side of a streamed call. Dropping it before the end cancels the call.
pub struct CallStream {
    peer: Peer,
    id: u64,
    rx: CallSlot<Event>,
    window: u32,
    /// Items granted but not taken yet.
    outstanding: u32,
    done: bool,
}

impl CallStream {
    /// The next item or the answer, waiting at most `timeout` (`None`: as long as the connection lives).
    pub fn next(&mut self, timeout: Option<Duration>) -> Result<StreamEvent, IpcError> {
        if self.done {
            return Err(IpcError::Protocol("the stream is already complete".into()));
        }
        let Some(got) = self.peer.wait_event(&self.rx, timeout) else {
            return Ok(StreamEvent::Idle);
        };
        match got {
            Event::Item(b) => {
                self.outstanding = self.outstanding.saturating_sub(1);
                if self.outstanding <= self.window / 2 {
                    let n = self.window - self.outstanding;
                    self.outstanding = self.window;
                    self.peer.grant(self.id, n);
                }
                Ok(StreamEvent::Item(b))
            }
            Event::Reply(b) => {
                self.done = true;
                Ok(StreamEvent::Done(b))
            }
            Event::Fail(e) => {
                self.done = true;
                Err(IpcError::Remote(e))
            }
            Event::Closed(e) => {
                self.done = true;
                Err(e)
            }
        }
    }

    /// Asks the callee to stop; [`CallStream::next`] then yields its answer (usually a cancellation error).
    pub fn cancel(&mut self) {
        if !self.done {
            self.peer.cancel(self.id);
        }
    }

    /// Cancels and waits up to the peer's cancel grace for the callee to end the call; `Err(Timeout)` if it did not.
    pub fn cancel_and_wait(&mut self) -> Result<(), IpcError> {
        self.cancel();
        let grace = self.peer.inner.opts.cancel_grace;
        while !self.done {
            match self.next(Some(grace)) {
                Ok(StreamEvent::Idle) => return Err(IpcError::Timeout),
                Ok(_) | Err(IpcError::Remote(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Whether the answer (or a failure) arrived.
    pub fn is_done(&self) -> bool {
        self.done
    }
}

impl Drop for CallStream {
    fn drop(&mut self) {
        if !self.done {
            self.peer.cancel(self.id);
            let given_up = lock(&self.peer.inner.pending).remove(&self.id);
            if let Some(p) = given_up {
                p.abandon();
            }
        }
    }
}

impl PeerSource for Peer {
    /// Who is on the other end, read from the OS at each call. An error when the OS doesn't say, on Windows also on the side that
    /// connected and once the connection has ended.
    fn raw_peer(&self) -> Result<RawPeer, PeerError> {
        self.inner.closer.raw_peer()
    }
}

/// What a [`Handler`] gets for one call.
pub struct CallCtx {
    peer: Peer,
    id: u64,
    served: Arc<Served>,
}

impl CallCtx {
    /// The connection, to call back into the caller's side (e.g. to read a host file).
    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    /// Whether the caller cancelled the call (or the connection closed).
    pub fn is_cancelled(&self) -> bool {
        lock(&self.served.state).cancelled
    }

    /// A probe of [`CallCtx::is_cancelled`] that outlives the borrow, for work on other threads.
    pub fn cancel_probe(&self) -> CancelProbe {
        CancelProbe(self.served.clone())
    }

    /// The call as cancelled, for handlers that check [`CallCtx::is_cancelled`].
    pub fn cancelled_error() -> RemoteError {
        RemoteError::new(codes::CANCELLED, "the call was cancelled")
    }

    /// Sends one item of a streamed answer, waiting until the caller has granted credit for it. Fails when the call was
    /// cancelled, the connection closed, or the caller did not ask for a stream.
    pub fn send_item(&self, body: Vec<u8>) -> Result<(), RemoteError> {
        {
            let st = lock(&self.served.state);
            if !st.streams {
                return Err(RemoteError::new(
                    codes::INVALID,
                    "this call does not stream",
                ));
            }
            let mut st = self
                .served
                .cv
                .wait_while(st, |s| !s.cancelled && s.credit == 0)
                .unwrap_or_else(|p| p.into_inner());
            if st.cancelled {
                return Err(Self::cancelled_error());
            }
            st.credit -= 1;
        }
        self.peer
            .send(&Frame::Item { id: self.id, body })
            .map_err(|e| e.to_remote())
    }

    /// [`CallCtx::send_item`] with a typed item.
    pub fn send<T: Serialize>(&self, item: &T) -> Result<(), RemoteError> {
        let body = crate::wire::encode(item).map_err(|e| RemoteError::new(codes::INTERNAL, e))?;
        self.send_item(body)
    }
}

/// Whether a served call was cancelled (or its connection closed); see [`CallCtx::cancel_probe`].
#[derive(Clone)]
pub struct CancelProbe(Arc<Served>);

impl CancelProbe {
    /// Whether the call was cancelled.
    pub fn is_cancelled(&self) -> bool {
        lock(&self.0.state).cancelled
    }

    /// Blocks until the call is cancelled (or its connection closes).
    pub fn wait(&self) {
        let st = lock(&self.0.state);
        let _st = self
            .0
            .cv
            .wait_while(st, |s| !s.cancelled)
            .unwrap_or_else(|p| p.into_inner());
    }
}

/// Decodes a typed request for a handler; a body that does not decode is [`codes::INVALID`].
pub fn decode_request<T: DeserializeOwned>(body: &[u8]) -> Result<T, RemoteError> {
    crate::wire::decode(body).map_err(|e| RemoteError::new(codes::INVALID, e))
}

/// Encodes a typed reply for a handler.
pub fn encode_reply<T: Serialize>(reply: &T) -> Result<Vec<u8>, RemoteError> {
    crate::wire::encode(reply).map_err(|e| RemoteError::new(codes::INTERNAL, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint;

    /// A test's look at a peer from inside `mark_closed`.
    pub(super) type Hook = Box<dyn Fn(&Peer) + Send>;

    /// Installs a hook that runs on the closing thread (the caller's or the reader's, whichever wins `mark_closed`) at the end
    /// of `mark_closed`: the served calls cancelled and the close reported done (a test seam, per peer).
    fn on_closed(peer: &Peer, f: impl Fn(&Peer) + Send + 'static) {
        *lock(&peer.inner.after_cancel) = Some(Box::new(f));
    }

    /// Installs a hook that runs on the closing thread while the close is under way: after it took the reason, before it
    /// ended the pending and served calls (a test seam, per peer). The hook must not close the peer itself: that close would
    /// wait for the close it runs in.
    fn while_closing(peer: &Peer, f: impl Fn(&Peer) + Send + 'static) {
        *lock(&peer.inner.while_closing) = Some(Box::new(f));
    }

    /// Regression (a full paddock-ipc and paddock-mcp run in the Linux CI container, 2026-11-10, 1 of 336 failed:
    /// `closing_ends_calls_that_were_still_waiting_in_the_queue` saw a queued call run after `close`). A close was visible
    /// as soon as its reason was recorded, before it ended the calls. The caller's `close` shuts the write queue, the writer
    /// then shuts the socket, and the reader, reading the end, can record its close first; the caller's `close` found the
    /// connection closed and returned while the reader had not yet cancelled the calls waiting in the queue, so the next
    /// one ran. No closer, `is_closed` or `wait_closed` may see a close until its calls are ended.
    #[test]
    fn a_close_is_not_seen_until_it_has_ended_the_calls() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (tx, seen) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        while_closing(&peer, move |p| {
            let _ = lock(&tx).send((p.is_closed(), p.wait_closed(Some(Duration::ZERO))));
        });
        peer.close();
        // Whichever thread wins the close runs the seam; wait for it rather than assume it was this one.
        let seen = seen.recv_timeout(paddock_testkit::HANG_GUARD);
        assert_eq!(
            seen,
            Ok((false, false)),
            "(is_closed, wait_closed) inside the close: the close was visible before its calls were ended, so another \
             closer would return while a queued call could still start"
        );
        assert!(peer.is_closed() && peer.wait_closed(Some(Duration::ZERO)));
        drop(theirs);
    }

    /// A close watcher runs once, after the close is reported done (so it sees the peer closed); one added after the close
    /// runs at once. The link server's `wait_peers` is woken through it.
    #[test]
    fn a_close_watcher_runs_once_after_the_close_and_at_once_when_it_is_already_closed() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (tx, seen) = std::sync::mpsc::channel();
        let (p2, tx2) = (peer.clone(), tx.clone());
        peer.when_closed(Box::new(move || {
            let _ = tx2.send(("before", p2.is_closed()));
        }));
        assert!(seen.try_recv().is_err(), "a watcher ran before the close");
        drop(theirs);
        peer.close();
        assert_eq!(
            seen.recv_timeout(paddock_testkit::HANG_GUARD),
            Ok(("before", true))
        );
        let p3 = peer.clone();
        peer.when_closed(Box::new(move || {
            let _ = tx.send(("after", p3.is_closed()));
        }));
        assert_eq!(
            seen.try_recv(),
            Ok(("after", true)),
            "a watcher added after the close runs at once"
        );
        assert!(seen.try_recv().is_err(), "a watcher ran twice");
    }

    /// Regression (CI run 8214, the crates job on Linux: paddock-plugin-host's
    /// `a_crashing_plugin_is_restarted_after_the_back_off_and_then_quarantined` hung until nextest stopped it at 60 s; ADR
    /// 0106 instance 4). The close takes the call out of the map, then the caller starts its wait, then the close puts the
    /// end. Before the completion slot the caller registered its wake-up through the map, found nothing there and waited on
    /// the clock for its whole timeout, for ever on a fake clock (red at 1ee5d2be6). Now the caller waits on the call's own
    /// slot, which the end reaches whenever it is put. The seams hold the caller before its wait and the closer between
    /// taking the calls out and putting their end; the caller is seen blocked on the clock before the end is put.
    #[test]
    fn a_call_the_close_took_out_before_its_caller_waited_is_still_ended_by_that_close() {
        use paddock_jobs::time::FakeClock;
        let (ours, theirs) = endpoint::pair().unwrap();
        let clock = FakeClock::new();
        let mut opts = PeerOptions::new("the other side");
        opts.clock = Arc::new(clock.clone());
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            opts,
        )
        .unwrap();
        let guard = Duration::from_secs(30);
        let (begun_tx, begun) = mpsc::channel::<()>();
        let (go_tx, go) = mpsc::channel::<()>();
        *lock(&peer.inner.before_wait) = Some(Box::new(move |_: &Peer| {
            let _ = begun_tx.send(());
            let _ = go.recv_timeout(guard);
        }));
        let (drained_tx, drained) = mpsc::channel::<()>();
        let (post_tx, post) = mpsc::channel::<()>();
        *lock(&peer.inner.after_drain) = Some(Box::new(move |_: &Peer| {
            let _ = drained_tx.send(());
            let _ = post.recv_timeout(guard);
        }));
        let (done_tx, done) = mpsc::channel();
        let caller = {
            let peer = peer.clone();
            std::thread::spawn(move || {
                let _ = done_tx.send(peer.call(b"crash".to_vec(), Some(Duration::from_secs(3600))));
            })
        };
        begun
            .recv_timeout(guard)
            .expect("the call was sent and its caller came to its wait");
        let closer = {
            let peer = peer.clone();
            std::thread::spawn(move || peer.close())
        };
        drained
            .recv_timeout(guard)
            .expect("the close took the pending call out");
        go_tx.send(()).unwrap();
        assert!(
            clock.wait_for_waiters(1, guard),
            "the caller blocked on the clock after the close took its call out"
        );
        post_tx.send(()).unwrap();
        let result = done.recv_timeout(guard);
        assert!(
            matches!(result, Ok(Err(IpcError::Closed(_)))),
            "the call the close ended was not ended by that close: it waits for its timeout on the clock instead, which a \
             test's fake clock never reaches (CI run 8214); got {result:?} with {} waiter(s) on the clock",
            clock.waiters()
        );
        caller.join().unwrap();
        closer.join().unwrap();
        drop(theirs);
    }

    /// The ends a dropped [`Pending`] had to put, process-wide (nextest runs each test in a process of its own; the lines
    /// carry the peer's label).
    pub(super) static DROPPED_ENDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// A close that panics after it took the calls out (the after-drain seam), with one caller already waiting on the
    /// clock: what that caller got, the reason the close recorded, and the dropped-end lines of this peer.
    fn a_close_that_fails_after_taking_the_calls_out(
        label: &str,
    ) -> (Result<Vec<u8>, IpcError>, IpcError, Vec<String>) {
        use paddock_jobs::time::FakeClock;
        let (ours, theirs) = endpoint::pair().unwrap();
        let clock = FakeClock::new();
        let mut opts = PeerOptions::new(label);
        opts.clock = Arc::new(clock.clone());
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            opts,
        )
        .unwrap();
        let guard = Duration::from_secs(30);
        // The closer that wins runs the seam: this test's `close`, or the reader once the writer has shut the socket (on
        // Linux it won 1 of 118 stress runs, and the panic was then not this thread's).
        let (panicked_tx, panicked) = mpsc::channel::<()>();
        let panicked_tx = Mutex::new(panicked_tx);
        *lock(&peer.inner.after_drain) = Some(Box::new(move |_: &Peer| {
            let _ = lock(&panicked_tx).send(());
            panic!("a close that fails after taking the calls out")
        }));
        let (done_tx, done) = mpsc::channel();
        let caller = {
            let peer = peer.clone();
            std::thread::spawn(move || {
                let _ = done_tx.send(peer.call(b"x".to_vec(), Some(Duration::from_secs(3600))));
            })
        };
        assert!(
            clock.wait_for_waiters(1, guard),
            "the caller blocked on the clock"
        );
        let closer = {
            let peer = peer.clone();
            std::thread::spawn(move || peer.close())
        };
        panicked
            .recv_timeout(guard)
            .expect("the closer that won ran the seam and panicked after taking the calls out");
        // silent: which closer panicked depends on who won (this one or the reader); either is the case under test
        let _ = closer.join();
        let result = done.recv_timeout(guard).unwrap_or_else(|_| {
            panic!(
                "a waiting caller must end when the close that took its call out fails, not wait for its timeout ({} \
                 waiter(s) on the clock)",
                clock.waiters()
            )
        });
        caller.join().unwrap();
        let recorded = peer
            .closed()
            .expect("the close recorded its reason and was reported done");
        let lines = lock(&DROPPED_ENDS)
            .iter()
            .filter(|l| l.contains(label))
            .cloned()
            .collect();
        drop(theirs);
        (result, recorded, lines)
    }

    /// ADR 0106, the slot's third invariant at the peer (instance 3's other half, 5bdefa19d: a close that fails half way
    /// still ends). A caller already waiting on the clock is ended instead of waiting for its timeout (red at 4cb546db5:
    /// "Err(Timeout) with 1 waiter(s) on the clock"), and with the reason the close recorded, not a bare "gone".
    #[test]
    fn a_close_that_panics_after_taking_the_calls_out_still_ends_a_waiting_caller() {
        let (result, recorded, _) =
            a_close_that_fails_after_taking_the_calls_out("the failing close's side");
        assert_eq!(
            result,
            Err(recorded.clone()),
            "the caller gets the close's recorded reason"
        );
        assert!(!recorded.to_string().contains(GONE), "{recorded}");
    }

    /// ER-27: a call ended by a dropped [`Pending`] is logged once, with its call id and the peer's label.
    #[test]
    fn a_call_ended_by_a_dropped_pending_is_logged_once_with_its_id_and_peer() {
        let label = "the logged side";
        let (_, recorded, lines) = a_close_that_fails_after_taking_the_calls_out(label);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!("{label}: call 1 "))
                && lines[0].contains(&recorded.to_string()),
            "{lines:?}"
        );
    }

    /// A call its own caller gave up (here: timed out and not answered within the cancel grace) is abandoned quietly: no
    /// dropped-end line.
    #[test]
    fn a_call_its_caller_gave_up_is_not_logged_as_dropped() {
        use paddock_jobs::time::FakeClock;
        let label = "the patient side";
        let (ours, theirs) = endpoint::pair().unwrap();
        let clock = FakeClock::new();
        let mut opts = PeerOptions::new(label);
        opts.clock = Arc::new(clock.clone());
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            opts,
        )
        .unwrap();
        let guard = Duration::from_secs(30);
        let (done_tx, done) = mpsc::channel();
        let caller = {
            let peer = peer.clone();
            std::thread::spawn(move || {
                let _ = done_tx.send(peer.call(b"x".to_vec(), Some(Duration::from_secs(5))));
            })
        };
        assert!(
            clock.wait_for_pending(1, guard),
            "the call waits for its answer"
        );
        clock.advance(Duration::from_secs(5));
        assert!(
            clock.wait_for_pending(1, guard),
            "the call waits out the cancel grace"
        );
        clock.advance(CANCEL_GRACE);
        assert_eq!(done.recv_timeout(guard).unwrap(), Err(IpcError::Timeout));
        caller.join().unwrap();
        assert!(lock(&DROPPED_ENDS).iter().all(|l| !l.contains(label)));
        drop(theirs);
    }

    /// The one end line of this connection, whichever thread wrote it. Call it once the peer is closed (the line is written before).
    fn end_line(peer: &Peer) -> String {
        crate::endlog::the_one_line(&format!("id=p{} ", peer.id()))
    }

    /// WP-7: a peer that cannot start logs its end line (no reader exists to do it later), in the shared crate, so the link
    /// server, the launcher and the Dyno agent all have it. The seam makes the OS refuse the writer thread.
    #[test]
    fn a_peer_that_cannot_start_logs_one_end_line() {
        let (ours, _theirs) = endpoint::pair().unwrap();
        FAIL_SPAWN.with(|f| f.set(true));
        let result = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(crate::NoCalls),
            PeerOptions::new("the failing one"),
        );
        assert!(matches!(result, Err(IpcError::Spawn(_))));
        let line = crate::endlog::the_one_line("conn=\"the failing one\"");
        for want in [
            "connection ended",
            "phase=hello",
            "code=internal",
            "reason=unsent",
            "conn=\"the failing one\"",
        ] {
            assert!(line.contains(want), "{want} in {line}");
        }
    }

    /// The open-phase code names what ended it, not a mapping of the error: the owner's close is `stopping`, a client that
    /// closed is `closed` (P2 of the WP-7 review).
    #[test]
    fn the_open_phase_code_comes_from_the_call_site() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(crate::NoCalls),
            PeerOptions::new("owner side"),
        )
        .unwrap();
        peer.close();
        assert!(peer.wait_closed(Some(Duration::from_secs(30))));
        let line = end_line(&peer);
        assert!(
            line.contains("code=stopping") && line.contains("phase=open"),
            "{line}"
        );
        drop(theirs);
    }

    /// The reason is recorded while the outgoing queue is still open: a queue shut first lets the reader see the end of the stream and
    /// record its own close (CI run 11116). The seam looks between the two steps, so it is red when the shutdown moves before them.
    #[test]
    fn the_reason_is_recorded_before_the_queue_shuts() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (tx, seen) = mpsc::channel();
        let tx = Mutex::new(tx);
        *lock(&peer.inner.before_shut) = Some(Box::new(move |p: &Peer| {
            let _ = lock(&tx).send((recorded_reason(&p.inner).is_some(), p.inner.out.is_shut()));
        }));
        peer.close();
        assert_eq!(
            seen.recv_timeout(paddock_testkit::HANG_GUARD),
            Ok((true, false)),
            "(reason recorded, queue shut) before the close shuts the queue"
        );
        assert!(peer.inner.out.is_shut());
        drop(theirs);
    }

    /// Closes a peer with `close` on this thread and holds it once the outgoing queue is shut, until the reader (which reads the end the
    /// stopped writer made) waits for this close. Returns the peer, closed, and what a send got in that moment. Ends by events only.
    fn closed_while_the_reader_sees_the_end(close: fn(&Peer)) -> (Peer, Result<(), IpcError>) {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (came, reader) = mpsc::channel();
        let waits = Mutex::new(came);
        *lock(&peer.inner.close_waits) = Some(Box::new(move |_: &Peer| {
            let _ = lock(&waits).send(());
        }));
        let (sent_tx, sent) = mpsc::channel();
        let held = Mutex::new((sent_tx, reader));
        let owner = std::thread::current().id();
        while_closing(&peer, move |p| {
            // A reader that took the close over is the bug: it is not held, and the missing send below says so.
            if std::thread::current().id() != owner {
                return;
            }
            assert!(
                p.inner.out.is_shut(),
                "nothing ends the writer, so no reader comes"
            );
            let held = lock(&held);
            let _ = held.0.send(p.push(b"late".to_vec()));
            held.1
                .recv_timeout(paddock_testkit::HANG_GUARD)
                .expect("the reader never came to its close");
        });
        close(&peer);
        assert!(peer.wait_closed(Some(paddock_testkit::HANG_GUARD)));
        drop(theirs);
        let sent = sent
            .try_recv()
            .expect("the reader took over the close this side decided");
        (peer, sent)
    }

    /// Regression (FLAKY since 2026-12-07, CI run 11116): the side that decides to close has its reason recorded, also when the
    /// reader sees the end of the stream before that close is done. The queue was shut before the reason was recorded, the writer
    /// then shut the socket, and the reader could record its own close first: the log said the other side closed (`code=closed`),
    /// and so did the error every call got.
    #[test]
    fn the_side_that_decides_to_close_has_its_reason_recorded_not_the_readers() {
        fn check(close: fn(&Peer), code: &str, why: &str) {
            let (peer, _) = closed_while_the_reader_sees_the_end(close);
            let line = end_line(&peer);
            assert!(line.contains(code) && line.contains(why), "{line}");
            let reason = peer.closed().unwrap().to_string();
            assert!(reason.contains(why), "{reason}");
        }
        check(Peer::close, "code=stopping ", "was closed by this side");
        check(
            |p| {
                p.stalled();
            },
            "code=stalled ",
            "stopped reading for",
        );
    }

    /// A send that finds the queue shut gets the reason of the close, not a bare "gone": the reason is recorded before the queue shuts.
    #[test]
    fn a_send_that_finds_the_queue_shut_gets_the_reason_of_the_close() {
        let (peer, sent) = closed_while_the_reader_sees_the_end(Peer::close);
        assert_eq!(sent, Err(peer.closed().unwrap()));
        let text = sent.unwrap_err().to_string();
        assert!(text.contains("was closed by this side"), "{text}");
    }

    /// A second `close` while another is under way returns only once that close is done, and the call waiting in the queue
    /// never runs (review of the fix for `closing_ends_calls_that_were_still_waiting_in_the_queue`: a second closer that
    /// returned early in the `Started` arm passed every other test). Deterministic: the first closer is held in its
    /// `while_closing` hook until the second closer has started to wait (the `close_waits` seam), or has returned without
    /// waiting, whichever it does.
    #[test]
    fn a_second_close_returns_only_when_the_close_under_way_is_done_and_no_queued_call_runs() {
        use crate::frame::{self, Frame};
        use std::sync::mpsc;

        let (ours, mut theirs) = endpoint::pair().unwrap();
        let limit = FrameLimit::default();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let g = gate.clone();
        let (ran_tx, ran) = mpsc::channel::<Vec<u8>>();
        let ran_tx = Mutex::new(ran_tx);
        let slow: Arc<dyn Handler> = Arc::new(
            move |_: &CallCtx, body: &[u8]| -> Result<Vec<u8>, RemoteError> {
                let _ = lock(&ran_tx).send(body.to_vec());
                drop(
                    g.1.wait_while(lock(&g.0), |open| !*open)
                        .unwrap_or_else(|p| p.into_inner()),
                );
                Ok(Vec::new())
            },
        );
        let mut one = PeerOptions::new("the other side");
        one.max_concurrent_calls = 1;
        one.call_queue = 1;
        let peer = Peer::start(Connection::raw(ours, limit), slow, one).unwrap();
        for id in 1..=3u64 {
            let body = id.to_string().into_bytes();
            frame::write_frame(
                &mut theirs,
                &Frame::Call {
                    id,
                    credit: 0,
                    body,
                },
                limit,
            )
            .unwrap();
        }
        // The refusal of the third proves the reader took the first two: 1 runs, 2 waits.
        match frame::read_frame(&mut theirs, limit).unwrap() {
            Frame::Fail { id: 3, error } => assert_eq!(error.code, codes::BUSY),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            ran.recv_timeout(paddock_testkit::HANG_GUARD),
            Ok(b"1".to_vec())
        );

        const SECOND: &str = "the second closer";
        enum Second {
            Waits,
            Returned { closed: bool },
        }
        let (tx, second) = mpsc::channel::<Second>();
        let waits = Mutex::new(tx.clone());
        *lock(&peer.inner.close_waits) = Some(Box::new(move |_: &Peer| {
            if std::thread::current().name() == Some(SECOND) {
                let _ = lock(&waits).send(Second::Waits);
            }
        }));
        let (seen_tx, seen) = mpsc::channel::<(bool, mpsc::Receiver<Second>)>();
        let hook_state = Mutex::new(Some((tx, seen_tx, second)));
        while_closing(&peer, move |p| {
            // Runs once, on the first closer (the test thread or the reader).
            let Some((tx, seen_tx, second)) = lock(&hook_state).take() else {
                return;
            };
            let p2 = p.clone();
            std::thread::Builder::new()
                .name(SECOND.into())
                .spawn(move || {
                    p2.close();
                    let _ = tx.send(Second::Returned {
                        closed: p2.is_closed(),
                    });
                })
                .unwrap();
            // Released only once the second closer waits (fixed) or has returned without waiting (the bug).
            let waited = matches!(
                second.recv_timeout(paddock_testkit::HANG_GUARD),
                Ok(Second::Waits)
            );
            let _ = seen_tx.send((waited, second));
        });
        peer.close();
        let (waited, second) = seen.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
        assert!(
            waited,
            "the second close returned without waiting while the first was still ending the calls"
        );
        // After the hook the first close went on to done; only then did the second closer return.
        match second.recv_timeout(paddock_testkit::HANG_GUARD) {
            Ok(Second::Returned { closed }) => assert!(
                closed,
                "the second close returned before the close was done"
            ),
            Ok(Second::Waits) => panic!("the second closer started to wait twice"),
            Err(e) => panic!("the second close did not return: {e:?}"),
        }
        assert!(peer.wait_closed(Some(Duration::ZERO)));
        // The call that waited in the queue must never run: let the running one end, then every holder of the handler goes.
        *lock(&gate.0) = true;
        gate.1.notify_all();
        assert_eq!(
            ran.recv_timeout(paddock_testkit::HANG_GUARD),
            Err(mpsc::RecvTimeoutError::Disconnected),
            "a call that waited in the queue ran after the close"
        );
        drop(theirs);
    }

    /// A close that panics while it ends the calls is still reported done, so no other closer and no `wait_closed` waits
    /// for it forever.
    #[test]
    fn a_close_that_panics_while_ending_the_calls_is_still_reported_done() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        while_closing(&peer, |_| panic!("a close that fails half way"));
        // The test thread or the reader runs the hook and unwinds; either way the close must end.
        let _ = catch_unwind(AssertUnwindSafe(|| peer.close()));
        assert!(
            peer.wait_closed(Some(Duration::from_secs(30))),
            "the close that panicked was never reported done"
        );
        drop(theirs);
    }

    /// Regression (CI run 7761, Windows, 1 in 2,000 runs of `closing_fails_pending_calls_on_both_sides` on the test VM):
    /// `close` cancelled the served calls before it shut the outgoing queue, so a handler that answered its cancel at once
    /// could queue a "cancelled" reply that reached the caller before the end of the stream. By the time any served call
    /// can see its cancel, the queue must already be shut; the seam looks at that moment on every OS.
    #[test]
    fn close_shuts_the_queue_before_a_served_call_can_see_its_cancel() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (tx, seen) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        // The calls are out of the map and not yet cancelled.
        *lock(&peer.inner.after_drain) = Some(Box::new(move |p: &Peer| {
            let _ = lock(&tx).send(p.inner.out.is_shut());
        }));
        peer.close();
        // Whichever thread wins `mark_closed` runs the seam; wait for it rather than assume it was this one.
        let shut = seen.recv_timeout(paddock_testkit::HANG_GUARD);
        assert_eq!(
            shut,
            Ok(true),
            "the served calls are about to be cancelled while the outgoing queue is still open"
        );
        drop(theirs);
    }

    /// Regression (CI run 7872): the seam must run on whichever thread closes the peer. Here the reader thread closes it (the
    /// other end is dropped, so it reads the end of the stream) while this thread only waits.
    #[test]
    fn the_close_seam_runs_when_the_reader_side_closes_the_peer() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let peer = Peer::start(
            Connection::raw(ours, FrameLimit::default()),
            Arc::new(NoCalls),
            PeerOptions::new("the other side"),
        )
        .unwrap();
        let (tx, seen) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        on_closed(&peer, move |p| {
            let _ = lock(&tx).send((std::thread::current().id(), p.inner.out.is_shut()));
        });
        drop(theirs);
        // Waits on the seam itself (it runs after the close is reported done, so `wait_closed` alone could return before it).
        let (thread, shut) = seen
            .recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the seam did not run within 30 s of the other end going away");
        assert_ne!(
            thread,
            std::thread::current().id(),
            "the seam ran on the test thread, not on the reader that closed the peer"
        );
        assert!(
            shut,
            "the served calls were cancelled while the outgoing queue was still open"
        );
    }

    /// An answer that came right before the end of the connection is the call's answer, also when its caller looks only after the close.
    #[test]
    fn an_answer_right_before_the_end_reaches_its_caller() {
        let (ours, mut theirs) = endpoint::pair().unwrap();
        let limit = FrameLimit::default();
        let peer = Peer::start(
            Connection::raw(ours, limit),
            Arc::new(NoCalls),
            PeerOptions::new("the plugin"),
        )
        .unwrap();
        let (id, rx) = peer.begin(b"ask".to_vec(), 0, None).unwrap();
        frame::read_frame(&mut theirs, limit).unwrap();
        let body = b"answer".to_vec();
        let answer = frame::encode(&Frame::Reply { id, body }, limit).unwrap();
        theirs.write_all(&answer).unwrap();
        drop(theirs);
        assert!(peer.wait_closed(Some(paddock_testkit::HANG_GUARD)));
        assert!(matches!(rx.try_take(), Some(Event::Reply(b)) if b == b"answer"));
    }

    /// A writer whose every write fails, while the reader is still reading its stream.
    struct Failing;

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the pipe is broken",
            ))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// IP1 review P2: when the writer dies the queue is shut, so a later send fails at once with the reason the connection
    /// closed, not after the stall. (Without the shutdown at the end of `write_loop` the send is accepted and never goes out.)
    #[test]
    fn a_writer_that_fails_while_the_reader_lives_shuts_the_queue() {
        let (ours, theirs) = endpoint::pair().unwrap();
        let conn = Connection::raw(ours, FrameLimit::default());
        let peer = Peer::start_with_writer(
            conn,
            Arc::new(NoCalls),
            PeerOptions::new("the plugin"),
            Failing,
        )
        .unwrap();
        // `theirs` stays open and unread-from: the reader is alive, only our writes fail.
        let _ = peer.push(b"first".to_vec());
        assert!(
            peer.wait_closed(Some(Duration::from_secs(10))),
            "a failing write did not close the connection"
        );
        // Whoever sees the close sees a shut queue (not only after the reader notices the end of the stream).
        assert!(
            peer.inner.out.is_shut(),
            "the queue is open after the close"
        );
        let reason = peer.closed().unwrap();
        assert!(
            matches!(&reason, IpcError::Closed(m) if m.contains("broke")),
            "{reason:?}"
        );
        assert_eq!(peer.push(b"late".to_vec()).unwrap_err(), reason);
        drop(theirs);
    }
}
