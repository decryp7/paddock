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
/// read and write with the specific mask `0x12019b`, which has no `FILE_CREATE_PIPE_INSTANCE` (`GRGW` would: `GENERIC_WRITE`
/// includes `FILE_APPEND_DATA`, the same bit on a pipe), so no interactive user can create a second instance of the LIVE pipe.
/// That is all it closes: an account can still create the pipe's NAME before the service starts (the service then refuses to start
/// and says so), and a client handle kept open across a restart may keep an old instance alive (not measured).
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

    pub async fn serve(tx: Sender<Msg>, data_dir: std::path::PathBuf, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
        let name = super::pipe_name(&data_dir);
        let mut server =
            create(&name, true).map_err(|e| format!("the pipe {name} could not be created ({e}); is another Pitcrew service running?"))?;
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

    pub async fn serve(tx: Sender<Msg>, socket_dir: std::path::PathBuf, permits: Arc<Semaphore>, gate: Gate) -> Result<(), String> {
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
