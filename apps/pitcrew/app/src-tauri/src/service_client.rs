//! The app's side of the app ↔ service protocol (ADR 0001, ADR 0004). Commands depend on the [`ServiceClient`]
//! trait, never on a transport, so the transport can be swapped and the commands tested with a fake.
//!
//! The local client opens a connection per request (hello, request, response) — the volume is tiny — and one
//! long-lived subscription for pushed events (`events.rs`). Every exchange has a timeout; a hung service never
//! blocks the UI.

use pitcrew_core::protocol::{read_frame, write_frame, Request, Response, ServiceError, PROTOCOL_VERSION};
use std::io::{Read, Write};
use std::time::Duration;

/// Why a request could not be answered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    /// The service is not running or not installed.
    #[error("The Pitcrew service is not running: {0}")]
    Unavailable(String),
    /// The app and the service are different versions.
    #[error("{0}")]
    Mismatch(String),
    /// The service answered something that is not part of the protocol.
    #[error("The Pitcrew service gave an unexpected answer: {0}")]
    Protocol(String),
    /// The service refused or failed the request.
    #[error(transparent)]
    Service(#[from] ServiceError),
}

/// Sends one request to the service and returns its response. Implementations must be safe to call from any thread
/// and must time out instead of blocking forever.
pub trait ServiceClient: Send + Sync {
    /// One request, one response.
    fn request(&self, request: Request) -> Result<Response, ClientError>;
}

/// A bidirectional stream to the service.
trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// The installed service's pipe.
#[cfg(windows)]
const PIPE: &str = r"\\.\pipe\pitcrew";

/// Opens the pipe `name` as a client at identification level ([`PIPE_CLIENT_QOS_FLAGS`]): whoever serves the name cannot act as
/// this user, only read the user's token. `OpenOptionsExt::security_qos_flags` sets `dwFlagsAndAttributes` of `CreateFileW`.
#[cfg(windows)]
fn open_pipe(name: &str) -> std::io::Result<std::fs::File> {
    use pitcrew_core::protocol::PIPE_CLIENT_QOS_FLAGS;
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(PIPE_CLIENT_QOS_FLAGS)
        .open(name)
}

fn connect() -> Result<Box<dyn Stream>, ClientError> {
    #[cfg(windows)]
    {
        const ERROR_PIPE_BUSY: i32 = 231;
        let started = std::time::Instant::now();
        loop {
            match open_pipe(PIPE) {
                Ok(f) => return Ok(Box::new(f)),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && started.elapsed() < Duration::from_secs(3) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ClientError::Unavailable(
                        "it is not installed or not started. Install it from Settings ▸ Service (Windows asks for permission)".into(),
                    ))
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(ClientError::Unavailable(
                        "this account may not talk to it (the pipe allows interactive users only)".into(),
                    ))
                }
                Err(e) => return Err(ClientError::Unavailable(e.to_string())),
            }
        }
    }
    #[cfg(unix)]
    {
        let os = if cfg!(target_os = "macos") {
            pitcrew_core::platform::Os::Macos
        } else {
            pitcrew_core::platform::Os::Linux
        };
        let path = pitcrew_core::service_paths::socket_path(os, &|k| std::env::var_os(k).map(std::path::PathBuf::from))
            .ok_or_else(|| ClientError::Unavailable("HOME is not set".into()))?;
        let s = std::os::unix::net::UnixStream::connect(path).map_err(|e| {
            if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) {
                ClientError::Unavailable(
                    if cfg!(target_os = "macos") {
                        "it is not running. Use Repair service (Settings ▸ Service) to start it again; macOS may ask you to allow it in Login Items"
                    } else {
                        "it is not running. Turn it on in Settings ▸ Service (on Linux it is a systemd user service)"
                    }
                    .into(),
                )
            } else {
                ClientError::Unavailable(e.to_string())
            }
        })?;
        Ok(Box::new(s))
    }
}

fn hello(s: &mut Box<dyn Stream>) -> Result<String, ClientError> {
    write_frame(
        s,
        &Request::Hello {
            protocol: PROTOCOL_VERSION,
        },
    )
    .map_err(|e| ClientError::Unavailable(e.to_string()))?;
    match read_frame::<Response>(s).map_err(|e| ClientError::Unavailable(e.to_string()))? {
        Response::Hello { service_version, .. } => Ok(service_version),
        Response::Error(e) if e.code == pitcrew_core::protocol::ErrorCode::ProtocolMismatch => Err(ClientError::Mismatch(e.message)),
        Response::Error(e) => Err(e.into()),
        other => Err(ClientError::Protocol(format!("{other:?}"))),
    }
}

/// Runs `f` on a thread and waits at most `timeout` for it.
fn with_timeout<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> Result<T, ClientError> + Send + 'static,
) -> Result<T, ClientError> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(timeout)
        .map_err(|_| ClientError::Unavailable("it did not answer in time".into()))?
}

/// How long the app waits for an answer.
pub fn timeout_for(r: &Request) -> Duration {
    match r {
        Request::Register { .. } => Duration::from_secs(16 * 60),
        Request::Disk { .. } | Request::CleanDisk { .. } | Request::EnginePrune { .. } | Request::CacheClean { .. } => {
            Duration::from_secs(11 * 60)
        }
        _ => Duration::from_secs(130),
    }
}

/// The client of the local service.
#[derive(Debug, Default)]
pub struct LocalServiceClient;

impl ServiceClient for LocalServiceClient {
    fn request(&self, request: Request) -> Result<Response, ClientError> {
        let timeout = timeout_for(&request);
        with_timeout(timeout, move || {
            let mut s = connect()?;
            hello(&mut s)?;
            write_frame(&mut s, &request).map_err(|e| ClientError::Unavailable(e.to_string()))?;
            read_frame::<Response>(&mut s).map_err(|e| ClientError::Unavailable(e.to_string()))
        })
    }
}

/// Subscribes to pushed events and calls `on_event` for each until it returns `false` or the connection ends.
/// `on_connected` gets the service's version once the subscription stands.
pub fn subscribe(on_connected: impl FnOnce(String), mut on_event: impl FnMut(Response) -> bool) -> Result<(), ClientError> {
    let mut s = with_timeout(Duration::from_secs(10), || {
        let mut s = connect()?;
        let v = hello(&mut s)?;
        write_frame(&mut s, &Request::Subscribe).map_err(|e| ClientError::Unavailable(e.to_string()))?;
        match read_frame::<Response>(&mut s).map_err(|e| ClientError::Unavailable(e.to_string()))? {
            Response::Ok => Ok((s, v)),
            Response::Error(e) => Err(e.into()),
            other => Err(ClientError::Protocol(format!("{other:?}"))),
        }
    })?;
    on_connected(std::mem::take(&mut s.1));
    loop {
        match read_frame::<Response>(&mut s.0) {
            Ok(r) => {
                if !on_event(r) {
                    return Ok(());
                }
            }
            Err(e) => return Err(ClientError::Unavailable(format!("the connection ended ({e})"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_say_what_to_do() {
        assert!(ClientError::Unavailable("pipe not found".into())
            .to_string()
            .starts_with("The Pitcrew service is not running"));
        assert_eq!(timeout_for(&Request::Status), Duration::from_secs(130));
        let r = with_timeout(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        });
        assert!(matches!(r, Err(ClientError::Unavailable(_))));
    }
}

/// The real call path against a pipe of the test's own, on Windows only (type-checked from other systems through xwin).
#[cfg(all(test, windows))]
mod windows_tests {
    #![allow(unsafe_code)]
    use super::{open_pipe, PIPE};
    use std::io::Write;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, RevertToSelf, SecurityIdentification, TokenImpersonationLevel, SECURITY_IMPERSONATION_LEVEL, TOKEN_QUERY,
    };
    use windows::Win32::Storage::FileSystem::{ReadFile, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

    /// A server on a pipe it names itself reads the impersonation level of a client opened by `open_pipe`: identification, not the
    /// default impersonation level. The name is invented and checked against the installed service's before anything is created:
    /// pipe names are machine-wide, and an installed Pitcrew must never be reached from a test (ER-14).
    #[test]
    fn the_client_is_served_at_identification_level() {
        let name = format!(r"\\.\pipe\paddock-test-client-sqos-{}", std::process::id());
        assert!(
            !name.eq_ignore_ascii_case(PIPE),
            "the test's pipe is the installed service's: {name}"
        );
        assert!(
            !name.to_ascii_lowercase().starts_with(r"\\.\pipe\pitcrew"),
            "the test's pipe name looks like the service's: {name}"
        );
        let wide = HSTRING::from(name.as_str());
        // SAFETY: `wide` is a valid NUL-terminated name that outlives the call; the handle is closed below.
        let server = unsafe {
            CreateNamedPipeW(
                &wide,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert!(!server.is_invalid(), "CreateNamedPipeW: {}", std::io::Error::last_os_error());

        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let client = std::thread::spawn({
            let name = name.clone();
            move || {
                let mut pipe = open_pipe(&name).expect("the client opens the test's pipe");
                pipe.write_all(b"x").expect("the client writes one byte");
                // Hold the connection until the server has read the level.
                let _ = done_rx.recv();
            }
        });

        // SAFETY: `server` is a valid pipe handle; the calls below use only it and this thread's own token.
        let level = unsafe {
            if let Err(e) = ConnectNamedPipe(server, None) {
                assert_eq!(e.code(), ERROR_PIPE_CONNECTED.to_hresult(), "ConnectNamedPipe: {e}");
            }
            // The server must have read from the pipe before it can impersonate its client.
            let mut byte = [0u8; 1];
            ReadFile(server, Some(&mut byte), None, None).expect("the server reads the client's byte");
            ImpersonateNamedPipeClient(server).expect("the server impersonates its client");
            let mut token = HANDLE::default();
            let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
            let mut level = SECURITY_IMPERSONATION_LEVEL(-1);
            let mut returned = 0u32;
            let read = opened.and_then(|()| {
                GetTokenInformation(
                    token,
                    TokenImpersonationLevel,
                    Some(std::ptr::addr_of_mut!(level).cast()),
                    std::mem::size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
                    &mut returned,
                )
            });
            RevertToSelf().expect("the server reverts to itself");
            if !token.is_invalid() {
                let _ = CloseHandle(token);
            }
            read.expect("the server reads the impersonation level");
            level
        };
        // SAFETY: `server` is ours and not used again.
        unsafe {
            let _ = CloseHandle(server);
        }
        done_tx.send(()).unwrap();
        client.join().unwrap();
        assert_eq!(level, SecurityIdentification, "the client allows more than identification");
    }
}
