//! The handshake (ADR 0001 "private endpoint + token + peer-pid handshake"): the host listens and checks `Hello` (frame
//! version, protocol version, token in constant time, the claimed pid against what the OS reports); the client connects
//! and waits for `Welcome`. A refusal is a `Fail` with id 0 and a code from [`codes`], so the client can say why.
//!
//! Every limit runs on the injected [`Clock`]: the accept wait, and each handshake, which a watchdog ends by closing the
//! stream when its time is up (so a silent client holds only its own handshake, never the listener). An
//! [`Authenticator`] is cheap to clone, so a server authenticates each client on a thread of its own.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::endlog::ReasonOutcome;
use crate::endpoint::{Access, Listener, Stream};
use crate::error::{IpcError, RemoteError, codes};
use crate::frame::{self, Frame, FrameError, FrameLimit, ProtocolVersion};
use crate::token::Token;
use paddock_env::hang_guard::at_most;
use paddock_jobs::CancelToken;
use paddock_jobs::time::{Clock, Deadline, SystemClock};
use std::cell::Cell;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a client has for its `Hello` and a host for its `Welcome`.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// [`HANDSHAKE_TIMEOUT`] in a program; a test waits for a late peer ([`at_most`]).
pub(crate) const fn handshake_limit() -> Duration {
    at_most(HANDSHAKE_TIMEOUT)
}

/// How long one OS accept waits before the accept loop looks at its clock and its `alive` check again.
pub(crate) const ACCEPT_SLICE: Duration = Duration::from_millis(50);

/// An authenticated connection, ready for a [`Peer`](crate::Peer).
pub struct Connection {
    pub(crate) stream: Stream,
    pub(crate) limit: FrameLimit,
    peer_pid: Option<u32>,
    peer_uid: Option<u32>,
    protocol: ProtocolVersion,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("peer_pid", &self.peer_pid)
            .field("protocol", &self.protocol)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// A connection over `stream` without a handshake (both ends in one process, or a test that plays the other side).
    pub fn raw(stream: Stream, limit: FrameLimit) -> Connection {
        Connection {
            stream,
            limit,
            peer_pid: None,
            peer_uid: None,
            protocol: ProtocolVersion::UNVERSIONED,
        }
    }

    /// The other side's process id: what the OS reports, else what it claimed (host side); `None` on the client side.
    pub fn peer_pid(&self) -> Option<u32> {
        self.peer_pid
    }

    /// The other side's user id where the OS tells (Unix); `None` otherwise.
    pub fn peer_uid(&self) -> Option<u32> {
        self.peer_uid
    }

    /// The protocol the other side speaks (from its `Hello` or `Welcome`).
    pub fn protocol(&self) -> ProtocolVersion {
        self.protocol
    }

    /// The frame limit of this connection.
    pub fn limit(&self) -> FrameLimit {
        self.limit
    }

    /// The raw stream, for tests and diagnostics that must write bytes a [`Peer`](crate::Peer) never would.
    pub fn stream_mut(&mut self) -> &mut Stream {
        &mut self.stream
    }
}

/// Runs `f` on `stream` with a watchdog on `clock`: when `limit` passes first, the stream is closed (the blocked read
/// ends) and the result is [`IpcError::Timeout`].
fn bounded<T>(
    stream: &mut Stream,
    clock: &Arc<dyn Clock>,
    limit: Duration,
    f: impl FnOnce(&mut Stream) -> Result<T, IpcError>,
) -> Result<T, IpcError> {
    let closer = stream.closer()?;
    let done = CancelToken::new();
    let fired = Arc::new(AtomicBool::new(false));
    let (clock, d, flag) = (clock.clone(), done.clone(), fired.clone());
    let watchdog = std::thread::Builder::new()
        .name("paddock-ipc-handshake-watchdog".into())
        .spawn(move || {
            if clock.wait(limit, &d).is_ok() {
                flag.store(true, Ordering::SeqCst);
                closer.close();
            }
        })
        .map_err(|e| IpcError::Spawn(format!("cannot start a handshake watchdog: {e}")))?;
    let result = f(stream);
    done.cancel();
    paddock_proc::cleanup::join_warn("the handshake watchdog", watchdog);
    if fired.load(Ordering::SeqCst) {
        return Err(IpcError::Timeout);
    }
    result
}

/// The refusal a client gets for `e`, decided after [`bounded`] returned, so nothing is written to a stream its watchdog
/// closed (that is [`IpcError::Timeout`]): `busy` when this side could not start the handshake ([`bounded`] fails before the
/// hello is read only when it cannot copy the stream or start its watchdog: no descriptor or thread left), `invalid` for a
/// hello that could not be read. `None` for the checks that answered the client themselves (version, auth) and for a stream
/// that is gone. `invalid` is a stopgap of ADR 0072 (I7) that M3 maps to `protocol`.
fn refusal(e: &IpcError) -> Option<(&'static str, String)> {
    match e {
        IpcError::Spawn(why) | IpcError::Io { message: why, .. } => Some((
            codes::BUSY,
            format!("the host cannot take a connection now ({why}); try again later"),
        )),
        IpcError::Protocol(why) => Some((codes::INVALID, why.clone())),
        _ => None,
    }
}

/// Where the user id of the other end of a connection comes from (IP1 item 5): the OS for a [`Stream`], a fake in tests.
pub trait PeerCredentials {
    /// The user id of the process on the other end where the OS tells (Unix); `None` otherwise.
    fn peer_uid(&self) -> Option<u32>;
}

impl PeerCredentials for Stream {
    fn peer_uid(&self) -> Option<u32> {
        Stream::peer_uid(self)
    }
}

/// This process's own user id (Unix); `None` elsewhere, where the endpoint's access list decides who may connect.
fn own_uid() -> Option<u32> {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` has no arguments and cannot fail.
        #[allow(unsafe_code)]
        Some(unsafe { libc::geteuid() })
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// A test-only act gate (ADR 0122 §4, rule 99): called with the accepted stream after `accept` and before the endpoint reads
/// or refuses it, so an endings rig can hold the endpoint until the client's bytes are queued and measure them
/// (`testing::endings::QueueGate`). It must return; the endpoint goes on when it does.
#[cfg(any(test, feature = "test-support"))]
pub type ActGate = Arc<dyn Fn(&Stream) + Send + Sync>;

/// What a host checks in a `Hello`: cheap to clone, so each client is authenticated on its own thread.
#[derive(Clone)]
pub struct Authenticator {
    token: Token,
    limit: FrameLimit,
    protocol: ProtocolVersion,
    name: String,
    clock: Arc<dyn Clock>,
    timeout: Duration,
    /// Refuse a client that runs as another user (Unix); off for a service that other accounts connect to.
    same_account: bool,
    /// The test-only act gate ([`ActGate`]).
    #[cfg(any(test, feature = "test-support"))]
    act_gate: Option<ActGate>,
}

impl std::fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticator")
            .field("protocol", &self.protocol)
            .field("name", &self.name)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Authenticator {
    /// Holds this side at the test-only act gate, if one is set ([`ActGate`]); nothing in a shipped build.
    fn at_act_gate(&self, _stream: &Stream) {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(gate) = &self.act_gate {
            gate(_stream);
        }
    }

    /// Answers a client that cannot be served now (too many connections) with a `busy` refusal and closes it.
    pub fn refuse_busy(&self, mut stream: Stream, message: &str) {
        self.at_act_gate(&stream);
        let sent = Cell::new(ReasonOutcome::Unsent);
        self.refuse(&mut stream, codes::BUSY, message, &sent);
        crate::endlog::log_handshake_end(
            &self.name,
            std::time::Instant::now(),
            &IpcError::Spawn(message.to_string()),
            sent.get(),
        );
    }

    /// Authenticates a client accepted on the listener (its pid as the OS reported it) within this authenticator's
    /// handshake limit on its clock; with `pid`, only that process.
    pub fn authenticate(
        &self,
        stream: Stream,
        os_pid: Option<u32>,
        pid: Option<u32>,
    ) -> Result<Connection, IpcError> {
        let uid = Stream::peer_uid(&stream);
        self.authenticate_with_uid(stream, os_pid, pid, uid)
    }

    /// [`Authenticator::authenticate`] with the user id taken from `credentials`. **Test support**: it lets the caller say
    /// whose uid the client has, so it is hidden from the documentation and must not be used outside tests.
    #[doc(hidden)]
    pub fn authenticate_as(
        &self,
        stream: Stream,
        os_pid: Option<u32>,
        pid: Option<u32>,
        credentials: &dyn PeerCredentials,
    ) -> Result<Connection, IpcError> {
        self.authenticate_with_uid(stream, os_pid, pid, credentials.peer_uid())
    }

    fn authenticate_with_uid(
        &self,
        stream: Stream,
        os_pid: Option<u32>,
        pid: Option<u32>,
        peer_uid: Option<u32>,
    ) -> Result<Connection, IpcError> {
        self.at_act_gate(&stream);
        let started = std::time::Instant::now();
        let sent = Cell::new(ReasonOutcome::Unsent);
        let result = self.authenticate_inner(stream, os_pid, pid, peer_uid, &sent);
        // A refused or lost handshake is the end of a connection: its one line (WP-7). An accepted one ends later, in the peer.
        if let Err(e) = &result {
            crate::endlog::log_handshake_end(&self.name, started, e, sent.get());
        }
        result
    }

    fn authenticate_inner(
        &self,
        mut stream: Stream,
        os_pid: Option<u32>,
        pid: Option<u32>,
        peer_uid: Option<u32>,
        sent: &Cell<ReasonOutcome>,
    ) -> Result<Connection, IpcError> {
        // Before anything is read: a client of another account never gets to present a token.
        if let Err(e) = self.check_account(peer_uid) {
            self.refuse(
                &mut stream,
                codes::AUTH,
                "this host serves its own account only",
                sent,
            );
            return Err(e);
        }
        // Before the hello wait starts: a connection the OS says is not the process this host started is refused at once.
        if let (Some(os), Some(expected)) = (os_pid, pid)
            && os != expected
        {
            self.refuse(&mut stream, codes::AUTH, "wrong process", sent);
            return Err(IpcError::Auth(format!(
                "expected process {expected}, the OS reports {os}"
            )));
        }
        let checked = bounded(&mut stream, &self.clock, self.timeout, |s| {
            self.check_hello(s, os_pid, pid, sent)
        });
        let (protocol, claimed) = match checked {
            Ok(checked) => checked,
            Err(e) => {
                // Every refusal says why (CI run 7763): `check_hello` answers version and auth itself; the rest is
                // answered here, else the client only sees the stream end and cannot tell a busy host from a crashed one.
                if let Some((code, why)) = refusal(&e) {
                    self.refuse(&mut stream, code, &why, sent);
                }
                return Err(e);
            }
        };
        Ok(Connection {
            stream,
            limit: self.limit,
            peer_pid: os_pid.or(Some(claimed)),
            peer_uid,
            protocol,
        })
    }

    fn check_account(&self, peer: Option<u32>) -> Result<(), IpcError> {
        let Some(me) = own_uid().filter(|_| self.same_account) else {
            return Ok(());
        };
        match peer {
            Some(uid) if uid == me => Ok(()),
            Some(uid) => Err(IpcError::Auth(format!(
                "the client runs as another user (uid {uid}; this side runs as {me})"
            ))),
            None => Err(IpcError::Auth(
                "the user id of the client could not be read".into(),
            )),
        }
    }

    /// Tells the peer why the handshake is refused; records in `sent` whether the write went through (the end line's `reason`).
    fn refuse(&self, stream: &mut Stream, code: &str, message: &str, sent: &Cell<ReasonOutcome>) {
        let fail = Frame::Fail {
            id: 0,
            error: RemoteError::new(code, message),
        };
        let failed = paddock_proc::cleanup::logged(
            "telling the peer why the handshake was refused",
            frame::write_frame(stream, &fail, self.limit),
        );
        sent.set(ReasonOutcome::of_write(!failed));
    }

    fn check_hello(
        &self,
        stream: &mut Stream,
        os_pid: Option<u32>,
        pid: Option<u32>,
        sent: &Cell<ReasonOutcome>,
    ) -> Result<(ProtocolVersion, u32), IpcError> {
        let body = match frame::read_body(stream, self.limit) {
            Ok(b) => b,
            Err(FrameError::Closed) => {
                return Err(IpcError::Closed("the client left before its hello".into()));
            }
            Err(e) => return Err(IpcError::Protocol(e.to_string())),
        };
        let Some((version, protocol)) = frame::handshake_versions(&body) else {
            return Err(IpcError::Protocol("the first frame was not a hello".into()));
        };
        if version != frame::VERSION {
            let m = format!(
                "the other side uses frame version {version}, this side {}; update the older one",
                frame::VERSION
            );
            self.refuse(stream, codes::VERSION, &m, sent);
            return Err(IpcError::Version(m));
        }
        let protocol = protocol.unwrap_or_default();
        if let Some(m) = self
            .protocol
            .mismatch(protocol, "the other side", &self.name)
        {
            self.refuse(stream, codes::VERSION, &m, sent);
            return Err(IpcError::Version(m));
        }
        let (token, claimed) = match frame::decode_body(&body) {
            Ok(Frame::Hello { token, pid, .. }) => (token, pid),
            Ok(_) => return Err(IpcError::Protocol("the hello is not valid".into())),
            Err(e) => {
                return Err(IpcError::Protocol(format!("the hello is not valid: {e}")));
            }
        };
        if !self.token.matches(&token) {
            self.refuse(stream, codes::AUTH, "wrong token", sent);
            return Err(IpcError::Auth("the client presented a wrong token".into()));
        }
        if let Some(os) = os_pid
            && os != claimed
        {
            self.refuse(stream, codes::AUTH, "wrong process", sent);
            return Err(IpcError::Auth(format!(
                "the client claims pid {claimed} but the OS reports {os}"
            )));
        }
        if let Some(expected) = pid
            && os_pid.unwrap_or(claimed) != expected
        {
            self.refuse(stream, codes::AUTH, "wrong process", sent);
            return Err(IpcError::Auth(format!(
                "expected process {expected}, got {claimed}"
            )));
        }
        let welcome = Frame::Welcome {
            version: frame::VERSION,
            protocol: self.protocol,
        };
        frame::write_frame(stream, &welcome, self.limit)
            .map_err(|e| IpcError::Closed(e.to_string()))?;
        Ok((protocol, claimed))
    }
}

/// The listening side: a private endpoint, the token a client must present and the protocol this side serves.
pub struct Host {
    listener: Listener,
    auth: Authenticator,
}

impl Host {
    /// A fresh endpoint and token. Give [`Host::endpoint`] and [`Host::token`] to the child.
    pub fn listen(limit: FrameLimit, protocol: ProtocolVersion) -> io::Result<Host> {
        Host::with(Listener::bind()?, Token::random()?, limit, protocol)
    }

    /// [`Host::listen`] with the socket folder under `dir` (the app's runtime folder).
    pub fn listen_in(dir: &Path, limit: FrameLimit, protocol: ProtocolVersion) -> io::Result<Host> {
        Host::with(Listener::bind_in(dir)?, Token::random()?, limit, protocol)
    }

    /// A host on a fixed endpoint with a known token (a service whose clients find it through a discovery file).
    pub fn listen_at(
        name: &str,
        access: &Access,
        token: Token,
        limit: FrameLimit,
        protocol: ProtocolVersion,
    ) -> io::Result<Host> {
        Host::with(Listener::bind_fixed(name, access)?, token, limit, protocol)
    }

    fn with(
        listener: Listener,
        token: Token,
        limit: FrameLimit,
        protocol: ProtocolVersion,
    ) -> io::Result<Host> {
        Ok(Host {
            listener,
            auth: Authenticator {
                token,
                limit,
                protocol,
                name: "app".into(),
                clock: Arc::new(SystemClock),
                timeout: handshake_limit(),
                same_account: false,
                #[cfg(any(test, feature = "test-support"))]
                act_gate: None,
            },
        })
    }

    /// Names this side in version refusals ("this Debrief speaks 2.0"); "app" by default.
    pub fn named(mut self, name: impl Into<String>) -> Host {
        self.auth.name = name.into();
        self
    }

    /// Refuses a client that does not run as the account of this process (Unix; IP1 item 5). For a host whose clients
    /// are its own children or the user's own helpers; a service that other accounts connect to leaves it off.
    ///
    /// **On Windows this checks nothing**: the OS gives no user id for a named pipe's client here, and the pipe's access
    /// list (`endpoint::Access::owner_only()`, a DACL) is the protection. Use it together with that list, not instead.
    pub fn same_account_only(mut self) -> Host {
        self.auth.same_account = true;
        self
    }

    /// The clock the accept wait and each handshake's limit run on, and that limit ([`HANDSHAKE_TIMEOUT`] by default). Test
    /// only (rule 99): a shipped build cannot call it; the link server sets its configured clock through [`Host::clocked`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_clock(self, clock: Arc<dyn Clock>, handshake: Duration) -> Host {
        self.clocked(clock, handshake)
    }

    /// `Host::with_clock` for this crate's own wiring: the link server sets the clock of its `ServerConfig`.
    pub(crate) fn clocked(mut self, clock: Arc<dyn Clock>, handshake: Duration) -> Host {
        self.auth.clock = clock;
        self.auth.timeout = handshake;
        self
    }

    /// Calls `gate` with each accepted stream before this host (and every [`Authenticator`] taken from it afterwards) reads or
    /// refuses it. Test only (rule 99; ADR 0122 §4): a shipped build has no gate.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_act_gate(mut self, gate: ActGate) -> Host {
        self.auth.act_gate = Some(gate);
        self
    }

    /// The endpoint name.
    pub fn endpoint(&self) -> &str {
        self.listener.name()
    }

    /// The token.
    pub fn token(&self) -> &Token {
        &self.auth.token
    }

    /// The frame limit.
    pub fn limit(&self) -> FrameLimit {
        self.auth.limit
    }

    /// The protocol this side serves.
    pub fn protocol(&self) -> ProtocolVersion {
        self.auth.protocol
    }

    /// The checks of a `Hello`, to authenticate accepted clients elsewhere (a thread per client).
    pub fn authenticator(&self) -> Authenticator {
        self.auth.clone()
    }

    /// After an accept failed with `e`: when no file descriptor was left, the waiting client is accepted on the listener's
    /// reserve one and told `busy` with the cause, instead of waiting in the queue for its own limit while this side fails
    /// the same accept again (Linux; CI run 7763). A stopgap of ADR 0072 for I7, to be absorbed by M3/M4.
    pub(crate) fn turn_away(&mut self, e: &io::Error) {
        if crate::endpoint::out_of_descriptors(e)
            && let Some(turned_away) = self.listener.accept_on_spare()
        {
            self.auth.refuse_busy(
                turned_away,
                &format!("the host cannot take a connection now ({e}); try again later"),
            );
        }
    }

    /// Waits at most `slice` (OS time) for one client, without authenticating it. A timeout is `ErrorKind::TimedOut`.
    pub fn accept_raw(&mut self, slice: Duration) -> io::Result<(Stream, Option<u32>)> {
        self.listener.accept(slice)
    }

    /// Waits up to `timeout` (on the clock) for a client and authenticates it.
    pub fn accept(&mut self, timeout: Duration) -> Result<Connection, IpcError> {
        self.accept_while(None, timeout, &mut || Ok(()))
    }

    /// Accepts within `timeout` on the clock, calling `alive` between short waits so the caller can stop early (the
    /// child exited), and, with `pid`, only the process `pid` (the child this host started).
    pub fn accept_while(
        &mut self,
        pid: Option<u32>,
        timeout: Duration,
        alive: &mut dyn FnMut() -> Result<(), IpcError>,
    ) -> Result<Connection, IpcError> {
        let clock = self.auth.clock.clone();
        self.accept_while_on(&clock, pid, timeout, alive)
    }

    /// [`Host::accept_while`] with the deadline on `clock` (the launcher passes the clock of its peer, so the accept and the start
    /// judgement run on one clock). A deadline on a manual clock that is never advanced never passes: a caller that freezes the clock
    /// bounds the wait itself (a paused child under a frozen manual clock is bounded only by the caller).
    pub fn accept_while_on(
        &mut self,
        clock: &Arc<dyn Clock>,
        pid: Option<u32>,
        timeout: Duration,
        alive: &mut dyn FnMut() -> Result<(), IpcError>,
    ) -> Result<Connection, IpcError> {
        let deadline = Deadline::after(clock.clone(), timeout);
        let (stream, os_pid) = loop {
            alive()?;
            if deadline.passed() {
                return Err(IpcError::Timeout);
            }
            match self.listener.accept(ACCEPT_SLICE) {
                Ok(accepted) => break accepted,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => {
                    self.turn_away(&e);
                    return Err(e.into());
                }
            }
        };
        self.auth.authenticate(stream, os_pid, pid)
    }
}

/// The connecting side.
pub struct Client;

/// The listener must run as `me`; an unreadable uid is a refusal too.
#[cfg(unix)]
fn check_same_account(listener_uid: Option<u32>, me: u32) -> Result<(), IpcError> {
    match listener_uid {
        Some(uid) if uid == me => Ok(()),
        Some(_) => Err(IpcError::Auth(
            "the endpoint is served by another account, so the token was not sent".into(),
        )),
        None => Err(IpcError::Auth(
            "the account serving the endpoint could not be read, so the token was not sent".into(),
        )),
    }
}

impl Client {
    /// Connects to `endpoint` and authenticates with `token`, speaking `protocol`, within [`HANDSHAKE_TIMEOUT`].
    pub fn connect(
        endpoint: &str,
        token: &Token,
        limit: FrameLimit,
        protocol: ProtocolVersion,
    ) -> Result<Connection, IpcError> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        Client::connect_on(endpoint, token, limit, protocol, &clock, handshake_limit())
    }

    /// [`Client::connect`] within `timeout`, the connect and the handshake together. The wait for the endpoint is the system's own; what it
    /// took counts on `clock`, which limits the handshake. A host that refuses with a code other than `version` or `auth` (e.g. `busy`) is
    /// [`IpcError::Remote`].
    pub fn connect_on(
        endpoint: &str,
        token: &Token,
        limit: FrameLimit,
        protocol: ProtocolVersion,
        clock: &Arc<dyn Clock>,
        timeout: Duration,
    ) -> Result<Connection, IpcError> {
        let open = |limit| Stream::connect(endpoint, limit);
        Client::connect_through(open, token, limit, protocol, clock, timeout)
    }

    /// [`Client::connect_on`] over the stream that `open` gives within the limit it is told.
    fn connect_through(
        open: impl FnOnce(Duration) -> io::Result<Stream>,
        token: &Token,
        limit: FrameLimit,
        protocol: ProtocolVersion,
        clock: &Arc<dyn Clock>,
        timeout: Duration,
    ) -> Result<Connection, IpcError> {
        let deadline = Deadline::after(clock.clone(), timeout);
        let mut stream = open(timeout)?;
        // Before the token leaves this process: the one answering must run as this account (rule 53: a discovery file only
        // hints; a listener planted by another account must not receive the token). On Windows the server process's token says whose
        // it is (`GetNamedPipeServerProcessId`), not the pipe's access list.
        #[cfg(unix)]
        check_same_account(stream.peer_uid(), paddock_env::current_uid())?;
        #[cfg(windows)]
        stream.check_server_is_me().map_err(|e| {
            IpcError::Auth(format!(
                "the pipe is not served by your account, so the token was not sent: {e}. If the program serving it was started as another account (for example from another administrator's elevated prompt), quit it and start it again as your own account; otherwise close whatever else holds the pipe"
            ))
        })?;
        let hello = Frame::Hello {
            version: frame::VERSION,
            protocol,
            token: *token.as_bytes(),
            pid: std::process::id(),
        };
        // `None` is a limit so large that it never passes.
        let left = deadline.remaining().unwrap_or(timeout);
        if left > Duration::MAX / 2 {
            return Err(IpcError::Timeout);
        }
        let answer = bounded(&mut stream, clock, left, |s| {
            if let Err(e) = frame::write_frame(s, &hello, limit) {
                // A host that refused this connection before it read the hello (a wrong process) has closed its end: the reason
                // it wrote first is still there to read, and is worth more than "broken pipe".
                return match frame::read_frame(s, limit) {
                    Ok(Frame::Fail { error, .. }) => Err(refusal_error(error)),
                    // conformance: dropped-error — the error of the write before it is the one that is told
                    _ => Err(IpcError::Closed(e.to_string())),
                };
            }
            match frame::read_frame(s, limit) {
                Ok(Frame::Welcome { protocol, .. }) => Ok(protocol),
                Ok(Frame::Fail { error, .. }) => Err(refusal_error(error)),
                Ok(other) => Err(IpcError::Protocol(format!(
                    "expected a welcome, got {other:?}"
                ))),
                Err(FrameError::Closed) => Err(IpcError::Closed(
                    "the host closed the connection during the handshake".into(),
                )),
                Err(FrameError::Io(m)) => Err(IpcError::Closed(m)),
                Err(e) => Err(IpcError::Protocol(e.to_string())),
            }
        })?;
        Ok(Connection {
            stream,
            limit,
            peer_pid: None,
            peer_uid: None,
            protocol: answer,
        })
    }
}

/// What a host's `Fail` means to the connecting side.
fn refusal_error(error: RemoteError) -> IpcError {
    if error.is(codes::VERSION) {
        IpcError::Version(error.message)
    } else if error.is(codes::AUTH) {
        IpcError::Auth(error.message)
    } else {
        IpcError::Remote(error)
    }
}

/// It holds the function, not its four callers: one that takes [`HANDSHAKE_TIMEOUT`] itself again is not noticed here.
#[cfg(test)]
#[test]
fn a_program_waits_10_seconds_for_a_handshake_and_a_test_as_long_as_the_hang_guard() {
    assert_eq!(HANDSHAKE_TIMEOUT, Duration::from_secs(10));
    assert_eq!(handshake_limit(), paddock_env::hang_guard::HANG_GUARD);
}

#[cfg(test)]
mod one_limit_tests {
    use super::*;
    use paddock_env::hang_guard::HANG_GUARD;
    use paddock_jobs::time::FakeClock;
    use std::sync::mpsc;

    const LIMIT: Duration = Duration::from_secs(10);

    /// A client whose connect takes `connect` of its [`LIMIT`], to a host that never answers: what it is told, and the host's end.
    fn after_a_connect_of(
        connect: Duration,
        clock: &FakeClock,
    ) -> (mpsc::Receiver<Result<(), IpcError>>, Stream) {
        let (client, host) = crate::endpoint::pair().unwrap();
        let (tell, told) = mpsc::channel();
        let clock = clock.clone();
        std::thread::spawn(move || {
            let on: Arc<dyn Clock> = Arc::new(clock.clone());
            let open = |limit| {
                assert_eq!(limit, LIMIT);
                clock.advance(connect);
                Ok(client)
            };
            let end = Client::connect_through(
                open,
                &Token::random().unwrap(),
                FrameLimit::default(),
                ProtocolVersion::UNVERSIONED,
                &on,
                LIMIT,
            );
            drop(tell.send(end.map(drop)));
        });
        (told, host)
    }

    #[test]
    fn the_handshake_gets_what_the_connect_left_of_the_limit() {
        let clock = FakeClock::new();
        let (told, _silent) = after_a_connect_of(Duration::from_secs(9), &clock);
        assert!(clock.wait_for_started(1, HANG_GUARD));
        clock.advance(Duration::from_millis(999));
        assert_eq!(clock.waiters(), 1, "not before the limit");
        clock.advance(Duration::from_millis(1));
        let end = told.recv_timeout(HANG_GUARD);
        assert_eq!(
            end.expect("it waits on, beyond its limit"),
            Err(IpcError::Timeout)
        );
    }

    #[test]
    fn a_connect_that_took_the_whole_limit_begins_no_handshake() {
        let clock = FakeClock::new();
        let (told, _silent) = after_a_connect_of(LIMIT, &clock);
        assert_eq!(
            told.recv_timeout(HANG_GUARD).unwrap(),
            Err(IpcError::Timeout)
        );
        assert_eq!(clock.waits_started(), 0);
    }
}

#[cfg(test)]
mod expected_pid_tests {
    use super::*;
    use paddock_env::hang_guard::HANG_GUARD;
    use paddock_jobs::time::FakeClock;

    /// A host on `clock` and a client of it that has connected and been accepted.
    fn accepted(clock: &FakeClock) -> (Host, Stream, Stream) {
        let on: Arc<dyn Clock> = Arc::new(clock.clone());
        let mut host = Host::listen(FrameLimit::default(), ProtocolVersion::UNVERSIONED)
            .unwrap()
            .clocked(on, HANG_GUARD);
        let client = Stream::connect(host.endpoint(), HANG_GUARD).unwrap();
        let (stream, _) = host.accept_raw(HANG_GUARD).unwrap();
        (host, stream, client)
    }

    /// The process this host started is not the one that connected, and the OS does not say who connected (`os_pid` None): the
    /// pid in the hello is the only evidence, and it is not the expected one.
    #[test]
    fn a_hello_from_another_process_than_the_expected_one_is_refused_when_the_os_says_nothing() {
        let clock = FakeClock::new();
        let (host, stream, mut client) = accepted(&clock);
        let hello = Frame::Hello {
            version: frame::VERSION,
            protocol: ProtocolVersion::UNVERSIONED,
            token: *host.token().as_bytes(),
            pid: std::process::id(),
        };
        frame::write_frame(&mut client, &hello, FrameLimit::default()).unwrap();
        let r = host
            .authenticator()
            .authenticate(stream, None, Some(std::process::id() + 1));
        assert!(matches!(r, Err(IpcError::Auth(_))), "{:?}", r.err());
    }

    /// The OS names a process other than the expected one: refused before any wait for the hello starts (a silent client is
    /// never waited for).
    #[test]
    fn a_connection_the_os_names_as_another_process_is_refused_before_the_hello_wait() {
        let clock = FakeClock::new();
        let (host, stream, _silent) = accepted(&clock);
        let me = std::process::id();
        let auth = host.authenticator();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(auth.authenticate(stream, Some(me), Some(me + 1)).map(drop));
        });
        // A refusal needs no clock and comes at once; code that waits for the hello first starts a wait on the clock instead.
        let mut result = None;
        assert!(paddock_testkit::poll_until_within(HANG_GUARD, || {
            result = rx.try_recv().ok();
            result.is_some() || clock.waits_started() >= 1
        }));
        assert_eq!(clock.waits_started(), 0, "no hello wait was started");
        let r = result.expect("refused before any hello wait");
        assert!(matches!(r, Err(IpcError::Auth(_))), "{r:?}");
    }
}

#[cfg(all(test, unix))]
mod same_account_tests {
    use super::*;

    #[test]
    fn only_a_listener_of_the_same_account_may_receive_the_token() {
        assert!(check_same_account(Some(501), 501).is_ok());
        let other = check_same_account(Some(0), 501).unwrap_err();
        assert!(
            matches!(&other, IpcError::Auth(m) if m.contains("another account")),
            "{other:?}"
        );
        let unknown = check_same_account(None, 501).unwrap_err();
        assert!(
            matches!(&unknown, IpcError::Auth(m) if m.contains("could not be read")),
            "{unknown:?}"
        );
    }
}
