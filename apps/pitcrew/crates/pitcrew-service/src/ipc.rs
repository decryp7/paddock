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

/// Accepts connections until the runtime shuts down.
pub async fn serve(tx: Sender<Msg>, socket_dir: std::path::PathBuf) -> Result<(), String> {
    serve_gated(tx, socket_dir, Gate::default(), SpareSlot::default()).await
}

/// [`serve`] with the act gate `gate` (test only; none in a shipped build) and the slot `spare` that receives the listening pipe
/// instance when the server ends on an error.
pub(crate) async fn serve_gated(tx: Sender<Msg>, socket_dir: std::path::PathBuf, gate: Gate, spare: SpareSlot) -> Result<(), String> {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    platform::serve(tx, socket_dir, permits, gate, spare).await
}

/// Where the server leaves its listening pipe instance when it ends on an error, so the owner of the server keeps it until the
/// supervisor has finished (on Windows the pipe is the only lock: an instance dropped while a job drains frees the name to another
/// service). The owner (`Host`) holds the slot and empties it after the supervisor has joined. Unix keeps its lock in a file, so
/// nothing is put here.
#[derive(Clone, Default)]
pub(crate) struct SpareSlot(Arc<std::sync::Mutex<Option<Box<dyn std::any::Any + Send>>>>);

impl SpareSlot {
    /// Keeps `spare` until [`SpareSlot::release`].
    #[cfg(any(windows, test))]
    pub(crate) fn keep(&self, spare: Box<dyn std::any::Any + Send>) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(spare);
    }

    /// Whether something is kept.
    #[cfg(test)]
    pub(crate) fn is_kept(&self) -> bool {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some()
    }

    /// Lets go of what is kept.
    pub(crate) fn release(&self) {
        drop(self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
    }
}

/// One listening instance of a pipe as the accept loop sees it (the real pipe's on Windows, a test's elsewhere).
#[cfg(any(windows, test))]
pub(crate) trait Instance: Send + Sized + 'static {
    /// Waits until a client has connected to this instance.
    fn connect(&mut self) -> impl std::future::Future<Output = std::io::Result<()>> + Send;
}

/// How the accept loop ended: on an error (`error`) or because the permits were closed (`None`), with the instance it still held.
#[cfg(any(windows, test))]
pub(crate) struct Ended<I> {
    /// What stopped the loop; `None` when the permits were closed.
    pub error: Option<String>,
    /// The instance the loop held when it ended: dropping it frees the pipe name.
    pub spare: Option<I>,
}

/// The accept loop of a pipe, apart from the OS: `first` listens; each connected instance goes to `handle` with a permit.
///
/// A pipe allows `MAX_CONNECTIONS + 1` instances (every connection holds one and one listens). The 33rd client connects to the
/// listening instance while 32 connections are in flight, so the permit is taken BEFORE the next instance is made: with no permit
/// free no instance is asked for, and the pending client waits for a permit. Creating first asked for a 34th instance, which failed
/// (`ERROR_PIPE_BUSY`) and ended the loop, and with it the whole service (`Msg::Shutdown`), for any account that could open 33
/// handles.
///
/// A next instance that cannot be made is retryable, never fatal: it is reported to `report` and tried again after `retry`
/// (clients meanwhile get `ERROR_PIPE_BUSY` and try again, as pipe clients do). Only a failed `connect` ends the loop, and the
/// instance it held is handed back so the owner keeps the name until the supervisor has joined.
#[cfg(any(windows, test))]
pub(crate) async fn accept_instances<I: Instance>(
    first: I,
    mut create_next: impl FnMut() -> std::io::Result<I> + Send,
    permits: Arc<Semaphore>,
    retry: Duration,
    mut handle: impl FnMut(I, tokio::sync::OwnedSemaphorePermit) + Send,
    mut report: impl FnMut(&std::io::Error) + Send,
) -> Ended<I> {
    let mut server = first;
    loop {
        if let Err(e) = server.connect().await {
            return Ended {
                error: Some(e.to_string()),
                spare: Some(server),
            };
        }
        let Ok(permit) = permits.clone().acquire_owned().await else {
            return Ended {
                error: None,
                spare: Some(server),
            };
        };
        handle(server, permit);
        server = loop {
            match create_next() {
                Ok(next) => break next,
                Err(e) => {
                    report(&e);
                    tokio::time::sleep(retry).await;
                }
            }
        };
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

    impl super::Instance for NamedPipeServer {
        async fn connect(&mut self) -> std::io::Result<()> {
            NamedPipeServer::connect(self).await
        }
    }

    /// How long to wait before asking for the next pipe instance again after it could not be made.
    const RETRY: std::time::Duration = std::time::Duration::from_millis(250);

    pub async fn serve(
        tx: Sender<Msg>,
        data_dir: std::path::PathBuf,
        permits: Arc<Semaphore>,
        gate: Gate,
        spare: super::SpareSlot,
    ) -> Result<(), String> {
        let name = super::pipe_name(&data_dir);
        let first =
            create(&name, true).map_err(|e| format!("the pipe {name} could not be created ({e}); is another Pitcrew service running?"))?;
        let ended = super::accept_instances(
            first,
            || create(&name, false),
            permits,
            RETRY,
            |connected, permit| {
                let (tx, gate) = (tx.clone(), gate.clone());
                tokio::spawn(async move {
                    gate.hold(connected.as_raw_handle() as usize).await;
                    connection(connected, tx).await;
                    drop(permit);
                });
            },
            // The IPC side has no log channel of its own: a console `run` shows the line, a service's standard error is not seen.
            |e| eprintln!("pitcrew: the next pipe instance could not be made ({e}); trying again"),
        )
        .await;
        if let Some(instance) = ended.spare {
            spare.keep(Box::new(instance));
        }
        ended.error.map_or(Ok(()), Err)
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

    pub async fn serve(
        tx: Sender<Msg>,
        socket_dir: std::path::PathBuf,
        permits: Arc<Semaphore>,
        gate: Gate,
        _: super::SpareSlot,
    ) -> Result<(), String> {
        std::fs::create_dir_all(&socket_dir).map_err(|e| format!("{}: {e}", socket_dir.display()))?;
        let _ = std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700));
        let path = socket_dir.join(SOCKET_FILE);
        // A socket left by a previous run.
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))?;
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
    pub async fn serve(
        _: std::sync::mpsc::Sender<super::Msg>,
        _: std::path::PathBuf,
        _: std::sync::Arc<tokio::sync::Semaphore>,
        _: super::Gate,
        _: super::SpareSlot,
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

/// The accept loop of the pipe, driven by fake instances with INVENTED names and counts: nothing here opens a real pipe, and nothing
/// touches an installed Pitcrew (its service is the parent of the CI runner on the Windows machine).
#[cfg(test)]
mod accept_tests {
    use super::{accept_instances, Ended, Instance, SpareSlot, MAX_CONNECTIONS};
    use std::io::{Error, ErrorKind, Result};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};

    /// The most instances a pipe of the service allows at once (`max_instances` of the real pipe): every connection and one listening.
    const LIMIT: usize = MAX_CONNECTIONS + 1;
    /// `ERROR_PIPE_BUSY`, what the OS answers for an instance beyond the limit.
    const PIPE_BUSY: i32 = 231;

    /// The shared state of a fake pipe: its live instances, the asks that went over the limit and the clients still to arrive.
    #[derive(Default)]
    struct Pipe {
        live: AtomicUsize,
        over_limit: AtomicUsize,
        /// Instances to refuse before one is made (a machine out of resources).
        refuse: AtomicUsize,
    }

    /// One instance: counts itself while it lives, and `connect` completes at once while clients are left, then never.
    struct Fake {
        pipe: Arc<Pipe>,
        clients: Arc<AtomicUsize>,
        fail_connect: bool,
    }

    impl Fake {
        fn make(pipe: &Arc<Pipe>, clients: &Arc<AtomicUsize>) -> Result<Fake> {
            if pipe.refuse.load(Ordering::SeqCst) > 0 {
                pipe.refuse.fetch_sub(1, Ordering::SeqCst);
                return Err(Error::new(ErrorKind::OutOfMemory, "out of resources"));
            }
            if pipe.live.load(Ordering::SeqCst) >= LIMIT {
                pipe.over_limit.fetch_add(1, Ordering::SeqCst);
                return Err(Error::from_raw_os_error(PIPE_BUSY));
            }
            pipe.live.fetch_add(1, Ordering::SeqCst);
            Ok(Fake {
                pipe: pipe.clone(),
                clients: clients.clone(),
                fail_connect: false,
            })
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.pipe.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Instance for Fake {
        async fn connect(&mut self) -> Result<()> {
            if self.fail_connect {
                return Err(Error::new(ErrorKind::BrokenPipe, "the pipe broke"));
            }
            // Every client the test has is already waiting: a connect takes the next one, and with none left it waits for good.
            if self.clients.load(Ordering::SeqCst) > 0 {
                self.clients.fetch_sub(1, Ordering::SeqCst);
                return Ok(());
            }
            std::future::pending().await
        }
    }

    type Held = (Fake, OwnedSemaphorePermit);

    /// Starts the loop with `clients` clients waiting; returns what it handed over (the test holds those, as a client does), the
    /// reports of refused instances and the loop itself.
    fn start(
        pipe: &Arc<Pipe>,
        clients: usize,
        retry: Duration,
    ) -> (
        mpsc::UnboundedReceiver<Held>,
        Arc<AtomicUsize>,
        tokio::task::JoinHandle<Ended<Fake>>,
        Arc<Semaphore>,
    ) {
        let (clients, reported) = (Arc::new(AtomicUsize::new(clients)), Arc::new(AtomicUsize::new(0)));
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let (tx, rx) = mpsc::unbounded_channel();
        let first = Fake::make(pipe, &clients).unwrap();
        let (p, c, r) = (pipe.clone(), clients.clone(), reported.clone());
        let join = tokio::spawn(accept_instances(
            first,
            move || Fake::make(&p, &c),
            permits.clone(),
            retry,
            move |instance, permit| {
                let _ = tx.send((instance, permit));
            },
            move |_| {
                r.fetch_add(1, Ordering::SeqCst);
            },
        ));
        (rx, reported, join, permits)
    }

    /// The next connection the loop hands over, or its end.
    async fn next(rx: &mut mpsc::UnboundedReceiver<Held>, join: &mut tokio::task::JoinHandle<Ended<Fake>>) -> Held {
        tokio::select! {
            held = rx.recv() => held.expect("the loop dropped its hand-over"),
            ended = &mut *join => {
                let ended = ended.unwrap();
                panic!("the accept loop ended ({:?}) instead of waiting for a free connection", ended.error)
            }
        }
    }

    /// Regression (review 2, finding 4a): 33 clients connect and none leaves. The 33rd used to make the loop ask for a 34th instance,
    /// which the OS refuses; that ended the loop and, through `Host`, stopped every runner. It must wait for a permit instead, ask
    /// for no instance beyond the limit, and serve the 33rd as soon as a connection ends.
    #[tokio::test]
    async fn the_33rd_client_waits_for_a_permit_and_never_ends_the_loop() {
        let pipe = Arc::new(Pipe::default());
        let (mut rx, reported, mut join, _permits) = start(&pipe, MAX_CONNECTIONS + 1, Duration::from_millis(1));
        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            held.push(next(&mut rx, &mut join).await);
        }
        // The 33rd client is connected now and waits: the next handed-over connection is only there once one ends.
        let one_ended = held.pop().unwrap();
        drop(one_ended);
        let _33rd = next(&mut rx, &mut join).await;
        assert!(!join.is_finished(), "the accept loop ended");
        assert_eq!(
            pipe.over_limit.load(Ordering::SeqCst),
            0,
            "an instance beyond the limit was asked for"
        );
        assert_eq!(reported.load(Ordering::SeqCst), 0, "no instance was refused, so none is reported");
        join.abort();
    }

    /// A next instance that cannot be made is retryable: it is reported, tried again, and the connection after it is served. It
    /// never ends the loop (which would shut the service down).
    #[tokio::test]
    async fn a_next_instance_that_cannot_be_made_is_reported_and_retried_never_fatal() {
        let pipe = Arc::new(Pipe::default());
        let (mut rx, reported, mut join, _permits) = start(&pipe, 2, Duration::from_millis(1));
        // Set before the loop first runs (a current-thread runtime does not poll it before the first await): the next instance
        // asked for after the first hand-over is refused three times.
        pipe.refuse.store(3, Ordering::SeqCst);
        let first = next(&mut rx, &mut join).await;
        let second = next(&mut rx, &mut join).await;
        assert!(!join.is_finished(), "a refused instance ended the loop");
        assert_eq!(pipe.refuse.load(Ordering::SeqCst), 0, "the refusals were not used up");
        assert_eq!(reported.load(Ordering::SeqCst), 3, "each refusal is reported once");
        drop((first, second));
        join.abort();
    }

    /// A loop that ends on an error hands back the listening instance (the owner keeps the pipe name until the supervisor has
    /// joined), and `SpareSlot` keeps it until it is released.
    #[tokio::test]
    async fn the_listening_instance_outlives_the_loop_until_it_is_released() {
        let pipe = Arc::new(Pipe::default());
        let clients = Arc::new(AtomicUsize::new(0));
        let mut first = Fake::make(&pipe, &clients).unwrap();
        first.fail_connect = true;
        let (p, c) = (pipe.clone(), clients.clone());
        let ended = accept_instances(
            first,
            move || Fake::make(&p, &c),
            Arc::new(Semaphore::new(1)),
            Duration::ZERO,
            |_, _| {},
            |_| {},
        )
        .await;
        assert!(ended.error.is_some_and(|e| e.contains("broke")));
        let spare = ended.spare.expect("the loop dropped its listening instance");
        assert_eq!(pipe.live.load(Ordering::SeqCst), 1, "the instance is alive after the loop");
        let slot = SpareSlot::default();
        slot.keep(Box::new(spare));
        assert!(slot.is_kept());
        assert_eq!(pipe.live.load(Ordering::SeqCst), 1, "the slot dropped the instance");
        slot.release();
        assert_eq!(pipe.live.load(Ordering::SeqCst), 0, "release kept the instance");
    }
}
