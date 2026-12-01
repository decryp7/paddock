//! The app ↔ service transport (ADR 0004): a named pipe on Windows, a Unix socket elsewhere, carrying
//! `pitcrew_core::protocol` frames.
//!
//! - Windows: `\\.\pipe\pitcrew`, created as the first instance (nobody can have squatted the name), remote clients
//!   rejected, with the security descriptor [`PIPE_SDDL`]: full access for SYSTEM, Administrators and the pipe's
//!   owner, read/write for interactive users (the logged-on user's app), nothing for anyone else (services, network
//!   logons, other sessions' non-interactive tokens).
//! - Unix: `<socket folder>/pitcrew.sock` (the data folder, or `$XDG_RUNTIME_DIR/pitcrew` on Linux) in a 0700 folder, the socket itself 0600: only the user who runs the agent.
//! - Every connection starts with a hello; frames are bounded by `MAX_FRAME`; at most [`MAX_CONNECTIONS`] at once.
//!   A subscribed connection receives pushed events until either side closes it.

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
/// The pipe's security descriptor (SDDL): SYSTEM, Administrators and the owner full access; interactive users
/// read and write.
pub const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GRGW;;;IU)";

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

/// Serves one connection.
pub async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send>(mut stream: S, tx: Sender<Msg>) {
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

/// The endpoint, made and listening (nothing accepted yet). Made before the supervisor starts, so a refused start (the endpoint is
/// in use) ends there and never reaches the runners.
pub struct Bound(platform::Bound);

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
    run(bind(&socket_dir).await.map_err(|e| e.to_string())?, tx, gate).await
}

/// Accepts connections on `bound` until the runtime shuts down.
pub(crate) async fn run(bound: Bound, tx: Sender<Msg>, gate: Gate) -> Result<(), String> {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    platform::run(bound.0, tx, permits, gate).await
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
    //! The named pipe with its ACL. The only unsafe code is building the security descriptor and handing it to
    //! the pipe's creation.
    #![allow(unsafe_code)]

    use super::{connection, Gate, Msg, PIPE_SDDL};
    use std::os::windows::io::AsRawHandle;
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::sync::Semaphore;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    fn create(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
        let wide: Vec<u16> = PIPE_SDDL.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is NUL-terminated and outlives the call; the descriptor is freed below after the pipe
        // instance (which copies it) has been created.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(wide.as_ptr()), SDDL_REVISION_1, &mut descriptor, None) }
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .max_instances(super::MAX_CONNECTIONS + 1);
        // SAFETY: `attributes` points at a valid descriptor for the duration of the call.
        let result = unsafe { options.create_with_security_attributes_raw(name, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast()) };
        // SAFETY: allocated by the conversion above and no longer used.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        result
    }

    /// The first instance of the pipe: a second service gets an error here, and no account can create an instance of a live pipe
    /// (the access list gives interactive users no create right). A user can still create the NAME before the service starts
    /// (review 2, finding 4c); that is open.
    pub struct Bound {
        name: String,
        server: NamedPipeServer,
    }

    /// Why the first instance of the pipe could not be made, the two causes kept apart: busy (`ERROR_PIPE_BUSY`, 231: every instance
    /// of the name is in use, another service owns it) and access denied (`ERROR_ACCESS_DENIED`, 5: the name exists and this
    /// account may not create an instance, or another account holds it).
    /// Microsoft documents `FILE_FLAG_FIRST_PIPE_INSTANCE` as failing with `ERROR_ACCESS_DENIED` (5) while an instance of the name
    /// exists, so the ordinary second service gets 5, not 231 (`CreateNamedPipeW`, Win32 docs); 231 should only come when the instance
    /// limit is reached. Both texts therefore name both causes, in the order of likelihood. Neither code was observed on a real
    /// Windows machine in this change (review 2, W6 records the code).
    fn pipe_refusal(name: &str, e: &std::io::Error) -> String {
        match e.raw_os_error() {
            Some(5) => format!(
                "the pipe {name} refused this account ({e}): another Pitcrew service already owns it (the usual cause: a second service was \
                 started while one runs), or another account created the name first; stop the other service, or find the account that owns the name"
            ),
            Some(231) => format!(
                "the pipe {name} is busy ({e}): its instance limit is reached, so another Pitcrew service or its clients hold every instance; \
                 stop the other service and close its clients"
            ),
            _ => format!("the pipe {name} could not be created ({e}); check that no other Pitcrew service runs"),
        }
    }

    pub async fn bind(data_dir: &std::path::Path) -> Result<Bound, super::BindError> {
        let name = super::pipe_name(data_dir);
        let server = create(&name, true).map_err(|e| super::BindError::Pipe(pipe_refusal(&name, &e)))?;
        Ok(Bound { name, server })
    }

    pub async fn run(bound: Bound, tx: Sender<Msg>, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
        let Bound { name, mut server } = bound;
        loop {
            server.connect().await.map_err(|e| e.to_string())?;
            let connected = server;
            server = create(&name, false).map_err(|e| e.to_string())?;
            let Ok(permit) = permits.clone().acquire_owned().await else {
                return Ok(());
            };
            let (tx, gate) = (tx.clone(), gate.clone());
            tokio::spawn(async move {
                gate.hold(connected.as_raw_handle() as usize).await;
                connection(connected, tx).await;
                drop(permit);
            });
        }
    }

    /// The texts of a refused first pipe instance, by the OS error: access denied (5, the usual answer to a second service) names both
    /// causes, busy (231) names the instance limit, anything else says it could not be created. Windows only; NEVER RUN on Windows
    /// in this change (the first run is a Windows trial). The pipe name here is invented.
    #[cfg(test)]
    mod refusal_text_tests {
        use super::pipe_refusal;

        fn text(code: i32) -> String {
            pipe_refusal(r"\\.\pipe\pitcrew-invented-test-name", &std::io::Error::from_raw_os_error(code))
        }

        #[test]
        fn access_denied_names_both_causes_and_busy_names_the_instance_limit() {
            let denied = text(5);
            assert!(denied.contains("another Pitcrew service already owns it"), "{denied}");
            assert!(denied.contains("another account created the name first"), "{denied}");
            let busy = text(231);
            assert!(busy.contains("instance limit"), "{busy}");
            assert!(!busy.contains("another account created the name"), "{busy}");
            let other = text(2);
            assert!(
                other.contains("could not be created") && !other.contains("instance limit"),
                "{other}"
            );
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::{connection, Gate, Msg, SOCKET_FILE};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use tokio::net::UnixListener;
    use tokio::sync::Semaphore;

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

    pub struct Bound(UnixListener);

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
        Ok(Bound(listener))
    }

    pub async fn run(bound: Bound, tx: Sender<Msg>, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
        let listener = bound.0;
        loop {
            let (stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let Ok(permit) = permits.clone().acquire_owned().await else {
                return Ok(());
            };
            let (tx, gate) = (tx.clone(), gate.clone());
            tokio::spawn(async move {
                gate.hold(stream.as_raw_fd()).await;
                connection(stream, tx).await;
                drop(permit);
            });
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    pub struct Bound;

    pub async fn bind(_: &std::path::Path) -> Result<Bound, super::BindError> {
        Err(super::BindError::Io("no local transport on this platform".into()))
    }

    pub async fn run(
        _: Bound,
        _: std::sync::mpsc::Sender<super::Msg>,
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
        let task = tokio::spawn(connection(server, tx.clone()));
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
        let task = tokio::spawn(connection(server, tx.clone()));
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
        let task = tokio::spawn(connection(server, tx.clone()));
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
        let task = tokio::spawn(connection(server, tx));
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
