//! The app ↔ service transport (ADR 0004): a named pipe on Windows, a Unix socket elsewhere, carrying
//! `pitcrew_core::protocol` frames.
//!
//! - Windows: `\\.\pipe\pitcrew`, created as the first instance (nobody can have squatted the name), remote clients
//!   rejected, with the security descriptor [`PIPE_SDDL`]: full access for SYSTEM, Administrators and the pipe's
//!   owner, read and write data (and no right to create a pipe instance) for interactive users (the logged-on user's app),
//!   nothing for anyone else (services, network logons, other sessions' non-interactive tokens). The ACL only decides who may
//!   connect; **who may ask for what is decided per request from the caller's identity** ([`crate::caller`], rule 77).
//! - Unix: `<socket folder>/pitcrew.sock` (the data folder, or `$XDG_RUNTIME_DIR/pitcrew` on Linux) in a 0700 folder, the socket itself 0600: only the user who runs the agent.
//! - Every request after the hello passes [`crate::caller::authorise`] before the supervisor sees it; a refusal is answered with
//!   `PermissionDenied` and logged with the caller's account and the request's name (never its content).
//! - Every connection starts with a hello; frames are bounded by `MAX_FRAME`; at most [`MAX_CONNECTIONS`] at once.
//!   A subscribed connection receives pushed events until either side closes it.

use crate::caller::{authorise, Caller};
use crate::supervisor::Msg;
use pitcrew_core::protocol::{decode_body, encode_frame, frame_len, ErrorCode, FrameError, Request, Response, ServiceError};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Semaphore;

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
/// The pipe's security descriptor (SDDL): SYSTEM, Administrators and the owner full access; interactive users read and write
/// data with exactly [`pitcrew_core::service_paths::PIPE_CLIENT_ACCESS`] (`0x12019b`), the narrowest access the app needs.
/// `GRGW` would include `FILE_CREATE_PIPE_INSTANCE` (`GENERIC_WRITE` has `FILE_APPEND_DATA`, the same bit on a pipe), so no
/// interactive user can create a second instance of the LIVE pipe. The ACL is not the authorisation: it lets the app connect,
/// and every request is then judged by the caller's identity ([`crate::caller`]). It closes only that instance bit: an account can
/// still create the pipe's NAME before the service starts (the service then refuses to start and says so), and a client handle
/// kept open across a restart may keep an old instance alive (not measured).
pub const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x12019b;;;IU)";

/// How long a client has to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(30);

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
    s.write_all(&bytes).await?;
    s.flush().await?;
    Ok(())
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

/// Refusals are logged once per request kind per connection; the rest are counted and summed up when the connection ends (a
/// program that retries a refused request in a loop must not fill the service log).
#[derive(Default)]
struct RefusalLog {
    seen: std::collections::HashMap<&'static str, u32>,
}

impl RefusalLog {
    fn note(&mut self, kind: &'static str, caller: &Caller, why: &str) {
        let n = self.seen.entry(kind).or_insert(0);
        *n += 1;
        if *n == 1 {
            eprintln!("pitcrew-service: refused {kind} from {}: {why}", caller.describe());
        }
    }

    fn flush(self, caller: Option<&Caller>) {
        let who = caller.map_or_else(|| "an unidentified caller".to_string(), Caller::describe);
        for (kind, n) in self.seen {
            if n > 1 {
                eprintln!("pitcrew-service: refused {kind} from {who} {} more times on this connection", n - 1);
            }
        }
    }
}

/// Serves one connection. `identify` says who the caller is; it is asked once, when the first request that changes something
/// arrives (the OS can tell only after the client's first bytes).
pub async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send>(stream: S, tx: Sender<Msg>, identify: impl FnOnce() -> Caller + Send) {
    let mut refusals = RefusalLog::default();
    let mut caller = None;
    serve_connection(stream, tx, identify, &mut caller, &mut refusals).await;
    refusals.flush(caller.as_ref());
}

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin + Send>(
    mut stream: S,
    tx: Sender<Msg>,
    identify: impl FnOnce() -> Caller + Send,
    caller: &mut Option<Caller>,
    refusals: &mut RefusalLog,
) {
    let mut identify = Some(identify);
    // The stand-in for a request that changes nothing: the check does not read the caller for it.
    let not_asked = Caller::Unreadable("not asked: the request changes nothing".into());
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, read_frame(&mut stream)).await {
        Ok(Ok(r)) => r,
        _ => return,
    };
    let Request::Hello { protocol } = hello else {
        let _ = write_frame(
            &mut stream,
            &Response::Error(ServiceError::new(ErrorCode::BadRequest, "say hello first")),
        )
        .await;
        return;
    };
    let answer = pitcrew_core::protocol::answer_hello(protocol, crate::supervisor::SERVICE_VERSION);
    let ok = matches!(answer, Response::Hello { .. });
    if write_frame(&mut stream, &answer).await.is_err() || !ok {
        return;
    }
    loop {
        let req = match read_frame(&mut stream).await {
            Ok(r) => r,
            Err(FrameError::Malformed(m)) => {
                // A request this service does not understand: answer and close (the stream may be out of step).
                let _ = write_frame(
                    &mut stream,
                    &Response::Error(ServiceError::new(ErrorCode::BadRequest, format!("the request is not valid: {m}"))),
                )
                .await;
                return;
            }
            Err(_) => return,
        };
        if req == Request::Subscribe {
            subscribed(stream, tx).await;
            return;
        }
        let wait = timeout_for(&req);
        // The caller is read when the first request that changes something arrives: the OS can tell only after the client's
        // first bytes, and a reader of status needs no identity.
        let who: &Caller = if req.mutates() {
            caller.get_or_insert_with(|| {
                identify
                    .take()
                    .map_or_else(|| Caller::Unreadable("the caller was not asked".into()), |f| f())
            })
        } else {
            &not_asked
        };
        let (kind, admin) = (req.kind(), req.requires_admin());
        let req = match authorise(req, who) {
            Ok(req) => req,
            Err(refusal) => {
                refusals.note(kind, who, &refusal.message);
                if write_frame(&mut stream, &Response::Error(refusal)).await.is_err() {
                    return;
                }
                continue;
            }
        };
        if admin {
            eprintln!("pitcrew-service: accepted {kind} from {}", who.describe());
        }
        let (otx, orx) = tokio::sync::oneshot::channel();
        if tx.send(Msg::Request(Box::new(req), otx)).is_err() {
            let _ = write_frame(
                &mut stream,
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
        if write_frame(&mut stream, &resp).await.is_err() {
            return;
        }
    }
}

async fn subscribed<S: AsyncRead + AsyncWrite + Unpin + Send>(stream: S, tx: Sender<Msg>) {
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

/// Accepts connections until the runtime shuts down.
pub async fn serve(tx: Sender<Msg>, socket_dir: std::path::PathBuf) -> Result<(), String> {
    serve_gated(tx, socket_dir, Gate::default()).await
}

/// [`serve`] with the act gate `gate` (test only; none in a shipped build).
pub(crate) async fn serve_gated(tx: Sender<Msg>, socket_dir: std::path::PathBuf, gate: Gate) -> Result<(), String> {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    platform::serve(tx, socket_dir, permits, gate).await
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

/// How long the accept loop rests after an endpoint failed, before it asks again.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// Failed accepts in a row after which the endpoint counts as broken.
const MAX_ACCEPT_FAILURES: u32 = 50;

/// Where connections come from on this OS: the named pipe or the Unix socket (a fake in the tests).
trait Endpoint: Send {
    /// One accepted connection.
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    /// Waits for the next client. After an error the next call starts afresh.
    fn next(&mut self) -> impl std::future::Future<Output = std::io::Result<Self::Stream>> + Send;

    /// The OS handle of a connection, valid while the stream lives.
    fn raw(stream: &Self::Stream) -> RawConnection;

    /// Who is on the other end of the connection with the handle `raw`.
    fn caller(raw: RawConnection) -> Caller;

    /// Lets a served connection go: when this returns, the OS holds nothing for it any more.
    fn end(stream: Self::Stream) -> impl std::future::Future<Output = ()> + Send {
        drop(stream);
        std::future::ready(())
    }
}

/// Accepts connections from `endpoint` until the runtime shuts down. A client is taken only when it has a place, so there are never
/// more than [`MAX_CONNECTIONS`] and the one that waits. A failed accept is one client's, or passes: only an endpoint that fails
/// [`MAX_ACCEPT_FAILURES`] times in a row is an error.
async fn accept_loop<E: Endpoint>(mut endpoint: E, tx: Sender<Msg>, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
    let mut failures = 0u32;
    loop {
        let Ok(permit) = permits.clone().acquire_owned().await else {
            return Ok(());
        };
        let stream = match endpoint.next().await {
            Ok(stream) => stream,
            Err(e) => {
                failures += 1;
                if failures >= MAX_ACCEPT_FAILURES {
                    return Err(format!("the endpoint keeps failing: {e}"));
                }
                eprintln!("pitcrew-service: a connection could not be accepted ({failures} in a row): {e}");
                tokio::time::sleep(ACCEPT_PAUSE).await;
                continue;
            }
        };
        failures = 0;
        let (tx, gate) = (tx.clone(), gate.clone());
        tokio::spawn(async move {
            let mut stream = stream;
            // The handle lives as long as `stream`, which only `end` lets go.
            let raw = E::raw(&stream);
            gate.hold(raw).await;
            connection(&mut stream, tx, move || E::caller(raw)).await;
            // The place is free only after this: places limit what the OS holds for this endpoint.
            E::end(stream).await;
            drop(permit);
        });
    }
}

#[cfg(windows)]
mod platform {
    //! The named pipe with its ACL. The name, its access list and every instance are `paddock_ipc`'s ([`PipeName`]); the only
    //! unsafe code hands a fresh instance to tokio.
    #![allow(unsafe_code)]

    use super::{accept_loop, Caller, Endpoint, Gate, Msg, RawConnection, PIPE_SDDL};
    use paddock_ipc::endpoint::{Access, PipeName};
    use std::os::windows::io::{AsHandle, AsRawHandle, IntoRawHandle, RawHandle};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use tokio::net::windows::named_pipe::NamedPipeServer;
    use tokio::sync::Semaphore;

    struct Pipe {
        /// Holds the name while no instance waits.
        name: PipeName,
        /// The instance that waits for the next client; `None` after a failure: the next call makes one.
        waiting: Option<NamedPipeServer>,
    }

    impl Pipe {
        /// Claims `name` with the service's access list and makes the instance that waits for the first client.
        fn claim(name: &str) -> std::io::Result<Pipe> {
            let access = Access {
                sddl: PIPE_SDDL.into(),
                ..Access::service_for_interactive_users()
            };
            let mut pipe = Pipe {
                name: PipeName::claim(name, &access)?,
                waiting: None,
            };
            pipe.waiting = Some(pipe.instance()?);
            Ok(pipe)
        }

        fn instance(&self) -> std::io::Result<NamedPipeServer> {
            let fresh = self.name.next()?;
            // SAFETY: a fresh overlapped pipe instance that nobody else owns; tokio takes it over.
            unsafe { NamedPipeServer::from_raw_handle(fresh.into_raw_handle()) }
        }
    }

    impl Endpoint for Pipe {
        type Stream = NamedPipeServer;

        async fn next(&mut self) -> std::io::Result<NamedPipeServer> {
            let server = match self.waiting.take() {
                Some(waiting) => waiting,
                None => self.instance()?,
            };
            server.connect().await?;
            // The next client's instance; when it cannot be made, the next call tries again and reports it.
            self.waiting = self.instance().ok();
            Ok(server)
        }

        fn raw(stream: &NamedPipeServer) -> RawConnection {
            stream.as_raw_handle() as usize
        }

        /// The pipe client's own token (rule 77): the pipe's ACL lets every interactive user connect.
        fn caller(raw: RawConnection) -> Caller {
            crate::caller::level_of_pipe(raw as RawHandle)
        }

        /// Dropping a tokio pipe leaves a pending write running, and that write holds the handle and its instance for as long as
        /// the client neither reads nor closes. So such a write gets [`LAST_WRITE_WAIT`] and is then ended by the disconnect.
        /// Without a pending write there is no disconnect: it would lose a reply the client has not read yet.
        async fn end(stream: NamedPipeServer) {
            if tokio::time::timeout(LAST_WRITE_WAIT, last_write_done(&stream)).await.is_err() {
                match PipeName::disconnect(stream.as_handle()) {
                    Ok(()) => last_write_done(&stream).await,
                    Err(e) => eprintln!("pitcrew-service: a client that does not read could not be disconnected: {e}"),
                }
            }
        }
    }

    /// How long a client has to read the last reply when the pipe's buffer does not hold it.
    const LAST_WRITE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    /// Waits until no write is pending on `server` (a write that failed is over too). `writable()` alone does not tell: it stays
    /// ready until a write is refused. An empty write is refused while another is pending, and sends no byte when none is.
    async fn last_write_done(server: &NamedPipeServer) {
        while server.writable().await.is_ok() {
            match server.try_write(&[]) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                _ => return,
            }
        }
    }

    pub async fn serve(tx: Sender<Msg>, data_dir: std::path::PathBuf, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
        let name = super::pipe_name(&data_dir);
        let pipe =
            Pipe::claim(&name).map_err(|e| format!("the pipe {name} could not be created ({e}); is another Pitcrew service running?"))?;
        accept_loop(pipe, tx, permits, gate).await
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs::File;
        use std::io::Read;
        use std::time::{Duration, Instant};
        use tokio::io::AsyncWriteExt;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Pipes::GetNamedPipeHandleStateW;

        /// One served client of a pipe of its own (never the service's name): the endpoint, the server end, the client's end.
        async fn served(tag: &str) -> (Pipe, NamedPipeServer, File) {
            let name = format!(r"\\.\pipe\paddock-test-pitcrew-{tag}-{}", std::process::id());
            let mut pipe = Pipe::claim(&name).unwrap();
            // A plain file: tokio's client reads ahead by itself, and this one must not read.
            let client = File::options().read(true).write(true).open(&name).unwrap();
            let server = pipe.next().await.unwrap();
            (pipe, server, client)
        }

        /// How many instances the pipe has now.
        fn instances(pipe: &Pipe) -> u32 {
            let raw = HANDLE(pipe.waiting.as_ref().unwrap().as_raw_handle());
            let mut current = 0u32;
            // SAFETY: a valid pipe handle; only the number of instances is asked for.
            unsafe { GetNamedPipeHandleStateW(raw, None, Some(&mut current), None, None, None) }.unwrap();
            current
        }

        /// A client that never reads must not keep the server's end once the service let the connection go: with a write that stays
        /// pending (1 MiB), with a full buffer (64 KiB, the pipe's size) and with an empty one. Judged by the pipe's own count.
        #[tokio::test]
        async fn a_client_that_does_not_read_keeps_no_instance() {
            for len in [1024 * 1024, 64 * 1024, 0] {
                let (pipe, mut server, client) = served(&format!("unread-{len}")).await;
                let connected = instances(&pipe);
                server.write_all(&vec![7u8; len]).await.unwrap();
                tokio::time::pause();
                Pipe::end(server).await;
                tokio::time::resume();
                // The end of the read that tokio cancels arrives with a later turn of the runtime.
                let hang = Instant::now() + Duration::from_secs(30); // conformance: hang-guard — the count falls at once, 30 s
                while instances(&pipe) == connected {
                    assert!(
                        Instant::now() < hang,
                        "{len} unread bytes keep the instance ({connected} instances)"
                    );
                    tokio::task::yield_now().await;
                }
                assert_eq!(instances(&pipe), connected - 1, "{len} unread bytes");
                drop(client);
            }
        }

        /// The fault itself, without [`Pipe::end`]: a server end that is only dropped lives on in its pending write. The client gets all
        /// of it afterwards, far more than the pipe's buffer holds.
        #[tokio::test]
        async fn control_a_dropped_server_end_lives_on_in_its_pending_write() {
            let len = 1024 * 1024;
            let (pipe, mut server, mut client) = served("dropped").await;
            let connected = instances(&pipe);
            server.write_all(&vec![7u8; len]).await.unwrap();
            drop(server);
            assert_eq!(instances(&pipe), connected, "the pending write holds the instance");
            let got = tokio::task::spawn_blocking(move || client.read_exact(&mut vec![0u8; len]))
                .await
                .unwrap();
            got.expect("the write of the dropped end went on");
        }

        /// The control: a client that reads gets every byte, one that reads only after the end too.
        #[tokio::test]
        async fn a_client_that_reads_loses_nothing() {
            for (len, late) in [(1024 * 1024, false), (64 * 1024, true), (100, true)] {
                let (_pipe, mut server, mut client) = served(&format!("read-{len}")).await;
                let read = move || {
                    let mut got = Vec::new();
                    client.read_to_end(&mut got).map(|_| got.len())
                };
                server.write_all(&vec![7u8; len]).await.unwrap();
                let got = if late {
                    Pipe::end(server).await;
                    tokio::task::spawn_blocking(read).await.unwrap()
                } else {
                    let reader = tokio::task::spawn_blocking(read);
                    Pipe::end(server).await;
                    reader.await.unwrap()
                };
                assert_eq!(got.unwrap(), len);
            }
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::{accept_loop, Caller, Endpoint, Gate, Msg, RawConnection, SOCKET_FILE};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::Semaphore;

    impl Endpoint for UnixListener {
        type Stream = UnixStream;

        async fn next(&mut self) -> std::io::Result<UnixStream> {
            self.accept().await.map(|(stream, _)| stream)
        }

        fn raw(stream: &UnixStream) -> RawConnection {
            stream.as_raw_fd()
        }

        /// The socket is the service's own user's (mode 0600 in a 0700 folder): nobody else can connect.
        fn caller(_: RawConnection) -> Caller {
            Caller::local()
        }
    }

    pub async fn serve(tx: Sender<Msg>, socket_dir: std::path::PathBuf, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
        std::fs::create_dir_all(&socket_dir).map_err(|e| format!("{}: {e}", socket_dir.display()))?;
        let _ = std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700));
        let path = socket_dir.join(SOCKET_FILE);
        // A socket left by a previous run.
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))?;
        accept_loop(listener, tx, permits, gate).await
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    pub async fn serve(
        _: std::sync::mpsc::Sender<super::Msg>,
        _: std::path::PathBuf,
        _: std::sync::Arc<tokio::sync::Semaphore>,
        _: super::Gate,
    ) -> Result<(), String> {
        Err("no local transport on this platform".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pitcrew_core::protocol::PROTOCOL_VERSION;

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
        let task = tokio::spawn(connection(server, tx.clone(), Caller::local));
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
        let task = tokio::spawn(connection(server, tx.clone(), Caller::local));
        send(&mut client, &Request::Hello { protocol: 1 }).await;
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::ProtocolMismatch,
                ..
            })
        ));
        task.await.unwrap();
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, tx.clone(), Caller::local));
        send(&mut client, &Request::Status).await;
        assert!(matches!(
            recv(&mut client).await,
            Response::Error(ServiceError {
                code: ErrorCode::BadRequest,
                ..
            })
        ));
        task.await.unwrap();

        // Junk after the hello is answered and the connection closed.
        let (mut client, server) = tokio::io::duplex(4096);
        let task = tokio::spawn(connection(server, tx, Caller::local));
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
}

#[cfg(test)]
mod caller_tests {
    use super::*;
    use pitcrew_core::protocol::PROTOCOL_VERSION;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    /// Serves one connection of `caller` against a stand-in supervisor that answers `Ok` and counts what it saw; returns the
    /// answers to `requests` (after the hello) and how many requests reached the supervisor.
    async fn run(caller: Caller, requests: Vec<Request>) -> (Vec<Response>, usize) {
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        let seen = Arc::new(AtomicUsize::new(0));
        let counter = seen.clone();
        std::thread::spawn(move || {
            for m in rx {
                if let Msg::Request(_, reply) = m {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = reply.send(Response::Ok);
                }
            }
        });
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(connection(server, tx, move || caller));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        assert!(matches!(recv(&mut client).await, Response::Hello { .. }));
        let mut answers = Vec::new();
        for r in &requests {
            send(&mut client, r).await;
            answers.push(recv(&mut client).await);
        }
        drop(client);
        task.await.unwrap();
        (answers, seen.load(Ordering::SeqCst))
    }

    fn save_settings() -> Request {
        Request::SaveSettings {
            config: pitcrew_core::config::Config::default(),
        }
    }

    fn denied(r: &Response) -> bool {
        matches!(
            r,
            Response::Error(ServiceError {
                code: ErrorCode::PermissionDenied,
                ..
            })
        )
    }

    /// The hole of pitcrew-v1.0.1 (rule 77): a request that changes what runs from a caller the pipe let in, who is not an
    /// elevated administrator, must never reach the supervisor.
    #[tokio::test]
    async fn a_standard_caller_cannot_change_what_runs_and_the_supervisor_never_sees_it() {
        let name = pitcrew_core::names::RunnerName::parse("a").unwrap();
        let (answers, reached) = run(
            Caller::Standard("S-1-5-21-1-2-3-1001".into()),
            vec![save_settings(), Request::Stop { runner: name }, Request::Status],
        )
        .await;
        assert!(denied(&answers[0]), "{:?}", answers[0]);
        assert_eq!(
            (answers[1].clone(), answers[2].clone()),
            (Response::Ok, Response::Ok),
            "operating and reading stay open"
        );
        assert_eq!(reached, 2, "the refused request was never forwarded");
    }

    #[tokio::test]
    async fn an_elevated_administrator_may_change_what_runs() {
        let (answers, reached) = run(Caller::Elevated("S-1-5-21-1-2-3-1001".into()), vec![save_settings()]).await;
        assert_eq!((answers, reached), (vec![Response::Ok], 1));
    }

    /// Fail closed: a caller the OS could not identify changes nothing, however small, and may still read.
    #[tokio::test]
    async fn an_unidentified_caller_changes_nothing_and_may_read() {
        let name = pitcrew_core::names::RunnerName::parse("a").unwrap();
        let (answers, reached) = run(
            Caller::Unreadable("OpenThreadToken: denied".into()),
            vec![Request::Stop { runner: name }, save_settings(), Request::Status],
        )
        .await;
        assert!(denied(&answers[0]) && denied(&answers[1]), "{answers:?}");
        assert_eq!((answers[2].clone(), reached), (Response::Ok, 1));
    }

    /// The caller is read once per connection and only when something changes: a reader of status is never asked.
    #[tokio::test]
    async fn the_caller_is_asked_once_and_only_for_a_request_that_changes_something() {
        let asked = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        std::thread::spawn(move || {
            for m in rx {
                if let Msg::Request(_, reply) = m {
                    let _ = reply.send(Response::Ok);
                }
            }
        });
        let counter = asked.clone();
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(connection(server, tx, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Caller::Elevated("S-1-5-21-1-2-3-1001".into())
        }));
        send(
            &mut client,
            &Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
        )
        .await;
        let _ = recv(&mut client).await;
        send(&mut client, &Request::Status).await;
        let _ = recv(&mut client).await;
        assert_eq!(asked.load(Ordering::SeqCst), 0, "a read asks nobody");
        send(&mut client, &save_settings()).await;
        send(&mut client, &save_settings()).await;
        let _ = (recv(&mut client).await, recv(&mut client).await);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        drop(client);
        task.await.unwrap();
    }
}

#[cfg(test)]
mod pipe_name_tests {
    use super::{pipe_name_for, PIPE_NAME, PIPE_SDDL};

    /// `FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_EA | FILE_WRITE_EA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES |
    /// READ_CONTROL | SYNCHRONIZE`: `FILE_GENERIC_READ` plus the three write bits that are not `FILE_APPEND_DATA`, the bit that
    /// is `FILE_CREATE_PIPE_INSTANCE` on a pipe. The one mask interactive users may have, so that no other right (a generic
    /// right the pipe maps to the instance bit, `WRITE_DAC`, `WRITE_OWNER`, `DELETE`) can come in with an edit of the text.
    const INTERACTIVE_USERS_MASK: u32 = 0x0012_019b;

    /// Each allow entry of `sddl` as (SID alias, mask text), after the `D:P` prefix: a descriptor without `P` inherits entries
    /// from the folder, so the prefix is part of what the text promises.
    fn entries(sddl: &str) -> Vec<(&str, &str)> {
        let dacl = sddl.strip_prefix("D:P").expect("a protected DACL: the text starts with D:P");
        dacl.split('(')
            .skip(1)
            .map(|ace| {
                let fields: Vec<&str> = ace.strip_suffix(')').expect("an entry in parentheses").split(';').collect();
                assert_eq!(fields.len(), 6, "{ace}");
                assert_eq!(fields[0], "A", "only allow entries are expected: {ace}");
                (fields[5], fields[2])
            })
            .collect()
    }

    /// Interactive users get exactly [`INTERACTIVE_USERS_MASK`] (a hexadecimal mask is taken raw by Windows, generic bits and
    /// all), the descriptor starts `D:P`, and no other account is named. The control shows the reader sees a mask that differs.
    #[test]
    fn interactive_users_get_exactly_the_mask_that_cannot_create_pipe_instances() {
        assert_eq!(
            INTERACTIVE_USERS_MASK,
            pitcrew_core::service_paths::PIPE_CLIENT_ACCESS,
            "the app opens the pipe with the mask the ACL grants"
        );
        let mask_of = |sddl: &str| {
            let (_, mask) = *entries(sddl).iter().find(|(sid, _)| *sid == "IU").expect("an entry for IU");
            u32::from_str_radix(mask.strip_prefix("0x").expect("a hexadecimal mask"), 16).expect("hexadecimal digits")
        };
        assert_ne!(
            mask_of("D:P(A;;0x4012019b;;;IU)"),
            INTERACTIVE_USERS_MASK,
            "the reader does not see a mask that differs"
        );
        assert_eq!(mask_of(PIPE_SDDL), INTERACTIVE_USERS_MASK, "{PIPE_SDDL}");
        let mut sids: Vec<&str> = entries(PIPE_SDDL).iter().map(|(sid, _)| *sid).collect();
        sids.sort_unstable();
        assert_eq!(sids, ["BA", "IU", "OW", "SY"], "{PIPE_SDDL}");
    }

    /// The pipe's descriptor is the one paddock-ipc gives a service for interactive users, apart from its `O:SY` owner (the
    /// service's own pipe is owned by its creator): two copies of the string must not drift (rules 22, 42).
    #[test]
    fn the_dacl_equals_paddock_ipcs() {
        let shared = paddock_ipc::Access::service_for_interactive_users().sddl;
        assert_eq!(shared.strip_prefix("O:SY"), Some(PIPE_SDDL), "{shared}");
    }

    /// Windows' own parse of [`PIPE_SDDL`], the call `create` makes (no pipe is opened and no service is touched): the
    /// descriptor is protected, and its allow entries are exactly SYSTEM, Administrators and Owner Rights with `GENERIC_ALL`
    /// and interactive users with [`INTERACTIVE_USERS_MASK`].
    #[cfg(windows)]
    #[test]
    #[allow(unsafe_code)]
    fn windows_reads_the_descriptor_as_the_text_says() {
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows::Win32::Security::{
            GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, ACCESS_ALLOWED_ACE, ACL, PSECURITY_DESCRIPTOR, PSID,
            SE_DACL_PROTECTED,
        };

        let wide: Vec<u16> = PIPE_SDDL.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is NUL-terminated and outlives the call; the descriptor is freed at the end of this test.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(wide.as_ptr()), SDDL_REVISION_1, &mut descriptor, None) }
            .expect("Windows parses the descriptor");

        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: `descriptor` was made above; both out pointers are valid.
        unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }.expect("the control flags");
        assert_ne!(control & SE_DACL_PROTECTED.0, 0, "the DACL is not protected (control {control:#x})");

        let (mut present, mut defaulted) = (false.into(), false.into());
        let mut acl: *mut ACL = std::ptr::null_mut();
        // SAFETY: as above; `acl` points into `descriptor`, which lives until the free below.
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) }.expect("the DACL");
        assert!(present.as_bool() && !acl.is_null(), "a DACL is present");

        let mut found = std::collections::BTreeMap::new();
        // SAFETY: `acl` is a valid ACL of `AceCount` entries; each entry is read only after its type is checked, and the SID
        // starts at `SidStart` inside it.
        unsafe {
            for index in 0..u32::from((*acl).AceCount) {
                let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                GetAce(acl, index, &mut ace).expect("an entry");
                let ace = &*(ace as *const ACCESS_ALLOWED_ACE);
                assert_eq!(ace.Header.AceType, 0, "only allow entries (ACCESS_ALLOWED_ACE_TYPE)");
                let mut text = PWSTR::null();
                ConvertSidToStringSidW(PSID(std::ptr::addr_of!(ace.SidStart) as *mut _), &mut text).expect("a SID text");
                let sid = text.to_string().expect("UTF-16");
                let _ = LocalFree(Some(HLOCAL(text.0.cast())));
                found.insert(sid, ace.Mask);
            }
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }

        let generic_all = 0x1000_0000;
        let expected: std::collections::BTreeMap<String, u32> = [
            ("S-1-5-18", generic_all),           // SY
            ("S-1-5-32-544", generic_all),       // BA
            ("S-1-3-4", generic_all),            // OW, Owner Rights
            ("S-1-5-4", INTERACTIVE_USERS_MASK), // IU, interactive
        ]
        .into_iter()
        .map(|(sid, mask)| (sid.to_string(), mask))
        .collect();
        assert_eq!(found, expected, "Windows reads {PIPE_SDDL} differently");
    }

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

/// The accept loop over a scripted endpoint: what an endpoint's error and a full house do to the service.
#[cfg(test)]
mod accept_tests {
    use super::*;
    use pitcrew_core::protocol::PROTOCOL_VERSION;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::DuplexStream;

    type Step = std::io::Result<DuplexStream>;

    /// Hands out what the test sends, one per call, and counts the calls.
    struct Scripted {
        steps: tokio::sync::mpsc::UnboundedReceiver<Step>,
        asked: Arc<AtomicUsize>,
    }

    impl Endpoint for Scripted {
        type Stream = DuplexStream;

        async fn next(&mut self) -> Step {
            self.asked.fetch_add(1, Ordering::SeqCst);
            match self.steps.recv().await {
                Some(step) => step,
                None => std::future::pending().await,
            }
        }

        fn raw(_: &DuplexStream) -> RawConnection {
            RawConnection::default()
        }

        fn caller(_: RawConnection) -> Caller {
            Caller::local()
        }

        /// The client sees its end at once; the endpoint is done with the connection when a test lets it.
        async fn end(stream: DuplexStream) {
            drop(stream);
            drop(ENDS.acquire().await);
        }
    }

    /// Held by a test, no connection comes to its end.
    static ENDS: Semaphore = Semaphore::const_new(1);

    struct Rig {
        permits: Arc<Semaphore>,
        steps: tokio::sync::mpsc::UnboundedSender<Step>,
        asked: Arc<AtomicUsize>,
        served: tokio::task::JoinHandle<Result<(), String>>,
        _requests: std::sync::mpsc::Receiver<Msg>,
    }

    fn rig() -> Rig {
        let (steps, receiver) = tokio::sync::mpsc::unbounded_channel();
        let asked = Arc::new(AtomicUsize::new(0));
        let (tx, requests) = std::sync::mpsc::channel();
        let endpoint = Scripted {
            steps: receiver,
            asked: asked.clone(),
        };
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        Rig {
            steps,
            asked,
            served: tokio::spawn(accept_loop(endpoint, tx, permits.clone(), Gate::default())),
            permits,
            _requests: requests,
        }
    }

    impl Rig {
        /// A new client that said hello and was answered.
        async fn greeted(&self) -> DuplexStream {
            self.hello(self.connected()).await
        }

        /// A new client that waits in the endpoint.
        fn connected(&self) -> DuplexStream {
            let (client, server) = tokio::io::duplex(4096);
            self.steps.send(Ok(server)).unwrap();
            client
        }

        async fn hello(&self, mut client: DuplexStream) -> DuplexStream {
            let hello = Request::Hello {
                protocol: PROTOCOL_VERSION,
            };
            client.write_all(&encode_frame(&hello).unwrap()).await.unwrap();
            let mut header = [0u8; 4];
            client.read_exact(&mut header).await.expect("the service still serves");
            let mut body = vec![0u8; frame_len(header).unwrap()];
            client.read_exact(&mut body).await.unwrap();
            assert!(matches!(decode_body(&body).unwrap(), Response::Hello { .. }));
            client
        }
    }

    /// One failed accept (a client that left at once, an instance that could not be made) ended the service's endpoint.
    #[tokio::test(start_paused = true)]
    async fn a_failed_accept_does_not_end_the_endpoint() {
        let rig = rig();
        for _ in 0..3 {
            rig.steps.send(Err(std::io::ErrorKind::BrokenPipe.into())).unwrap();
        }
        rig.greeted().await;
        assert!(!rig.served.is_finished());
    }

    /// An endpoint that never recovers is reported, so the service can end and be started again.
    #[tokio::test(start_paused = true)]
    async fn an_endpoint_that_keeps_failing_is_reported() {
        let rig = rig();
        for _ in 0..MAX_ACCEPT_FAILURES {
            rig.steps.send(Err(std::io::Error::other("no instance"))).unwrap();
        }
        let why = rig.served.await.unwrap().unwrap_err();
        assert!(why.contains("no instance"), "{why}");
        assert_eq!(rig.asked.load(Ordering::SeqCst), MAX_ACCEPT_FAILURES as usize);
    }

    /// A place given back before the OS let the connection go limits nothing: a client that does not read kept a pipe instance for
    /// every connection it made (`Pipe::end`).
    #[tokio::test(start_paused = true)]
    async fn a_place_is_free_only_when_the_connection_has_ended() {
        let rig = rig();
        let held = ENDS.acquire().await.unwrap();
        let mut client = rig.greeted().await;
        client.shutdown().await.unwrap();
        assert_eq!(client.read(&mut [0u8; 1]).await.unwrap(), 0, "the service let the client go");
        // One place is this connection's, one the loop's for the next client.
        assert_eq!(rig.permits.available_permits(), MAX_CONNECTIONS - 2);
        drop(held);
        drop(rig.permits.acquire_many(MAX_CONNECTIONS as u32 - 1).await.unwrap());
    }

    /// Ratchet I26: with every place taken the loop took one client more, which needed an instance above the pipe's limit and
    /// ended the endpoint. A client beyond the limit now waits in the endpoint until a place is free.
    #[tokio::test(start_paused = true)]
    async fn no_client_is_taken_without_a_free_place() {
        let rig = rig();
        let mut clients = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            clients.push(rig.greeted().await);
        }
        // The last client was served, so the loop is at its next wait: for a place, not for a client.
        assert_eq!(rig.asked.load(Ordering::SeqCst), MAX_CONNECTIONS);
        let waits = rig.connected();
        clients.pop();
        rig.hello(waits).await;
    }
}
