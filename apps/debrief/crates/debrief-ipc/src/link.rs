//! Establishing a connection (ADR 0017 §2): **the host listens, the child connects.**
//!
//! The host creates a [`Listener`] (a private endpoint and a fresh 256-bit token) *before* it starts the child,
//! so nobody can squat the address; the child learns the address and token, connects with [`connect`] and sends
//! [`Frame::Hello`]. The host's [`Listener::accept`] checks the token in constant time and the peer's process
//! id against the process it started, answers [`Frame::Welcome`], and both sides start a [`Peer`].

use crate::endpoint::PrivateEndpoint;
use crate::frame::{self, Frame, FrameError, ProtocolVersion, TOKEN_BYTES, VERSION};
use crate::peer::{Duplex, Handler, Peer, PeerOptions};
use crate::start_look::{StartFailed, TICK};
use crate::IpcError;
use paddock_env::hang_guard::HANG_GUARD;
use std::future::Future;
use std::sync::Arc;

/// Largest handshake frame (they are tiny).
const HANDSHAKE_MAX: usize = 1024;

/// Who may open the host's endpoint (the token is checked either way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Only the user running Debrief.
    Owner,
    /// The user and the Administrators group: for an elevated child, which may run as another account
    /// (an over-the-shoulder administrator). Unix: same as [`Access::Owner`].
    OwnerAndAdmins,
    /// The user's processes in the AppContainer with this SID (`S-1-15-2-...`), which run below low integrity: a
    /// contained child ([`crate::sandbox::Containment::Launcher`]). Unix: same as [`Access::Owner`].
    OwnerInContainer(String),
}

/// A per-launch token.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(pub [u8; TOKEN_BYTES]);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    pub fn random() -> std::io::Result<Token> {
        let mut t = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut t).map_err(|e| std::io::Error::other(format!("no random numbers available: {e}")))?;
        Ok(Token(t))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(s: &str) -> Option<Token> {
        let s = s.trim();
        if s.len() != TOKEN_BYTES * 2 || !s.is_ascii() {
            return None;
        }
        let mut t = [0u8; TOKEN_BYTES];
        for (i, b) in t.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Token(t))
    }

    /// Constant-time comparison.
    pub fn matches(&self, other: &[u8; TOKEN_BYTES]) -> bool {
        let mut diff = 0u8;
        for (a, b) in self.0.iter().zip(other) {
            diff |= a ^ b;
        }
        diff == 0
    }
}

/// The host's side before the child connected.
pub struct Listener {
    endpoint: PrivateEndpoint,
    token: Token,
    inner: platform::Listening,
}

impl Listener {
    /// A private endpoint named `<prefix>-<random>` and a fresh token. The address exists from now on.
    pub fn create(prefix: &str, access: Access) -> std::io::Result<Listener> {
        let endpoint = PrivateEndpoint::create_named(prefix)?;
        let inner = platform::listen(&endpoint.address, access)?;
        Ok(Listener {
            endpoint,
            token: Token::random()?,
            inner,
        })
    }

    pub fn address(&self) -> &str {
        &self.endpoint.address
    }

    pub fn token(&self) -> &Token {
        &self.token
    }

    /// The private directory of the endpoint (Unix), where a token file for an elevated child can go.
    pub fn private_dir(&self) -> Option<&std::path::Path> {
        self.endpoint.dir()
    }

    /// Waits for the child to connect and authenticate, then starts the peer. `expected_pid` is the process the host started (checked
    /// where the platform reports the peer's pid). `look` looks at it every [`TICK`] until the handshake is done, and ends the wait when
    /// the child exited or gets nowhere. The endpoint (on Unix its
    /// private folder) is removed when this returns, connected or not: an established connection needs no address,
    /// and a host that ends without dropping its children (a crash, `exit`) leaves nothing behind in the temp folder.
    pub(crate) async fn accept(
        self,
        expected_pid: Option<u32>,
        mut look: impl FnMut() -> Result<(), StartFailed>,
        handler: Arc<dyn Handler>,
        opts: PeerOptions,
    ) -> Result<Peer, IpcError> {
        let label = opts.label.clone();
        let accepting = waited_for(self.inner.accept(), &mut look, "did not connect").await?;
        let mut stream = accepting.map_err(|e| IpcError::Spawn(format!("cannot accept {label}'s connection: {e}")))?;
        let hello = frame::read_body(&mut stream.io, HANDSHAKE_MAX);
        let body = waited_for(hello, &mut look, "connected but sent no handshake")
            .await?
            .map_err(|e| handshake_error(&label, e))?;
        // The versions first: a child of another frame version lays the rest of its Hello out differently.
        if let Some((version, _)) = frame::handshake_versions(&body).filter(|(v, _)| *v != VERSION) {
            return Err(IpcError::Spawn(frame_version_mismatch(&label, version)));
        }
        let (protocol, token, pid) = match frame::decode_body(&body) {
            Ok(Frame::Hello { protocol, token, pid, .. }) => (protocol, token, pid),
            Ok(other) => return Err(IpcError::Protocol(format!("{label} sent {other:?} instead of its handshake"))),
            Err(e) => return Err(handshake_error(&label, e)),
        };
        if !self.token.matches(&token) {
            return Err(IpcError::Protocol(format!("{label} presented a wrong session token")));
        }
        if let Some(why) = opts.protocol.mismatch(protocol, &label) {
            return Err(IpcError::Spawn(why));
        }
        if let Some(expected) = expected_pid {
            // The peer's pid as the OS reports it, else what it claims; both must be the started process.
            let actual = stream.peer_pid.unwrap_or(pid);
            if actual != expected || pid != expected {
                return Err(IpcError::Protocol(format!(
                    "the process that connected (pid {actual}) is not {label} (pid {expected})"
                )));
            }
        }
        let welcome = Frame::Welcome {
            version: VERSION,
            protocol: opts.protocol,
        };
        waited_for(
            frame::write_frame(&mut stream.io, &welcome, HANDSHAKE_MAX),
            &mut look,
            "did not take the answer to its handshake",
        )
        .await?
        .map_err(|e| handshake_error(&label, e))?;
        drop(self.endpoint);
        Ok(Peer::start(stream.io, handler, opts, &tokio::runtime::Handle::current()))
    }
}

/// What `step` of a handshake answers, unless `look` ends the start first. `not_done` says what is missing then.
async fn waited_for<T>(
    step: impl Future<Output = T>,
    look: &mut impl FnMut() -> Result<(), StartFailed>,
    not_done: &str,
) -> Result<T, IpcError> {
    let mut step = std::pin::pin!(step);
    loop {
        tokio::select! {
            done = &mut step => return Ok(done),
            _ = tokio::time::sleep(TICK) => look().map_err(|failed| IpcError::Died(match failed {
                StartFailed::Exited(how) => how,
                StartFailed::Stuck(why) => format!("it {not_done}: {why}"),
            }))?,
        }
    }
}

/// Why a child of frame version `version` is refused.
fn frame_version_mismatch(label: &str, version: u16) -> String {
    if version < VERSION {
        format!(
            "{label} is too old: it uses frame version {version} and this Debrief uses {VERSION}; it needs an update built with a current SDK"
        )
    } else {
        format!("{label} needs a newer Debrief: it uses frame version {version} and this Debrief uses {VERSION}; update Debrief")
    }
}

fn handshake_error(label: &str, e: FrameError) -> IpcError {
    match e {
        FrameError::Closed | FrameError::Io(_) => IpcError::Died(format!("{label} closed the connection during the handshake ({e})")),
        other => IpcError::Protocol(format!("{label}: {other}")),
    }
}

/// The child's side of the handshake: connects to `address` and authenticates with `token`; returns the stream
/// to start a [`Peer`] on (after the child locked itself down). For connections whose protocol carries no version
/// ([`ProtocolVersion::UNVERSIONED`]); see [`handshake_speaking`].
pub async fn handshake(address: &str, token: &Token, label: &str) -> Result<Box<dyn Duplex>, IpcError> {
    handshake_speaking(address, token, label, ProtocolVersion::UNVERSIONED).await
}

/// [`handshake`] for a child that speaks `protocol` (a plugin: the plugin protocol it was built for). The host
/// refuses a protocol it cannot serve with a message saying which side to update.
pub async fn handshake_speaking(address: &str, token: &Token, label: &str, protocol: ProtocolVersion) -> Result<Box<dyn Duplex>, IpcError> {
    Ok(Box::new(platform_handshake(address, token, label, protocol).await?))
}

/// [`handshake_speaking`] on this platform's stream type (Unix: so the child can move it to another runtime).
pub(crate) async fn platform_handshake(
    address: &str,
    token: &Token,
    label: &str,
    protocol: ProtocolVersion,
) -> Result<platform::Stream, IpcError> {
    let mut io = platform::connect(address)
        .await
        .map_err(|e| IpcError::Spawn(format!("cannot connect to {label}: {e}")))?;
    let hello = Frame::Hello {
        version: VERSION,
        protocol,
        token: token.0,
        pid: std::process::id(),
    };
    frame::write_frame(&mut io, &hello, HANDSHAKE_MAX)
        .await
        .map_err(|e| handshake_error(label, e))?;
    // The host that started this process answers at once or is busy; when it ends, the connection closes.
    match tokio::time::timeout(HANG_GUARD, frame::read_frame(&mut io, HANDSHAKE_MAX)).await {
        Err(_) => Err(IpcError::Protocol(format!("{label} did not answer the handshake"))),
        Ok(Err(e)) => Err(handshake_error(label, e)),
        Ok(Ok(Frame::Welcome { version: VERSION, .. })) => Ok(io),
        Ok(Ok(other)) => Err(IpcError::Protocol(format!("{label} answered the handshake with {other:?}"))),
    }
}

/// [`handshake`], then a [`Peer`] on the current runtime.
pub async fn connect(address: &str, token: &Token, handler: Arc<dyn Handler>, opts: PeerOptions) -> Result<Peer, IpcError> {
    let io = handshake(address, token, &opts.label).await?;
    Ok(Peer::start(io, handler, opts, &tokio::runtime::Handle::current()))
}

/// A connected stream and the peer's process id, when the OS reports it.
pub(crate) struct Accepted {
    pub io: Box<dyn Duplex>,
    pub peer_pid: Option<u32>,
}

#[cfg(unix)]
mod platform {
    use super::{Accepted, Access};
    use std::io;
    use tokio::net::{UnixListener, UnixStream};

    pub struct Listening(UnixListener);

    pub fn listen(address: &str, _access: Access) -> io::Result<Listening> {
        use std::os::unix::fs::PermissionsExt;
        // Binding needs a runtime context for tokio; a std listener converted later does not.
        let std_listener = std::os::unix::net::UnixListener::bind(address)?;
        std::fs::set_permissions(address, std::fs::Permissions::from_mode(0o600))?;
        std_listener.set_nonblocking(true)?;
        // `from_std` registers with a reactor: the shared runtime's.
        let _g = crate::runtime::shared().map_err(io::Error::other)?.enter();
        Ok(Listening(UnixListener::from_std(std_listener)?))
    }

    impl Listening {
        pub async fn accept(self) -> io::Result<Accepted> {
            let (s, _) = self.0.accept().await?;
            let peer_pid = s.peer_cred().ok().and_then(|c| c.pid()).and_then(|p| u32::try_from(p).ok());
            Ok(Accepted { io: Box::new(s), peer_pid })
        }
    }

    pub type Stream = UnixStream;

    pub async fn connect(address: &str) -> io::Result<UnixStream> {
        UnixStream::connect(address).await
    }
}

#[cfg(windows)]
mod platform {
    use super::{Accepted, Access};
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;

    /// Full control for the owner (the user running Debrief) and nobody else.
    const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";
    /// Also the Administrators group (an elevated child may run as another administrator account).
    const OWNER_AND_ADMINS: &str = "D:P(A;;GA;;;OW)(A;;GA;;;BA)";

    pub struct Listening(NamedPipeServer);

    pub fn listen(address: &str, access: Access) -> io::Result<Listening> {
        let sddl = match &access {
            Access::Owner => OWNER_ONLY.to_string(),
            Access::OwnerAndAdmins => OWNER_AND_ADMINS.to_string(),
            Access::OwnerInContainer(sid) => {
                // A SID string has only `S`, digits and dashes: nothing that could change the descriptor.
                if !sid.starts_with("S-1-15-2-") || !sid.chars().all(|c| c == 'S' || c == '-' || c.is_ascii_digit()) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "not an AppContainer SID"));
                }
                // Both the user and the container must be allowed (an AppContainer's access check needs both), and
                // the pipe is labelled low integrity so a container (below low) may write to it.
                format!("D:P(A;;GA;;;OW)(A;;GA;;;{sid})S:(ML;;NW;;;LW)")
            }
        };
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is a valid NUL-terminated string that outlives the call; the descriptor it allocates is
        // freed below after the pipe instance (which copies it) has been created.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(wide.as_ptr()), SDDL_REVISION_1, &mut descriptor, None)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let mut options = ServerOptions::new();
        // The first instance: nobody can have created this name before (it is random, and we are first).
        options.first_pipe_instance(true).reject_remote_clients(true).max_instances(1);
        let _g = crate::runtime::shared().map_err(io::Error::other)?.enter();
        // SAFETY: `attributes` points at a valid descriptor for the duration of the call.
        let result = unsafe {
            options.create_with_security_attributes_raw(address, &mut attributes as *mut SECURITY_ATTRIBUTES as *mut std::ffi::c_void)
        };
        // SAFETY: allocated by the conversion call above and no longer used.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        result.map(Listening)
    }

    impl Listening {
        pub async fn accept(self) -> io::Result<Accepted> {
            self.0.connect().await?;
            let mut pid = 0u32;
            // SAFETY: the handle is a connected pipe server instance owned by `self.0`; `pid` is a valid out pointer.
            let peer_pid = unsafe { GetNamedPipeClientProcessId(HANDLE(self.0.as_raw_handle()), &mut pid) }
                .ok()
                .map(|_| pid);
            Ok(Accepted {
                io: Box::new(self.0),
                peer_pid,
            })
        }
    }

    pub type Stream = NamedPipeClient;

    pub async fn connect(address: &str) -> io::Result<NamedPipeClient> {
        const ERROR_PIPE_BUSY: i32 = 231;
        let started = std::time::Instant::now();
        loop {
            match ClientOptions::new().open(address) {
                Ok(c) => return Ok(c),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && started.elapsed() < std::time::Duration::from_secs(2) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicU32, Ordering};
    #[cfg(unix)]
    use std::time::Duration;

    /// What the child does until it has answered: its steps, each after so many seconds.
    #[cfg(unix)]
    enum Does {
        /// It exits at this look.
        Exits(u32),
        /// It connects after the first number of seconds and sends its handshake after the second.
        Answers(u64, u64),
        /// It connects and sends nothing.
        OnlyConnects,
        Nothing,
    }

    #[cfg(unix)]
    const LOOKS_A_SECOND: u64 = 1_000 / crate::start_look::TICK.as_millis() as u64;

    /// The launch of a child that does this, and how often it was looked at. `busy`: it uses the processor meanwhile.
    #[cfg(unix)]
    async fn started(idle: Duration, does: Does, busy: bool) -> (Result<Peer, IpcError>, u32) {
        use paddock_proc::{Cpu, Liveness};
        let listener = Listener::create("debrief-test-late", Access::Owner).unwrap();
        let (address, token) = (listener.address().to_string(), listener.token().clone());
        let looks = Arc::new(AtomicU32::new(0));
        let mut judge = crate::start_look::StartLook::new("the late child", idle);
        let exits_at = if let Does::Exits(at) = does { at } else { u32::MAX };
        let (looked, mut looked_at) = tokio::sync::watch::channel(0u32);
        let seen = looks.clone();
        let look = move || {
            let n = seen.fetch_add(1, Ordering::Relaxed);
            looked.send_replace(n);
            if n >= exits_at {
                return Err(StartFailed::Exited("the late child exited while starting (status 7)".into()));
            }
            judge.look(|| (Liveness::Running, Cpu::Used(Duration::new(0, if busy { n * 1_000 } else { 0 }))))
        };
        let child = tokio::spawn(async move {
            let (connects, answers) = match does {
                Does::Answers(connects, answers) => (connects, Some(answers)),
                Does::OnlyConnects => (0, None),
                Does::Exits(_) | Does::Nothing => return std::future::pending().await,
            };
            // The child is late by looks, not by time: it goes on when it has been looked at for so many seconds.
            let after = |seconds: u64| move |n: &u32| u64::from(*n) >= seconds * LOOKS_A_SECOND;
            looked_at.wait_for(after(connects)).await.unwrap();
            eprintln!("DIAG child connects, seen look {}", *looked_at.borrow());
            let mut io = platform::connect(&address).await.unwrap();
            eprintln!("DIAG child connected, seen look {}", *looked_at.borrow());
            let Some(answers) = answers else {
                return std::future::pending().await;
            };
            looked_at.wait_for(after(connects + answers)).await.unwrap();
            let hello = Frame::Hello {
                version: VERSION,
                protocol: ProtocolVersion::UNVERSIONED,
                token: token.0,
                pid: std::process::id(),
            };
            frame::write_frame(&mut io, &hello, HANDSHAKE_MAX).await.unwrap();
            assert!(matches!(frame::read_frame(&mut io, HANDSHAKE_MAX).await, Ok(Frame::Welcome { .. })));
        });
        let handler = Arc::new(crate::peer::NoCalls);
        let r = listener
            .accept(Some(std::process::id()), look, handler, PeerOptions::new("the late child"))
            .await;
        match r.is_ok() {
            true => child.await.unwrap(),
            false => child.abort(),
        }
        (r, looks.load(Ordering::Relaxed))
    }

    #[cfg(unix)]
    fn why(r: Result<Peer, IpcError>) -> String {
        match r {
            Err(IpcError::Died(why)) => why,
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("accepted"),
        }
    }

    /// A child that is slow on a busy computer is waited for: for its connection and for its handshake, in one judgement of what it
    /// does. Time is tokio's paused clock, which goes on by itself from look to look.
    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn a_child_is_waited_for_while_it_works_until_its_handshake_is_done() {
        let idle = crate::process::DEFAULT_CONNECT_WINDOW;
        for does in [Does::Answers(0, 12), Does::Answers(40, 0), Does::Answers(40, 40)] {
            let (r, _) = started(idle, does, true).await;
            assert!(r.is_ok(), "{:?}", r.err());
        }
        let (r, looks) = started(idle, Does::OnlyConnects, false).await;
        eprintln!("DIAG after the others: {looks} looks");
        let said = why(r);
        assert!(
            said.contains("connected but sent no handshake") && said.contains("has done nothing"),
            "{said}"
        );
        assert!((600..640).contains(&looks), "{looks}");
        let (r, looks) = started(idle, Does::Nothing, false).await;
        let said = why(r);
        assert!(said.contains("did not connect") && said.contains("has done nothing"), "{said}");
        assert!((600..640).contains(&looks), "{looks}");
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn diag_only_connects_alone() {
        let real = std::time::Instant::now();
        let (r, looks) = started(crate::process::DEFAULT_CONNECT_WINDOW, Does::OnlyConnects, false).await;
        eprintln!("DIAG alone: {looks} looks in {:?}: {}", real.elapsed(), why(r));
        let real = std::time::Instant::now();
        let (r, looks) = started(crate::process::DEFAULT_CONNECT_WINDOW, Does::Answers(0, 0), false).await;
        eprintln!("DIAG answers at once: {looks} looks in {:?}: {:?}", real.elapsed(), r.err());
        panic!("DIAG end");
    }

    /// ADR 0071: a test's child, whose first run a busy computer may hold for long, is waited for until it connects or exits.
    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn until_connected_only_an_exit_ends_the_wait() {
        let (r, looks) = started(crate::process::UNTIL_CONNECTED, Does::Exits(1600), false).await;
        let said = why(r);
        assert!(said.contains("exited while starting"), "{said}");
        assert_eq!(looks, 1601);
    }

    #[test]
    fn tokens_roundtrip_through_hex_and_compare() {
        let t = Token::random().unwrap();
        assert_eq!(Token::from_hex(&t.to_hex()), Some(t.clone()));
        assert!(t.matches(&t.0));
        let mut other = t.0;
        other[31] ^= 1;
        assert!(!t.matches(&other));
        assert_eq!(Token::from_hex("zz"), None);
        assert_eq!(Token::from_hex(&"g".repeat(64)), None);
        assert_eq!(format!("{t:?}"), "Token(..)");
    }
}
