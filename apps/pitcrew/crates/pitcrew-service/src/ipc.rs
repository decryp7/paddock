//! The app ↔ service transport (ADR 0004): a named pipe on Windows, a Unix socket elsewhere, carrying
//! `pitcrew_core::protocol` frames.
//!
//! - Windows: `\\.\pipe\pitcrew`, created as the first instance (nobody can have squatted the name), remote clients
//!   rejected, with the access list of `paddock_ipc::Access::service_for_interactive_users()` (the one definition; the pipe is
//!   made from it by `PipeName`): full access for SYSTEM, Administrators and the pipe's owner, read/write for interactive
//!   users without the right to create another instance (`0x12019b`), nothing for anyone else (services, network logons,
//!   other sessions' non-interactive tokens).
//! - Unix: `<socket folder>/pitcrew.sock` (the data folder, or `$XDG_RUNTIME_DIR/pitcrew` on Linux) in a 0700 folder, the socket itself 0600: only the user who runs the agent.
//! - Every connection starts with a hello; frames are bounded by `MAX_FRAME`; at most [`MAX_CONNECTIONS`] at once.
//!   A subscribed connection receives pushed events until either side closes it.

use crate::supervisor::Msg;
use paddock_ipc::accept::{Admission, Guarded, Hooks, Release, Slot, Slots};
use paddock_ipc::AccountLimits;
use pitcrew_core::protocol::{decode_body, encode_frame, frame_len, ErrorCode, FrameError, Request, Response, ServiceError};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The pipe's name on Windows for the installed service (its data folder is `%ProgramData%\Pitcrew`).
pub const PIPE_NAME: &str = r"\\.\pipe\pitcrew";

/// The pipe of the service whose data folder is `data_dir`: the installed service's folder has [`PIPE_NAME`]; any
/// other folder (tests, development) has a name of its own, so it never collides with a service installed on the
/// same machine (a CI runner supervised by Pitcrew runs Pitcrew's tests).
pub fn pipe_name(data_dir: &std::path::Path) -> String {
    let env = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
    let installed = pitcrew_core::service_paths::data_dir(pitcrew_core::platform::Os::Windows, &env);
    pipe_name_for(data_dir, installed.as_deref())
}

/// [`pipe_name`] with the installed service's folder given (pure). Folders compare without case and trailing
/// separators, as Windows paths do.
pub fn pipe_name_for(data_dir: &std::path::Path, installed: Option<&std::path::Path>) -> String {
    let norm = |p: &std::path::Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let dir = norm(data_dir);
    if installed.is_some_and(|i| norm(i) == dir) {
        return PIPE_NAME.to_string();
    }
    // FNV-1a: stable across builds and platforms, no dependency.
    let hash = dir.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{PIPE_NAME}-{hash:016x}")
}
/// The socket's file name in the data folder elsewhere.
pub const SOCKET_FILE: &str = pitcrew_core::service_paths::SOCKET_FILE;
/// Most connections at once.
pub const MAX_CONNECTIONS: usize = 32;

/// How long a client has to say hello (pipe-owner design, WP-3: the app says it at once; a connection that does not holds an
/// instance for nothing).
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a connection may sit between two requests (the app opens one connection per request). A subscription has no such limit:
/// it waits for events by design, and the per-account cap bounds how many.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long one write may take. A subscriber whose queue is full is dropped by `try_send`, but a write blocked on a client that
/// does not read would hold its connection (and its slot) for ever.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection the service closes waits for the client to read the last answer and close its end, before it is dropped
/// (and, on Windows, disconnected): `DisconnectNamedPipe` discards unread data, so the answer needs this wait first.
const LINGER: Duration = Duration::from_secs(2);
/// Most connections of one account at once (half of [`MAX_CONNECTIONS`]), so one account cannot take every slot: counted from the
/// connect where the OS names the caller before its first message, after the hello where it does not (then silent connections are
/// held only by [`HELLO_TIMEOUT`]); a connection the cap refuses gives its global slot back before it is answered.
pub const MAX_PER_ACCOUNT: usize = 16;

async fn read_frame<S: AsyncRead + Unpin>(s: &mut S) -> Result<Request, FrameError> {
    let mut header = [0u8; 4];
    s.read_exact(&mut header).await?;
    let len = frame_len(header)?;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await?;
    decode_body(&body)
}

async fn write_frame<S: AsyncWrite + Unpin>(s: &mut S, r: &Response) -> Result<(), FrameError> {
    let bytes = encode_frame(r)?;
    let write = async {
        s.write_all(&bytes).await?;
        s.flush().await
    };
    match tokio::time::timeout(WRITE_TIMEOUT, write).await {
        Ok(done) => Ok(done?),
        Err(_) => Err(FrameError::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "the client did not read an answer in time",
        ))),
    }
}

fn timeout_for(r: &Request) -> Duration {
    match r {
        // Registration may download the runner first.
        Request::Register { .. } => Duration::from_secs(15 * 60),
        Request::Disk { .. } | Request::CleanDisk { .. } | Request::EnginePrune { .. } | Request::CacheClean { .. } => {
            Duration::from_secs(10 * 60)
        }
        _ => Duration::from_secs(120),
    }
}

/// What a served stream says about its caller. On Windows the per-account cap reads the caller's account from the pipe; elsewhere
/// the service runs as the user and every caller is the same account, so there is nothing to cap.
pub trait Caller {
    /// A slot of the caller's account, or why there is none; `Ok(None)` where accounts are not told apart.
    ///
    /// # Errors
    /// [`CallerError::Refused`]: the account already holds [`MAX_PER_ACCOUNT`] connections, or could not be told. [`CallerError::NotYet`]:
    /// the OS does not tell the account before the first read (documented for Windows; build 26300 does not need it).
    fn account_slot(&self, limits: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError>;

    /// Gives the connection's global slot back at once: a connection the account cap refuses is only told so and must not hold one
    /// of the [`MAX_CONNECTIONS`] while it lingers (else one account's refused connections fill them all).
    fn free_slot(&mut self);
}

/// Why [`Caller::account_slot`] gave no slot.
#[derive(Debug, PartialEq, Eq)]
pub enum CallerError {
    /// No slot, in words for the client.
    Refused(String),
    /// Ask again after the client's first message.
    NotYet,
}

/// Serves one connection, then ends it right: shut the writing down, read and discard whatever the client still sends until it
/// closes or [`LINGER`] passes, then the caller drops the stream. (The last answer is read before a disconnect throws unread data
/// away; a client that never closes costs [`LINGER`], not a slot for ever.)
///
/// The caller's account slot is taken at once, before the hello, so connections that say nothing count against their account
/// (one account cannot hold every slot by staying silent), and it is freed last, after the drain.
pub async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send + Caller>(mut stream: S, tx: Sender<Msg>, limits: AccountLimits) {
    let mut account = match stream.account_slot(&limits) {
        Ok(slot) => Some(slot),
        Err(CallerError::NotYet) => None,
        Err(CallerError::Refused(reason)) => {
            stream.free_slot();
            let _ = write_frame(&mut stream, &Response::Error(ServiceError::new(ErrorCode::Busy, reason))).await;
            finish(&mut stream).await;
            return;
        }
    };
    serve_stream(&mut stream, tx, &limits, &mut account).await;
    finish(&mut stream).await;
    drop(account);
}

/// The wait of [`connection`]'s end: no more writing, then the client's bytes are read and thrown away until the end or [`LINGER`].
async fn finish<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) {
    let _ = stream.shutdown().await;
    let drain = async {
        let mut sink = [0u8; 512];
        // Ends at the client's close (0 bytes) or any error.
        while matches!(stream.read(&mut sink).await, Ok(n) if n > 0) {}
    };
    let _ = tokio::time::timeout(LINGER, drain).await;
}

/// Tells a client the service is serving its limit, and ends the connection the same way (user decision 210: busy at once, never
/// a wait in a queue the client cannot see).
pub(crate) async fn refuse_busy<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S) {
    let _ = write_frame(
        &mut stream,
        &Response::Error(ServiceError::new(
            ErrorCode::Busy,
            format!("the service is serving its limit of {MAX_CONNECTIONS} connections; try again in a moment"),
        )),
    )
    .await;
    finish(&mut stream).await;
}

async fn serve_stream<S: AsyncRead + AsyncWrite + Unpin + Send + Caller>(
    stream: &mut S,
    tx: Sender<Msg>,
    limits: &AccountLimits,
    account: &mut Option<Option<paddock_ipc::Permit>>,
) {
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, read_frame(stream)).await {
        Ok(Ok(r)) => r,
        // A first message that cannot be read as a request is answered, not just dropped (ADR 0072, I24).
        Ok(Err(FrameError::Malformed(m))) => {
            let _ = write_frame(
                stream,
                &Response::Error(ServiceError::new(
                    ErrorCode::BadRequest,
                    format!("the first message is not valid: {m}"),
                )),
            )
            .await;
            return;
        }
        _ => return,
    };
    let Request::Hello { protocol } = hello else {
        let _ = write_frame(
            stream,
            &Response::Error(ServiceError::new(ErrorCode::BadRequest, "say hello first")),
        )
        .await;
        return;
    };
    // An account the OS could not tell before the first message is read now; its slot is held to the end of the connection.
    if account.is_none() {
        match stream.account_slot(limits) {
            Ok(slot) => *account = Some(slot),
            Err(CallerError::Refused(reason)) => {
                stream.free_slot();
                let _ = write_frame(stream, &Response::Error(ServiceError::new(ErrorCode::Busy, reason))).await;
                return;
            }
            Err(CallerError::NotYet) => {
                stream.free_slot();
                let _ = write_frame(
                    stream,
                    &Response::Error(ServiceError::new(
                        ErrorCode::Busy,
                        "the service could not tell which account this is",
                    )),
                )
                .await;
                return;
            }
        }
    }
    let answer = pitcrew_core::protocol::answer_hello(protocol, crate::supervisor::SERVICE_VERSION);
    let ok = matches!(answer, Response::Hello { .. });
    if write_frame(stream, &answer).await.is_err() || !ok {
        return;
    }
    loop {
        let req = match tokio::time::timeout(IDLE_TIMEOUT, read_frame(stream)).await {
            Ok(Ok(r)) => r,
            Ok(Err(FrameError::Malformed(m))) => {
                // A request this service does not understand: answer and close (the stream may be out of step).
                let _ = write_frame(
                    stream,
                    &Response::Error(ServiceError::new(ErrorCode::BadRequest, format!("the request is not valid: {m}"))),
                )
                .await;
                return;
            }
            // The client closed, the stream failed or it said nothing for [`IDLE_TIMEOUT`].
            _ => return,
        };
        if req == Request::Subscribe {
            subscribed(stream, tx).await;
            return;
        }
        let wait = timeout_for(&req);
        let (otx, orx) = tokio::sync::oneshot::channel();
        if tx.send(Msg::Request(Box::new(req), otx)).is_err() {
            let _ = write_frame(
                stream,
                &Response::Error(ServiceError::new(ErrorCode::Internal, "the service is stopping")),
            )
            .await;
            return;
        }
        let resp = match tokio::time::timeout(wait, orx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Response::Error(ServiceError::new(
                ErrorCode::Internal,
                "the request was dropped; the service log has details",
            )),
            Err(_) => Response::Error(ServiceError::new(
                ErrorCode::Busy,
                "the service did not answer in time; it goes on in the background",
            )),
        };
        if write_frame(stream, &resp).await.is_err() {
            return;
        }
    }
}

async fn subscribed<S: AsyncRead + AsyncWrite + Unpin + Send>(stream: &mut S, tx: Sender<Msg>) {
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (etx, mut erx) = tokio::sync::mpsc::channel::<Response>(64);
    if write_frame(&mut wr, &Response::Ok).await.is_err() || tx.send(Msg::Subscribe(etx)).is_err() {
        return;
    }
    let mut buf = [0u8; 64];
    loop {
        tokio::select! {
            event = erx.recv() => match event {
                Some(e) => if write_frame(&mut wr, &e).await.is_err() { return },
                None => return,
            },
            // The client sends nothing on a subscription: anything (or the end) closes it.
            _ = rd.read(&mut buf) => return,
        }
    }
}

/// The endpoint, made and listening (nothing accepted yet). Made before the supervisor starts, so a refused start (the endpoint is
/// in use) ends there and never reaches the runners.
#[derive(Clone)]
pub struct Bound(platform::Bound);

/// What keeps the endpoint's name held: the pipe's anchor on Windows, the listening socket on Unix. A token to be kept alive and
/// dropped, nothing to call. [`Host`](crate::host::Host) gives it to the supervisor's thread, so the name is held exactly as long
/// as the supervisor runs (a drain of a job included) whatever happens to the accept task.
pub type Hold = Arc<dyn std::any::Any + Send + Sync>;

impl Bound {
    /// The token that keeps the name held.
    pub(crate) fn hold(&self) -> Hold {
        platform::hold(&self.0)
    }
}

/// Why the endpoint could not be made: each guard is its own variant, so the start's refusal names the guard that fired.
#[derive(Debug, PartialEq, Eq)]
pub enum BindError {
    /// Something answers on the socket (an older service that holds no lock; Unix).
    Probe(String),
    /// The first instance of the pipe is taken or refused (Windows).
    Pipe(String),
    /// Anything else (a folder or socket that cannot be made).
    Io(String),
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (BindError::Probe(s) | BindError::Pipe(s) | BindError::Io(s)) = self;
        f.write_str(s)
    }
}

/// Makes the endpoint: refuses with [`BindError::Probe`] when another service still answers on the socket, and replaces only a
/// socket nobody answers on. On Windows the folder names the pipe and the call needs a tokio runtime context. The caller holds
/// the folder locks first (`Host` does), so this is the guard for an older service without a lock only.
///
/// # Errors
/// Why the endpoint could not be made, in words and by guard.
pub(crate) async fn bind(socket_dir: &std::path::Path) -> Result<Bound, BindError> {
    platform::bind(socket_dir).await.map(Bound)
}

/// Binds and accepts connections until the runtime shuts down. Without the folder locks: tests only.
#[cfg(all(test, unix))]
pub(crate) async fn serve(tx: Sender<Msg>, socket_dir: std::path::PathBuf) -> Result<(), String> {
    serve_gated(tx, socket_dir, Gate::default()).await
}

/// [`serve`] with the act gate `gate`.
#[cfg(all(test, unix))]
pub(crate) async fn serve_gated(tx: Sender<Msg>, socket_dir: std::path::PathBuf, gate: Gate) -> Result<(), String> {
    match run(bind(&socket_dir).await.map_err(|e| e.to_string())?, tx, gate).await {}
}

/// Accepts connections on `bound` for ever: no error exit (a failing endpoint is noted and tried again at a bounded pace, a panicked
/// accept task is noted and started again), ending only when the task that runs it is cancelled.
pub(crate) async fn run(bound: Bound, tx: Sender<Msg>, gate: Gate) -> std::convert::Infallible {
    let slots = Slots::new(MAX_CONNECTIONS);
    let hooks = Arc::new(ServiceHooks {
        tx: tx.clone(),
        gate,
        limits: AccountLimits::system(MAX_PER_ACCOUNT),
    });
    let notes = tx;
    keep_running(
        move || tokio::spawn(platform::run_once(bound.0.clone(), slots.clone(), hooks.clone())),
        move |line| {
            let _ = notes.send(Msg::Note(line));
        },
    )
    .await
}

/// A restarted accept task that has run this long before it ended starts a new episode: the pause before its restart begins again
/// at [`paddock_ipc::accept::BACKOFF_START`] instead of staying at the maximum of earlier panics.
const RESTART_STABLE: Duration = Duration::from_secs(60);

/// Runs the accept task `start` makes, and again each time it ends: a note for the service log, then a pause of 250 ms doubling to
/// 1 s (the app retries a busy pipe for 3 s) that starts over after a run of [`RESTART_STABLE`]. The task runs as a task of its own, so
/// a panic in it ends that task and not this supervision of it; the guard aborts the task when this future is cancelled.
async fn keep_running(
    mut start: impl FnMut() -> tokio::task::JoinHandle<std::convert::Infallible>,
    note: impl Fn(String),
) -> std::convert::Infallible {
    let mut backoff = paddock_ipc::accept::Backoff::with_max(paddock_ipc::accept::CONNECT_BACKOFF_MAX);
    // The notes are rate-limited as the accept loop's are (the first at once, then at most one a minute with the count, and one when
    // the task has run well again): a task that panics every time must not write a line a second for ever. The clock is tokio's, so
    // a test with paused time sees the minute.
    let mut notes = paddock_ipc::accept::Notes::default();
    let (base, tokio_base) = (std::time::Instant::now(), tokio::time::Instant::now());
    loop {
        let began = tokio::time::Instant::now();
        let ended = AbortOnDrop(start()).join().await;
        let why = match ended {
            Ok(never) => match never {},
            Err(e) if e.is_panic() => "the accept task panicked".to_string(),
            Err(e) => format!("the accept task ended ({e})"),
        };
        if began.elapsed() >= RESTART_STABLE {
            backoff.succeeded();
            if let Some(line) = notes.recovered() {
                note(line);
            }
        }
        let now = base + tokio::time::Instant::now().duration_since(tokio_base);
        if let Some(line) = notes.failure(now, "the accept task", &std::io::Error::other(why)) {
            note(line);
        }
        tokio::time::sleep(backoff.failed()).await;
    }
}

/// A spawned task that is aborted when its owner is dropped.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> AbortOnDrop<T> {
    async fn join(mut self) -> Result<T, tokio::task::JoinError> {
        (&mut self.0).await
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An accepted client before it is served.
pub(crate) trait Accepted: Send + 'static {
    /// The client as the connection serves it: read, write, release on drop, and a slot held with it.
    type Served: AsyncRead + AsyncWrite + Unpin + Send + Caller + 'static;
    /// The OS handle, for the act gate.
    fn raw(&self) -> RawConnection;
    /// Wraps the client with its slot (none for a client that is only told it is busy).
    fn with_slot(self, slot: Option<Slot>) -> Self::Served;
}

/// An OS connection. Newtype so the traits of this crate can be implemented for it.
pub(crate) struct End<T>(pub(crate) T);

impl<T: AsyncRead + Unpin> AsyncRead for End<T> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for End<T> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// A connection being served: its OS side and its slot, ended in one order on every path ([`Guarded`]: release, drop, free the slot).
pub(crate) struct Served<T>(Guarded<End<T>, Option<Slot>>)
where
    End<T>: Release;

impl<T> Served<T>
where
    End<T>: Release,
{
    pub(crate) fn new(conn: End<T>, slot: Option<Slot>) -> Served<T> {
        Served(Guarded::new(conn, slot))
    }

    /// Frees the global slot now (see [`Caller::free_slot`]); the OS side is released by the drop as before.
    pub(crate) fn give_back_slot(&mut self) {
        *self.0.slot_mut() = None;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn inner(&self) -> &T {
        &self.0.get().0
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Served<T>
where
    End<T>: Release,
{
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(self.0.get_mut()).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Served<T>
where
    End<T>: Release,
{
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(self.0.get_mut()).poll_write(cx, buf)
    }

    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(self.0.get_mut()).poll_flush(cx)
    }

    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(self.0.get_mut()).poll_shutdown(cx)
    }
}

/// What the accept loop calls: serve a client in a task of its own, or tell it it is busy.
struct ServiceHooks {
    tx: Sender<Msg>,
    gate: Gate,
    limits: AccountLimits,
}

impl<A: Accepted> Hooks<A> for ServiceHooks {
    fn serve(&self, conn: A, admission: Admission) {
        let (tx, gate, limits) = (self.tx.clone(), self.gate.clone(), self.limits.clone());
        tokio::spawn(async move {
            let raw = conn.raw();
            // The act gate (tests only) holds a refused connection too: an endings rig measures the bytes a busy client has queued.
            match admission {
                Admission::Busy => {
                    let served = conn.with_slot(None);
                    gate.hold(raw).await;
                    refuse_busy(served).await;
                }
                Admission::Admitted(slot) => {
                    let served = conn.with_slot(Some(slot));
                    gate.hold(raw).await;
                    connection(served, tx, limits).await;
                }
            }
        });
    }

    fn sleep(&self, d: Duration) -> impl std::future::Future<Output = ()> + Send {
        tokio::time::sleep(d)
    }

    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }

    fn note(&self, line: String) {
        let _ = self.tx.send(Msg::Note(line));
    }
}

/// The OS handle of an accepted connection as the act gate sees it: its file descriptor on Unix, its pipe handle (as an
/// integer, so it crosses to a blocking thread) on Windows.
#[cfg(unix)]
pub type RawConnection = std::os::fd::RawFd;
/// The OS handle of an accepted connection as the act gate sees it: its file descriptor on Unix, its pipe handle (as an
/// integer, so it crosses to a blocking thread) on Windows.
#[cfg(not(unix))]
pub type RawConnection = usize;

/// A test-only act gate (ADR 0122 §4, rule 99): called with each accepted connection's handle before the service reads it,
/// on a blocking thread (`spawn_blocking`) so no runtime worker waits, while the connection's task keeps the stream open. An
/// endings rig holds the service there until the client's bytes are queued and measures them
/// (`paddock_ipc::testing::endings::QueueGate`). It must return; the service goes on when it does.
#[cfg(any(test, feature = "test-support"))]
pub type ActGate = Arc<dyn Fn(RawConnection) + Send + Sync>;

/// The act gate a server was started with: empty in a shipped build, which has no gate.
#[derive(Clone, Default)]
pub(crate) struct Gate(#[cfg(any(test, feature = "test-support"))] pub(crate) Option<ActGate>);

impl Gate {
    /// Holds the connection whose handle is `raw` at the gate, if there is one, on a blocking thread; the caller keeps the
    /// stream until this returns.
    #[cfg(any(test, feature = "test-support"))]
    async fn hold(&self, raw: RawConnection) {
        if let Some(gate) = self.0.clone() {
            // A gate that panicked has let the connection go all the same; the scenario then judges what the client saw.
            drop(tokio::task::spawn_blocking(move || gate(raw)).await);
        }
    }

    /// No gate in a shipped build.
    #[cfg(not(any(test, feature = "test-support")))]
    #[allow(clippy::unused_async, reason = "the test build's twin awaits the gate's blocking thread")]
    async fn hold(&self, _: RawConnection) {}
}

#[cfg(windows)]
mod platform {
    //! The named pipe. The name is held by a [`PipeName`] anchor for as long as the service lives (paddock-ipc, pipe-owner design
    //! WP-1); one fresh instance serves each client; every connection ends with a disconnect ([`End`]'s `Release`).
    //! The only unsafe code hands a fresh pipe handle to tokio.
    #![allow(unsafe_code)]

    use super::{Accepted, AccountLimits, Caller, CallerError, End, Hold, Served, Slot, Slots, MAX_PER_ACCOUNT};
    use paddock_ipc::accept::{accept_loop, Endpoint, Release};
    use paddock_ipc::endpoint::{Access, PipeName};
    use std::os::windows::io::{AsHandle, AsRawHandle, IntoRawHandle};
    use std::sync::Arc;
    use tokio::net::windows::named_pipe::NamedPipeServer;

    /// The pipe's name, held: a second service gets an error from the first instance, and no account can create an instance of a live
    /// pipe (the access list gives interactive users no create right). A user can still create the NAME before the service starts, and
    /// a client that kept its handle across a crash of the service can make the first instance fail at the restart (reviews 2 and 3,
    /// finding 4b and 4c); those stay open, only "while the service lives" is held.
    #[derive(Clone)]
    pub struct Bound {
        name: Arc<PipeName>,
    }

    pub fn hold(bound: &Bound) -> Hold {
        bound.name.clone()
    }

    /// Why the first instance of the pipe could not be made, the two causes kept apart: busy (`ERROR_PIPE_BUSY`, 231: every instance
    /// of the name is in use, another service owns it) and access denied (`ERROR_ACCESS_DENIED`, 5: the name exists and this
    /// account may not create an instance, or another account holds it).
    /// Microsoft documents `FILE_FLAG_FIRST_PIPE_INSTANCE` as failing with `ERROR_ACCESS_DENIED` (5) while an instance of the name
    /// exists, so the ordinary second service gets 5, not 231 (`CreateNamedPipeW`, Win32 docs); the CI trial of this change measured 5
    /// for a second claim of a held name (paddock-ipc's `PipeName`, test T1, run 9595; not this function). Both texts name both causes, in the order of likelihood.
    fn pipe_refusal(name: &str, e: &std::io::Error) -> String {
        match e.raw_os_error() {
            Some(5) => format!(
                "the pipe {name} refused this account ({e}): another Pitcrew service already owns it (the usual cause: a second service was \
                 started while one runs), or another account created the name first; stop the other service, or find the account that owns the name"
            ),
            Some(231) => format!(
                "the pipe {name} is busy ({e}): another Pitcrew service or its clients hold it; stop the other service and close its clients"
            ),
            _ => format!("the pipe {name} could not be created ({e}); check that no other Pitcrew service runs"),
        }
    }

    pub async fn bind(data_dir: &std::path::Path) -> Result<Bound, super::BindError> {
        let name = super::pipe_name(data_dir);
        let held = PipeName::claim(&name, &Access::service_for_interactive_users())
            .map_err(|e| super::BindError::Pipe(pipe_refusal(&name, &e)))?;
        Ok(Bound { name: Arc::new(held) })
    }

    /// The pipe as the accept loop sees it: an instance is a fresh pipe handle, a connection the same handle with a client.
    struct Pipe(Arc<PipeName>);

    impl Endpoint for Pipe {
        type Instance = NamedPipeServer;
        type Conn = End<NamedPipeServer>;

        fn next(&mut self) -> std::io::Result<NamedPipeServer> {
            let handle = self.0.next()?;
            // SAFETY: a fresh overlapped pipe server handle that nobody else owns; tokio takes it over and registers it.
            unsafe { NamedPipeServer::from_raw_handle(handle.into_raw_handle()) }
        }

        async fn connect(&mut self, server: NamedPipeServer) -> std::io::Result<End<NamedPipeServer>> {
            server.connect().await?;
            Ok(End(server))
        }
    }

    pub async fn run_once(bound: Bound, slots: Slots, hooks: Arc<super::ServiceHooks>) -> std::convert::Infallible {
        accept_loop(&mut Pipe(bound.name), &slots, &*hooks).await
    }

    /// A disconnect ends the connection from the server side whatever the client holds: its handle stays open, the instance does not.
    /// Unread data is thrown away, so [`super::connection`] waits for the client first. A pending write that holds the handle is
    /// failed by it: measured on Windows for a raw overlapped write in `paddock-ipc` (test T4, branch `fix/ipc-listener-anchor`, CI run
    /// 9607), NOT measured here for tokio's `NamedPipeServer` or for this loop (Pitcrew is inactive in CI; the design's T6 is open).
    impl Release for End<NamedPipeServer> {
        fn release(&mut self) {
            let _ = PipeName::disconnect(self.0.as_handle());
        }
    }

    impl Accepted for End<NamedPipeServer> {
        type Served = Served<NamedPipeServer>;

        fn raw(&self) -> super::RawConnection {
            self.0.as_raw_handle() as usize
        }

        fn with_slot(self, slot: Option<Slot>) -> Served<NamedPipeServer> {
            Served::new(self, slot)
        }
    }

    impl Caller for Served<NamedPipeServer> {
        fn account_slot(&self, limits: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            let peer = match paddock_ipc::endpoint::peer_of_pipe_handle(self.inner().as_handle()) {
                Ok(peer) => peer,
                // Documented for older systems: the OS tells the account only after the first read; asked again after the hello.
                Err(paddock_ipc::PeerError::NotReady) => return Err(CallerError::NotYet),
                Err(e) => {
                    return Err(CallerError::Refused(format!(
                        "the service could not tell which account this is ({e}); it refuses the connection"
                    )))
                }
            };
            limits
                .try_acquire(&peer.account, paddock_ipc::Weight::Light)
                .map(Some)
                .map_err(|busy| {
                    CallerError::Refused(format!(
                        "this account already has {MAX_PER_ACCOUNT} connections to the service ({busy}); close one and try again"
                    ))
                })
        }

        fn free_slot(&mut self) {
            self.give_back_slot();
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::{Accepted, AccountLimits, Caller, CallerError, End, Hold, Served, Slot, Slots, SOCKET_FILE};
    use paddock_ipc::accept::{accept_loop, Endpoint, Release};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use tokio::net::{UnixListener, UnixStream};

    /// How long one probe waits for an old service to take a connection: a queue so full that it does not is still an owner.
    const PROBE: std::time::Duration = std::time::Duration::from_secs(2);
    /// How many refused connects, [`PROBE_TICK`] apart, it takes to call a socket dead. On macOS a full listen queue also answers
    /// `ECONNREFUSED` (XNU `unp_connect`), so a busy old service reads as dead on one look; one that drains within the tries reads
    /// as alive. One that stays full for all of them (an older service without a folder lock) is only caught by the install order.
    const PROBES: u32 = 5;
    const PROBE_TICK: std::time::Duration = std::time::Duration::from_millis(100);

    /// Whether something listens on the socket at `path`. Only a missing file or a connection refused on every try says nobody does;
    /// a timeout or any other error counts as listening (the probe only ever refuses; the folder lock decides between two current
    /// services). `tick` is the wait between two tries and `refused` runs after each refused try (the product waits [`PROBE_TICK`] and
    /// counts nothing; a test gives no wait and counts the tries): the number of tries is always [`PROBES`], so a test through here
    /// shows the number the product uses.
    pub(super) async fn answers(path: &std::path::Path, tick: std::time::Duration, refused: &mut (dyn FnMut(u32) + Send)) -> bool {
        answers_with(path, PROBES, tick, refused).await
    }

    /// [`answers`] with the number of tries and the pace given; `refused` runs after each refused try, before the wait (a test counts
    /// the tries there, and starts a listener between two of them).
    async fn answers_with(path: &std::path::Path, probes: u32, tick: std::time::Duration, refused: &mut (dyn FnMut(u32) + Send)) -> bool {
        for attempt in 0..probes {
            let connect = tokio::time::timeout(PROBE, tokio::net::UnixStream::connect(path)).await;
            match look(connect.ok().map(|r| r.map(drop).map_err(|e| e.kind()))) {
                Look::Gone => return false,
                Look::Refused => {
                    refused(attempt);
                    if attempt + 1 < probes {
                        tokio::time::sleep(tick).await;
                    }
                }
                Look::Alive => return true,
            }
        }
        false
    }

    /// What one connect says about the socket.
    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Look {
        /// The file is missing: nobody listens.
        Gone,
        /// Refused: nobody listens, or (macOS) a full queue; looked at again.
        Refused,
        /// Connected, timed out or any other error: an owner (the probe only ever refuses).
        Alive,
    }

    /// Reads one connect: `None` is the timeout, `Some` the OS's answer. Only a missing file and a refusal are "nobody"; a timeout is
    /// a busy owner, never a dead one.
    pub(super) fn look(connect: Option<Result<(), std::io::ErrorKind>>) -> Look {
        match connect {
            Some(Err(std::io::ErrorKind::NotFound)) => Look::Gone,
            Some(Err(std::io::ErrorKind::ConnectionRefused)) => Look::Refused,
            _ => Look::Alive,
        }
    }

    /// The listening socket, shared so the accept task can be started again after a panic.
    #[derive(Clone)]
    pub struct Bound(Arc<UnixListener>);

    pub fn hold(bound: &Bound) -> Hold {
        bound.0.clone()
    }

    pub async fn bind(socket_dir: &std::path::Path) -> Result<Bound, super::BindError> {
        bind_with(socket_dir, PROBE_TICK, &mut |_| {}).await
    }

    /// [`bind`] with the pace of the probe and its per-refusal hook given (a test counts the tries through the bind itself).
    pub(super) async fn bind_with(
        socket_dir: &std::path::Path,
        tick: std::time::Duration,
        refused: &mut (dyn FnMut(u32) + Send),
    ) -> Result<Bound, super::BindError> {
        let io = |p: &std::path::Path, e: std::io::Error| super::BindError::Io(format!("{}: {e}", p.display()));
        std::fs::create_dir_all(socket_dir).map_err(|e| io(socket_dir, e))?;
        let _ = std::fs::set_permissions(socket_dir, std::fs::Permissions::from_mode(0o700));
        let path = socket_dir.join(SOCKET_FILE);
        // A socket left by a previous run is replaced; one that still answers (an older service that holds no folder lock) is
        // not (rule 53). Two current services never get here together: `Host` holds the folder lock first.
        if std::fs::symlink_metadata(&path).is_ok() {
            if answers(&path, tick, refused).await {
                return Err(super::BindError::Probe(format!(
                    "{} is already in use by a running service that holds no folder lock (an older Pitcrew); stop it first",
                    path.display()
                )));
            }
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path).map_err(|e| io(&path, e))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| io(&path, e))?;
        Ok(Bound(Arc::new(listener)))
    }

    /// The socket as the accept loop sees it: there is no instance to make, a connection is an accepted stream.
    struct Socket(Arc<UnixListener>);

    impl Endpoint for Socket {
        type Instance = ();
        type Conn = End<UnixStream>;

        fn next(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn connect(&mut self, (): ()) -> impl std::future::Future<Output = std::io::Result<End<UnixStream>>> + Send {
            let listener = self.0.clone();
            async move { listener.accept().await.map(|(stream, _)| End(stream)) }
        }
    }

    pub async fn run_once(bound: Bound, slots: Slots, hooks: Arc<super::ServiceHooks>) -> std::convert::Infallible {
        accept_loop(&mut Socket(bound.0), &slots, &*hooks).await
    }

    /// A socket needs nothing to be released: closing it ends the connection.
    impl Release for End<UnixStream> {
        fn release(&mut self) {}
    }

    impl Accepted for End<UnixStream> {
        type Served = Served<UnixStream>;

        fn raw(&self) -> super::RawConnection {
            self.0.as_raw_fd()
        }

        fn with_slot(self, slot: Option<Slot>) -> Served<UnixStream> {
            Served::new(self, slot)
        }
    }

    /// The service runs as the user: every caller is the same account, there is nothing to cap per account.
    impl Caller for Served<UnixStream> {
        fn account_slot(&self, _: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            Ok(None)
        }

        fn free_slot(&mut self) {
            self.give_back_slot();
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    use super::{Hold, ServiceHooks, Slots};
    use std::sync::Arc;

    #[derive(Clone)]
    pub struct Bound;

    pub fn hold(_: &Bound) -> Hold {
        Arc::new(())
    }

    pub async fn bind(_: &std::path::Path) -> Result<Bound, super::BindError> {
        Err(super::BindError::Io("no local transport on this platform".into()))
    }

    pub async fn run_once(_: Bound, _: Slots, _: Arc<ServiceHooks>) -> std::convert::Infallible {
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pitcrew_core::protocol::PROTOCOL_VERSION;

    /// A stand-in stream has no account to tell apart.
    impl Caller for tokio::io::DuplexStream {
        fn account_slot(&self, _: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            Ok(None)
        }

        fn free_slot(&mut self) {}
    }

    fn limits() -> AccountLimits {
        AccountLimits::system(MAX_PER_ACCOUNT)
    }

    async fn send(c: &mut tokio::io::DuplexStream, r: &Request) {
        c.write_all(&encode_frame(r).unwrap()).await.unwrap();
    }

    async fn recv(c: &mut tokio::io::DuplexStream) -> Response {
        let mut h = [0u8; 4];
        c.read_exact(&mut h).await.unwrap();
        let mut b = vec![0u8; frame_len(h).unwrap()];
        c.read_exact(&mut b).await.unwrap();
        decode_body(&b).unwrap()
    }

    #[tokio::test]
    async fn hello_then_requests_then_a_subscription() {
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        // A stand-in supervisor answering everything with Ok and accepting subscribers.
        std::thread::spawn(move || {
            for m in rx {
                match m {
                    Msg::Request(_, reply) => {
                        let _ = reply.send(Response::Ok);
                    }
                    Msg::Subscribe(s) => {
                        let _ = s.try_send(Response::Ok);
                    }
                    _ => {}
                }
            }
        });
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(connection(server, tx.clone(), limits()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        send(&mut client, &Request::Status).await;
        assert_eq!(recv(&mut client).await, Response::Ok);
        send(&mut client, &Request::Subscribe).await;
        assert_eq!(recv(&mut client).await, Response::Ok, "subscription confirmed");
        assert_eq!(recv(&mut client).await, Response::Ok, "the pushed event");
        drop(client);
        task.await.unwrap();

        // A wrong protocol or no hello closes the connection with a reason.
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, tx.clone(), limits()));
        send(&mut client, &Request::Hello { protocol: 1 }).await;
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::ProtocolMismatch,
                ..
            })
        ));
        drop(client);
        task.await.unwrap();
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, tx.clone(), limits()));
        send(&mut client, &Request::Status).await;
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
        drop(client);
        task.await.unwrap();

        // Junk after the hello is answered and the connection closed.
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, tx, limits()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv(&mut client).await;
        client.write_all(&3u32.to_le_bytes()).await.unwrap();
        client.write_all(b"{x}").await.unwrap();
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
        task.await.unwrap();
        assert_eq!(timeout_for(&Request::Status), Duration::from_secs(120));
    }

    /// A supervisor stand-in that answers every request with `Ok`.
    fn answering_tx() -> Sender<Msg> {
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        std::thread::spawn(move || {
            for m in rx {
                if let Msg::Request(_, reply) = m {
                    let _ = reply.send(Response::Ok);
                }
            }
        });
        tx
    }

    /// What the client of a duplex pair sees of the server's close: `true` once its read gives the end of the stream.
    async fn sees_end(client: &mut tokio::io::DuplexStream, within: Duration) -> bool {
        let mut b = [0u8; 16];
        matches!(tokio::time::timeout(within, client.read(&mut b)).await, Ok(Ok(0)))
    }

    /// P6: a peer that never closes is cut at [`LINGER`], not before and not never: the service answered busy, shut its writing
    /// down, and then waits for the peer's close for [`LINGER`] and no longer.
    #[tokio::test(start_paused = true)]
    async fn p6_a_peer_that_does_not_close_is_cut_at_the_linger() {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(refuse_busy(server));
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError { code: ErrorCode::Busy, .. })
        ));
        tokio::time::advance(LINGER - Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "the service dropped the connection before the linger passed");
        tokio::time::advance(Duration::from_millis(20)).await;
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("the linger has no end")
            .unwrap();
    }

    /// P6: a peer that reads gets the whole answer and the connection ends at its close, at once.
    #[tokio::test(start_paused = true)]
    async fn p6_a_peer_that_reads_gets_the_whole_answer_and_ends_it_at_once() {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(refuse_busy(server));
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError { code: ErrorCode::Busy, .. })
        ));
        drop(client);
        // No time passes: the close alone ends it.
        tokio::time::timeout(Duration::from_millis(1), task)
            .await
            .expect("a peer that closed did not end the wait")
            .unwrap();
    }

    /// P7: a connection that says no hello is closed after [`HELLO_TIMEOUT`].
    #[tokio::test(start_paused = true)]
    async fn p7_no_hello_closes_the_connection_at_the_hello_limit() {
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(server, answering_tx(), limits()));
        assert!(
            !sees_end(&mut client, HELLO_TIMEOUT - Duration::from_millis(10)).await,
            "closed before the limit"
        );
        assert!(sees_end(&mut client, Duration::from_millis(20)).await, "not closed at the limit");
    }

    /// P7: after the hello a silent connection is closed after [`IDLE_TIMEOUT`].
    #[tokio::test(start_paused = true)]
    async fn p7_a_silent_connection_closes_at_the_idle_limit() {
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(server, answering_tx(), limits()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        assert!(
            !sees_end(&mut client, IDLE_TIMEOUT - Duration::from_millis(10)).await,
            "closed before the limit"
        );
        assert!(sees_end(&mut client, Duration::from_millis(20)).await, "not closed at the limit");
    }

    /// P7: a write to a client that does not read ends the connection after [`WRITE_TIMEOUT`].
    #[tokio::test(start_paused = true)]
    async fn p7_a_write_that_is_not_read_ends_at_the_write_limit() {
        let (client, mut server) = tokio::io::duplex(8);
        let write = tokio::spawn(async move {
            let big = Response::Error(ServiceError::new(ErrorCode::Busy, "x".repeat(4096)));
            write_frame(&mut server, &big).await
        });
        // Let the write start (and its limit begin) before time moves.
        tokio::task::yield_now().await;
        tokio::time::advance(WRITE_TIMEOUT - Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
        assert!(!write.is_finished(), "the write ended before the limit");
        tokio::time::advance(Duration::from_millis(20)).await;
        let result = tokio::time::timeout(Duration::from_secs(1), write)
            .await
            .expect("the write has no limit")
            .unwrap();
        assert!(matches!(result, Err(FrameError::Io(e)) if e.kind() == std::io::ErrorKind::TimedOut));
        drop(client);
    }

    /// A stream of a named account, for the cap per account: the account comes from the test, as the pipe's token does on Windows.
    struct Who(tokio::io::DuplexStream, &'static str);

    impl Caller for Who {
        fn account_slot(&self, limits: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            limits
                .try_acquire(&paddock_ipc::AccountId::Sid(self.1.to_string()), paddock_ipc::Weight::Light)
                .map(Some)
                .map_err(|busy| CallerError::Refused(format!("this account already has {MAX_PER_ACCOUNT} connections ({busy})")))
        }

        fn free_slot(&mut self) {}
    }

    /// `Who` as the service serves it: through the real [`Served`] with a real global slot, so a test sees the slots of [`Slots`].
    impl Release for End<Who> {
        fn release(&mut self) {}
    }

    impl Caller for Served<Who> {
        fn account_slot(&self, limits: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            self.inner().account_slot(limits)
        }

        fn free_slot(&mut self) {
            self.give_back_slot();
        }
    }

    impl AsyncRead for Who {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Who {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::pin::Pin::new(&mut self.0).poll_write(cx, buf)
        }

        fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_flush(cx)
        }

        fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }

    /// P7: the 17th connection of one account is told busy, another account is served, and a closed connection frees its slot.
    #[tokio::test(start_paused = true)]
    async fn p7_the_account_cap_refuses_the_17th_connection_of_one_account_only() {
        let limits = limits();
        let tx = answering_tx();
        let mut held = Vec::new();
        for _ in 0..MAX_PER_ACCOUNT {
            let (mut client, server) = tokio::io::duplex(4096);
            tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx.clone(), limits.clone()));
            send(
                &mut client,
                &Request::Hello {
                    protocol: PROTOCOL_VERSION,
                },
            )
            .await;
            assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
            held.push(client);
        }
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx.clone(), limits.clone()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(
            matches!(recv(&mut client).await, Response::Error(ServiceError { code: ErrorCode::Busy, .. })),
            "the 17th connection of one account"
        );
        let (mut other, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(Who(server, "S-1-5-21-2"), tx.clone(), limits.clone()));
        send(
            &mut other,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(
            matches!(recv(&mut other).await, Response::Hello { .. }),
            "another account is served"
        );
        // One of the first account's connections ends: a slot is free again.
        drop(held.pop());
        tokio::time::advance(LINGER + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        let (mut again, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx, limits));
        send(
            &mut again,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(
            matches!(recv(&mut again).await, Response::Hello { .. }),
            "a freed slot serves the next connection"
        );
    }

    /// The limits are the ones decided (pipe-owner design, WP-3, ADR 0004): the timing tests above use the constants, so a changed
    /// value is only seen here.
    #[test]
    fn the_limits_are_the_decided_ones() {
        assert_eq!(HELLO_TIMEOUT, Duration::from_secs(5));
        assert_eq!(IDLE_TIMEOUT, Duration::from_secs(60));
        assert_eq!(WRITE_TIMEOUT, Duration::from_secs(30));
        assert_eq!(LINGER, Duration::from_secs(2));
        assert_eq!(MAX_CONNECTIONS, 32);
        assert_eq!(MAX_PER_ACCOUNT, 16);
    }

    /// Lets every task that can run, run (paused time moves only when everyone waits).
    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    /// P2: 32 connections of one account that say nothing take 16 slots of that account and no more: the 17th to 32nd are told busy
    /// before any hello, and another account is served. Mutant: the account's slot is taken only after the hello, and the silent
    /// connections hold every slot until their hello limit.
    #[tokio::test(start_paused = true)]
    async fn p2_one_accounts_silent_connections_cannot_starve_another_account() {
        let limits = limits();
        let tx = answering_tx();
        let mut silent = Vec::new();
        for i in 0..32 {
            let (mut client, server) = tokio::io::duplex(4096);
            tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx.clone(), limits.clone()));
            if i >= MAX_PER_ACCOUNT {
                assert!(
                    matches!(recv(&mut client).await, Response::Error(ServiceError { code: ErrorCode::Busy, .. })),
                    "silent connection {i} of one account was not refused before its hello"
                );
            }
            silent.push(client);
        }
        let (mut other, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(Who(server, "S-1-5-21-2"), tx, limits.clone()));
        send(
            &mut other,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(
            matches!(recv(&mut other).await, Response::Hello { .. }),
            "the other account was not served"
        );
        assert_eq!(limits.running(&paddock_ipc::AccountId::Sid("S-1-5-21-1".into())), MAX_PER_ACCOUNT);
    }

    /// An ordinary connection ends by the drain too, not only a refused one: after the answer to a bad request it does not end before
    /// the client closes or [`LINGER`] passes. On Windows the release discards what the client has not read, so the answer needs this
    /// wait. Mutant: `finish` is not called by `connection`.
    #[tokio::test(start_paused = true)]
    async fn an_ordinary_connection_drains_before_it_ends() {
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, answering_tx(), limits()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        client.write_all(&3u32.to_le_bytes()).await.unwrap();
        client.write_all(b"{x}").await.unwrap();
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
        tokio::time::advance(LINGER - Duration::from_millis(10)).await;
        settle().await;
        assert!(!task.is_finished(), "the connection ended before the client could read the answer");
        tokio::time::advance(Duration::from_millis(20)).await;
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("the drain has no end")
            .unwrap();
    }

    /// The account's slot is freed after the drain, not before: an instance that lingers still counts for its account. Mutant: the
    /// slot is dropped when the connection has been served, before `finish`.
    #[tokio::test(start_paused = true)]
    async fn the_account_slot_is_held_until_the_drain_has_ended() {
        let limits = limits();
        let account = paddock_ipc::AccountId::Sid("S-1-5-21-1".into());
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(Who(server, "S-1-5-21-1"), answering_tx(), limits.clone()));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        client.write_all(&3u32.to_le_bytes()).await.unwrap();
        client.write_all(b"{x}").await.unwrap();
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
        settle().await;
        assert_eq!(
            limits.running(&account),
            1,
            "the slot was freed while the connection still lingered"
        );
        tokio::time::advance(LINGER + Duration::from_millis(10)).await;
        tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap();
        assert_eq!(limits.running(&account), 0);
    }

    /// A task of the restart loop that panics at once.
    fn panicking_task() -> tokio::task::JoinHandle<std::convert::Infallible> {
        tokio::spawn(async {
            if true {
                panic!("the accept task failed (a test)");
            }
            std::future::pending().await
        })
    }

    /// P3: one panic of the accept task gives one note and one pause of 250 ms before the restart. Mutant: no pause (the restarts run
    /// away) or no note.
    #[tokio::test(start_paused = true)]
    async fn the_accept_task_is_restarted_with_one_note_and_one_pause_per_panic() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let notes = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let (s, n) = (starts.clone(), notes.clone());
        let looping = tokio::spawn(keep_running(
            move || {
                s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                panicking_task()
            },
            move |line| n.lock().unwrap().push(line),
        ));
        settle().await;
        assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 1, "the restart did not wait");
        assert_eq!(notes.lock().unwrap().len(), 1);
        assert!(notes.lock().unwrap()[0].contains("panicked"), "{:?}", notes.lock().unwrap());
        tokio::time::advance(Duration::from_millis(240)).await;
        settle().await;
        assert_eq!(
            starts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "restarted before the pause was over"
        );
        tokio::time::advance(Duration::from_millis(20)).await;
        settle().await;
        assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 2, "not restarted after the pause");
        // The second panic within the minute is not noted again.
        assert_eq!(notes.lock().unwrap().len(), 1, "{:?}", notes.lock().unwrap());
        looping.abort();
    }

    /// P3: a restarted task that ran for [`RESTART_STABLE`] before it died is restarted after the first pause again, not after the
    /// largest. Mutant: the pause is never reset.
    #[tokio::test(start_paused = true)]
    async fn a_task_that_ran_a_while_is_restarted_after_the_first_pause_again() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // Each started task waits for its own signal and then panics: the test says when it dies.
        let signals = Arc::new(std::sync::Mutex::new(Vec::<tokio::sync::oneshot::Sender<()>>::new()));
        let (s, g) = (starts.clone(), signals.clone());
        let looping = tokio::spawn(keep_running(
            move || {
                s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (die, dies) = tokio::sync::oneshot::channel::<()>();
                g.lock().unwrap().push(die);
                tokio::spawn(async move {
                    let _ = dies.await;
                    if true {
                        panic!("the accept task failed after a while (a test)");
                    }
                    std::future::pending().await
                })
            },
            |_| {},
        ));
        settle().await;
        for round in 1..=4 {
            assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), round);
            // The task has run for longer than RESTART_STABLE when it dies; the restart must then follow within the first pause
            // (250 ms) every time.
            tokio::time::advance(RESTART_STABLE + Duration::from_secs(1)).await;
            settle().await;
            let die = signals.lock().unwrap().pop().unwrap();
            die.send(()).unwrap();
            settle().await;
            tokio::time::advance(Duration::from_millis(260)).await;
            settle().await;
        }
        assert_eq!(
            starts.load(std::sync::atomic::Ordering::SeqCst),
            5,
            "a long run did not reset the pause"
        );
        looping.abort();
    }

    /// P2: connections of one account that its cap refuses give their GLOBAL slot back at once, through the real [`Slots`] and the real
    /// [`Served`]: 16 silent connections plus 16 refused ones that never close leave 16 slots for another account. Mutant: the refused
    /// arms of `connection` do not call `free_slot` (the refused connections hold their slots through the answer and the linger).
    #[tokio::test(start_paused = true)]
    async fn p2_refused_connections_give_their_global_slot_back() {
        let slots = Slots::new(MAX_CONNECTIONS);
        let (limits, tx) = (limits(), answering_tx());
        let mut clients = Vec::new();
        for i in 0..MAX_CONNECTIONS {
            let slot = slots.try_acquire().expect("a slot of the 32, as the accept loop takes it");
            let (mut client, server) = tokio::io::duplex(4096);
            tokio::spawn(connection(
                Served::new(End(Who(server, "S-1-5-21-1")), Some(slot)),
                tx.clone(),
                limits.clone(),
            ));
            if i >= MAX_PER_ACCOUNT {
                assert!(matches!(
                    recv(&mut client).await,
                    Response::Error(ServiceError { code: ErrorCode::Busy, .. })
                ));
            }
            clients.push(client);
        }
        settle().await;
        assert_eq!(
            slots.in_use(),
            MAX_PER_ACCOUNT,
            "the refused connections still hold global slots while they linger"
        );
        assert!(slots.try_acquire().is_some(), "another account's connection found no slot");
    }

    /// The connection an account's cap refuses is drained like any other: the Busy answer must be readable before the end. Mutant:
    /// no `finish` after the refusal (on Windows the release would discard the unread answer).
    #[tokio::test(start_paused = true)]
    async fn an_account_refused_connection_drains_before_it_ends() {
        let (limits, tx) = (limits(), answering_tx());
        let mut held = Vec::new();
        for _ in 0..MAX_PER_ACCOUNT {
            let (mut client, server) = tokio::io::duplex(4096);
            tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx.clone(), limits.clone()));
            send(
                &mut client,
                &Request::Hello {
                    protocol: PROTOCOL_VERSION,
                },
            )
            .await;
            assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
            held.push(client);
        }
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(Who(server, "S-1-5-21-1"), tx, limits));
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError { code: ErrorCode::Busy, .. })
        ));
        tokio::time::advance(LINGER - Duration::from_millis(10)).await;
        settle().await;
        assert!(!task.is_finished(), "the refused connection ended before its answer could be read");
        tokio::time::advance(Duration::from_millis(20)).await;
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("the drain has no end")
            .unwrap();
    }

    /// A stream whose account the OS tells only after the first message: the first ask is `NotYet`, the next gives a slot (or, with
    /// `forever`, `NotYet` again).
    struct Late {
        io: Who,
        asked: Arc<std::sync::atomic::AtomicUsize>,
        forever: bool,
    }

    impl Caller for Late {
        fn account_slot(&self, limits: &AccountLimits) -> Result<Option<paddock_ipc::Permit>, CallerError> {
            let first = self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            if first || self.forever {
                return Err(CallerError::NotYet);
            }
            self.io.account_slot(limits)
        }

        fn free_slot(&mut self) {}
    }

    impl AsyncRead for Late {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Late {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::pin::Pin::new(&mut self.io).poll_write(cx, buf)
        }

        fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_flush(cx)
        }

        fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_shutdown(cx)
        }
    }

    /// Where the OS does not tell the account before the first message, the slot is taken after the hello (and held to the end).
    /// Mutant I3: no take after the hello, so no account is ever capped on such a system.
    #[tokio::test(start_paused = true)]
    async fn an_account_the_os_tells_late_is_counted_after_the_hello() {
        let limits = limits();
        let account = paddock_ipc::AccountId::Sid("S-1-5-21-1".into());
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(
            Late {
                io: Who(server, "S-1-5-21-1"),
                asked: asked.clone(),
                forever: false,
            },
            answering_tx(),
            limits.clone(),
        ));
        settle().await;
        assert_eq!(limits.running(&account), 0, "counted before the OS could tell");
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        assert_eq!(limits.running(&account), 1, "not counted after the hello");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// An account that the OS cannot tell even after the hello is refused, not served uncounted.
    #[tokio::test(start_paused = true)]
    async fn an_account_that_stays_unknown_after_the_hello_is_refused() {
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(
            Late {
                io: Who(server, "S-1-5-21-1"),
                asked: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                forever: true,
            },
            answering_tx(),
            limits(),
        ));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError { code: ErrorCode::Busy, .. })
        ));
    }

    /// P3: the restart pauses are 250, 500 and 1000 ms and then stay at 1000 ms (inside the app's 3 s window). Mutants: a pause that is
    /// always reset (250 each time) and a cap of 5 s (2000 ms at the fourth).
    #[tokio::test(start_paused = true)]
    async fn the_restart_pauses_double_to_one_second_and_stay() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let s = starts.clone();
        let looping = tokio::spawn(keep_running(
            move || {
                s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                panicking_task()
            },
            |_| {},
        ));
        settle().await;
        let mut expected = 1;
        assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), expected);
        for pause_ms in [250u64, 500, 1000, 1000, 1000] {
            tokio::time::advance(Duration::from_millis(pause_ms - 10)).await;
            settle().await;
            assert_eq!(
                starts.load(std::sync::atomic::Ordering::SeqCst),
                expected,
                "restarted before a pause of {pause_ms} ms was over"
            );
            tokio::time::advance(Duration::from_millis(20)).await;
            settle().await;
            expected += 1;
            assert_eq!(
                starts.load(std::sync::atomic::Ordering::SeqCst),
                expected,
                "not restarted after a pause of {pause_ms} ms"
            );
        }
        looping.abort();
    }

    /// P3: a task that panics every time is noted once a minute, not at every restart. Mutant: a note per restart.
    #[tokio::test(start_paused = true)]
    async fn a_crash_loop_of_the_accept_task_is_noted_once_a_minute() {
        let notes = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let n = notes.clone();
        let looping = tokio::spawn(keep_running(panicking_task, move |line| n.lock().unwrap().push(line)));
        settle().await;
        for _ in 0..30 {
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
        }
        let at_half_a_minute = notes.lock().unwrap().len();
        assert_eq!(at_half_a_minute, 1, "{:?}", notes.lock().unwrap());
        for _ in 0..40 {
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
        }
        assert_eq!(
            notes.lock().unwrap().len(),
            2,
            "one more note after the minute: {:?}",
            notes.lock().unwrap()
        );
        assert!(notes.lock().unwrap()[1].contains("more failures"), "{:?}", notes.lock().unwrap());
        looping.abort();
    }

    /// An unreadable first message is answered before the connection ends (ratchet I24).
    #[tokio::test(start_paused = true)]
    async fn an_unreadable_hello_gets_an_answer() {
        let (mut client, server) = tokio::io::duplex(4096);
        tokio::spawn(connection(server, answering_tx(), limits()));
        client.write_all(&3u32.to_le_bytes()).await.unwrap();
        client.write_all(b"{x}").await.unwrap();
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
    }
}

#[cfg(test)]
mod pipe_name_tests {
    use super::{pipe_name_for, PIPE_NAME};
    use std::path::Path;

    #[test]
    fn the_installed_folder_keeps_the_pipe_and_any_other_folder_gets_its_own() {
        let installed = Path::new(r"C:\ProgramData\Pitcrew");
        assert_eq!(pipe_name_for(installed, Some(installed)), PIPE_NAME);
        assert_eq!(pipe_name_for(Path::new(r"c:\programdata\pitcrew\"), Some(installed)), PIPE_NAME);
        let test = pipe_name_for(Path::new(r"C:\Temp\pitcrew-transport-42"), Some(installed));
        assert!(
            test.starts_with(&format!("{PIPE_NAME}-")) && test.len() == PIPE_NAME.len() + 17,
            "{test}"
        );
        assert_eq!(
            test,
            pipe_name_for(Path::new(r"C:\Temp\pitcrew-transport-42"), Some(installed)),
            "stable"
        );
        assert_ne!(test, pipe_name_for(Path::new(r"C:\Temp\pitcrew-transport-43"), Some(installed)));
        assert_ne!(
            pipe_name_for(installed, None),
            PIPE_NAME,
            "no ProgramData: never the installed pipe"
        );
    }
}

#[cfg(all(test, unix))]
mod socket_owner_tests {
    use super::{serve, SOCKET_FILE};
    use std::time::{Duration, Instant};

    /// Connects once the service listens (it announces nothing): bounded polling on the condition.
    async fn connect_when_listening(path: &std::path::Path) -> tokio::net::UnixStream {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match tokio::net::UnixStream::connect(path).await {
                Ok(s) => return s,
                Err(e) => {
                    assert!(Instant::now() < deadline, "the service did not listen: {e}");
                    tokio::task::yield_now().await;
                }
            }
        }
    }

    /// `serve` called twice on one folder must not unlink a live service's socket (rule 53). Reproduction: today the second
    /// bind replaces it.
    #[tokio::test]
    async fn a_second_serve_never_takes_the_socket_from_a_live_one() {
        let dir = paddock_testkit::canonical_tempdir();
        let path = dir.join(SOCKET_FILE);
        let (tx, _rx) = std::sync::mpsc::channel();
        let first = tokio::spawn(serve(tx.clone(), dir.to_path_buf()));
        drop(connect_when_listening(&path).await);
        let second = tokio::time::timeout(Duration::from_secs(5), serve(tx, dir.to_path_buf())).await;
        assert!(
            matches!(second, Ok(Err(_))),
            "the second serve took a live service's socket: {second:?}"
        );
        first.abort();
    }

    /// The probe's loop through the product's own entry (`answers`, which gives the number of tries): a socket refused on every try
    /// is tried FIVE times and reads dead, and one whose owner starts answering between two tries reads alive (a busy owner on macOS
    /// answers `ECONNREFUSED` while its queue is full). Five is a literal on purpose: a test that compared with `PROBES` would pass
    /// for any value. The pace is zero here: the count of tries is what is checked, never the time.
    #[tokio::test]
    async fn a_refused_socket_is_tried_five_times_and_one_that_starts_answering_reads_alive() {
        use super::platform::answers;
        let dir = paddock_testkit::canonical_tempdir();
        let path = dir.join(SOCKET_FILE);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap()); // the file stays, nobody listens: ECONNREFUSED
        let mut tries = 0;
        assert!(
            !answers(&path, Duration::ZERO, &mut |_| tries += 1).await,
            "a stale socket read as alive"
        );
        assert_eq!(tries, 5, "the probe did not try five times");
        let mut revived = None;
        let alive = answers(&path, Duration::ZERO, &mut |attempt| {
            if attempt == 1 {
                std::fs::remove_file(&path).unwrap();
                revived = Some(std::os::unix::net::UnixListener::bind(&path).unwrap());
            }
        })
        .await;
        assert!(alive, "an owner that started answering between two tries read as dead");
        drop(revived);
    }

    /// Review 4, N4: the same count through the BIND (the product's call site of the probe): a socket file nobody listens on is looked
    /// at five times by `bind` and then replaced; a socket something listens on refuses the bind after one look, and stays.
    #[tokio::test]
    async fn the_bind_looks_five_times_at_a_dead_socket_and_replaces_it_and_refuses_a_live_one() {
        use super::platform::bind_with;
        let dir = paddock_testkit::canonical_tempdir();
        let path = dir.join(SOCKET_FILE);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let mut tries = 0;
        let bound = bind_with(&dir, Duration::ZERO, &mut |_| tries += 1)
            .await
            .expect("a dead socket was not replaced");
        assert_eq!(tries, 5, "the bind did not look five times");
        let second = bind_with(&dir, Duration::ZERO, &mut |_| tries += 1).await;
        assert!(matches!(second, Err(super::BindError::Probe(_))), "a live socket was replaced");
        assert_eq!(tries, 5, "a live socket was looked at again");
        drop(bound);
    }

    /// A timeout is a busy owner, never a dead one; only a missing file and a refusal say nobody (read through the product's own
    /// reading of one connect).
    #[test]
    fn a_timeout_reads_as_an_owner_and_only_missing_or_refused_as_nobody() {
        use super::platform::{look, Look};
        use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied};
        assert_eq!(look(None), Look::Alive, "a timeout read as dead");
        assert_eq!(look(Some(Ok(()))), Look::Alive);
        assert_eq!(look(Some(Err(PermissionDenied))), Look::Alive);
        assert_eq!(look(Some(Err(NotFound))), Look::Gone);
        assert_eq!(look(Some(Err(ConnectionRefused))), Look::Refused);
    }

    /// Any answer that is neither "missing" nor "refused" reads as a live owner at once (the probe only ever refuses): a path below a
    /// file gives `ENOTDIR`, which is not looked at again. A missing socket reads dead at once.
    #[tokio::test]
    async fn any_other_connect_error_reads_as_a_live_owner_and_a_missing_socket_as_dead() {
        use super::platform::answers;
        let dir = paddock_testkit::canonical_tempdir();
        let file = dir.join("plain");
        std::fs::write(&file, b"x").unwrap();
        let mut tries = 0;
        assert!(answers(&file.join(SOCKET_FILE), Duration::ZERO, &mut |_| tries += 1).await);
        assert_eq!(tries, 0, "an error that is not a refusal was tried again");
        assert!(!answers(&dir.join("none.sock"), Duration::ZERO, &mut |_| tries += 1).await);
        assert_eq!(tries, 0);
    }

    /// The socket is made 0600 (only the user who runs the agent): the bind leaves the umask's mode, so the explicit chmod is what
    /// makes it so.
    #[tokio::test]
    async fn the_bound_socket_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::canonical_tempdir();
        let _bound = super::bind(&dir).await.unwrap();
        let mode = std::fs::symlink_metadata(dir.join(SOCKET_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
