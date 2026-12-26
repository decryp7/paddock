//! The thin adapter of the stall guard: sockets and threads around the pure rules of [`super::rules`].

use super::rules::{Breaker, Limits, MAX_CONNECTIONS, STOP_MAGIC, Verdict, Watch, is_stop};
use paddock_env::RepeatedFailure;
use paddock_env::clock::{Clock, SystemClock};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often the loops look at the clock.
const TICK: Duration = Duration::from_millis(50);

/// What can go wrong when the guard starts.
#[derive(Debug)]
pub enum StallGuardError {
    /// A loopback port could not be bound.
    Bind(std::io::Error),
    /// The listener could not be made non-blocking.
    Listener(std::io::Error),
}

impl std::fmt::Display for StallGuardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StallGuardError::Bind(e) => write!(f, "cannot listen on 127.0.0.1: {e}"),
            StallGuardError::Listener(e) => write!(f, "cannot set up the listener: {e}"),
        }
    }
}

impl std::error::Error for StallGuardError {}

/// One line of the guard's log (a cut, a refusal, the end): never a request, a header or a key.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// A guard listening on a free loopback port, in front of `upstream`.
pub struct Guard {
    listener: TcpListener,
    port: u16,
    upstream: String,
    limits: Limits,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("listener", &self.listener)
            .field("upstream", &self.upstream)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// What every connection thread shares.
struct Shared {
    upstream: String,
    limits: Limits,
    breaker: Mutex<Breaker>,
    stop: AtomicBool,
    active: AtomicUsize,
    log: Log,
    clock: Arc<dyn Clock>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A thread that panicked while holding the lock left plain data behind: recover it rather than take the guard down.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Guard {
    /// Binds a free port of 127.0.0.1 for a guard in front of `upstream` (`host:port`).
    ///
    /// # Errors
    /// [`StallGuardError::Bind`] when no port can be bound, [`StallGuardError::Listener`] when it cannot be set up.
    pub fn bind(upstream: impl Into<String>, limits: Limits) -> Result<Guard, StallGuardError> {
        Guard::bind_with_clock(upstream, limits, Arc::new(SystemClock))
    }

    /// [`Guard::bind`] reading the stall, the cooldown and the idle limit from `clock` (the clock port, ER-12): a test advances a
    /// [`paddock_env::clock::ManualClock`] instead of waiting. The sockets' own read and write limits stay real time.
    ///
    /// # Errors
    /// As [`Guard::bind`].
    pub fn bind_with_clock(
        upstream: impl Into<String>,
        limits: Limits,
        clock: Arc<dyn Clock>,
    ) -> Result<Guard, StallGuardError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(StallGuardError::Bind)?;
        listener
            .set_nonblocking(true)
            .map_err(StallGuardError::Listener)?;
        let port = listener
            .local_addr()
            .map_err(StallGuardError::Listener)?
            .port();
        Ok(Guard {
            listener,
            port,
            upstream: upstream.into(),
            limits,
            clock,
        })
    }

    /// The port clients connect to.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Serves until a stop request ([`stop`]) or [`Limits::idle_exit`] without a connection. Blocks.
    pub fn serve(self, log: Log) {
        let shared = Arc::new(Shared {
            upstream: self.upstream,
            limits: self.limits,
            breaker: Mutex::new(Breaker::default()),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            log,
            clock: self.clock,
        });
        accept_until_idle(&shared, || self.listener.accept().map(|(client, _)| client));
    }
}

/// Takes connections until a stop request or [`Limits::idle_exit`] without one. A port that gives no connection because it fails (too many
/// open files) counts as without one, too: the guard says so once per cause, tries on and ends at the same limit.
fn accept_until_idle(shared: &Arc<Shared>, mut accept: impl FnMut() -> std::io::Result<TcpStream>) {
    let mut last_connection = shared.clock.instant();
    let mut failure = RepeatedFailure::default();
    while !shared.stop.load(Ordering::SeqCst) {
        let why = match accept() {
            Ok(client) => {
                last_connection = shared.clock.instant();
                failure.over();
                if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    shared.active.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let shared = shared.clone();
                std::thread::spawn(move || {
                    // The client sees its connection closed, which is what the guard is for; the log says why.
                    if let Err(e) = handle(client, &shared) {
                        (shared.log)(&format!("a connection was closed unserved: {e}"));
                    }
                    shared.active.fetch_sub(1, Ordering::SeqCst);
                });
                continue;
            }
            Err(why) => why,
        };
        if why.kind() != std::io::ErrorKind::WouldBlock && failure.note(&why) {
            (shared.log)(&format!(
                "no connection can be taken ({why}): the guard tries on"
            ));
        }
        let quiet = shared
            .clock
            .instant()
            .saturating_duration_since(last_connection);
        if quiet > shared.limits.idle_exit {
            (shared.log)("no connection for a long time: the guard ends");
            return;
        }
        std::thread::sleep(TICK);
    }
}

/// Sends the stop request to the guard on `port`. Returns whether the request was delivered; a missing guard is not an error, and
/// one that is there ends by itself at [`Limits::idle_exit`].
pub fn stop(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_secs(1))
        // conformance: dropped-error — a missing guard is no error, and one that did not hear it ends by itself at [`Limits::idle_exit`]
        .is_ok_and(|mut c| c.write_all(STOP_MAGIC).is_ok())
}

/// Serves one client. An error is one of its sockets or of the system: without the time limits set here a quiet connection would
/// be kept for ever, so it is closed instead.
fn handle(client: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let limits = shared.limits;
    // An accepted socket may inherit the listener's non-blocking mode (BSD, macOS).
    client.set_nonblocking(false)?;
    // The first bytes tell a stop request from traffic; a client sends its request at once, so a quiet connection is dropped.
    client.set_read_timeout(Some(limits.stall))?;
    let mut head = [0u8; 32];
    let n = client.peek(&mut head)?;
    if is_stop(&head[..n]) {
        shared.stop.store(true, Ordering::SeqCst);
        return Ok(());
    }
    let now = shared.clock.instant();
    if lock(&shared.breaker).is_open(now) {
        // Fast failure: the request errors at once and the caller goes on without the store.
        return Ok(());
    }
    let upstream = match connect(&shared.upstream, limits.connect) {
        Ok(upstream) => upstream,
        Err(why) => {
            lock(&shared.breaker).trip(now, limits.cooldown);
            (shared.log)(&format!(
                "the store {} did not accept a connection within {} s ({why}): refusing connections for {} s",
                shared.upstream,
                limits.connect.as_secs(),
                limits.cooldown.as_secs()
            ));
            return Ok(());
        }
    };
    let watch = Mutex::new(Watch::new(shared.clock.instant()));
    let done = AtomicBool::new(false);
    for socket in [&client, &upstream] {
        socket.set_read_timeout(Some(TICK))?;
        socket.set_write_timeout(Some(limits.stall))?;
    }
    let (client2, upstream2) = (client.try_clone()?, upstream.try_clone()?);
    std::thread::scope(|s| {
        s.spawn(|| pump(client, upstream2, &watch, &done, shared, true));
        s.spawn(|| pump(upstream, client2, &watch, &done, shared, false));
    });
    Ok(())
}

fn hear(from: &mut TcpStream, buf: &mut [u8]) -> std::io::Result<usize> {
    #[cfg(test)]
    if tests::SIGNAL.take() {
        return Err(std::io::ErrorKind::Interrupted.into());
    }
    from.read(buf)
}

/// Copies `from` to `to` until either ends or the watch says to cut; then closes both sockets.
fn pump(
    mut from: TcpStream,
    mut to: TcpStream,
    watch: &Mutex<Watch>,
    done: &AtomicBool,
    shared: &Shared,
    from_client: bool,
) {
    let limits = shared.limits;
    let mut buf = [0u8; 16 * 1024];
    while !done.load(Ordering::SeqCst) {
        match hear(&mut from, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                {
                    let mut w = lock(watch);
                    if from_client {
                        w.client_bytes(shared.clock.instant());
                    } else {
                        w.upstream_bytes(shared.clock.instant());
                    }
                }
                if to.write_all(&buf[..n]).is_err() {
                    if from_client {
                        // The store did not take the request within a stall: it hangs.
                        lock(&shared.breaker).trip(shared.clock.instant(), limits.cooldown);
                    }
                    break;
                }
            }
            Err(e) if nothing_yet(&e) => {
                let now = shared.clock.instant();
                let verdict = lock(watch).verdict(now, limits.stall);
                match verdict {
                    Verdict::Continue => {}
                    Verdict::CutQuiet => {
                        // Only the first of the two pumps to see it says so.
                        if !done.swap(true, Ordering::SeqCst) {
                            (shared.log)(&format!(
                                "a connection to {} was quiet for {} s and is closed",
                                shared.upstream,
                                limits.stall.as_secs()
                            ));
                        }
                        break;
                    }
                    Verdict::CutUnanswered => {
                        if !done.swap(true, Ordering::SeqCst) {
                            lock(&shared.breaker).trip(now, limits.cooldown);
                            (shared.log)(&format!(
                                "the store {} did not answer within {} s: the request is cut, new connections are refused for {} s",
                                shared.upstream,
                                limits.stall.as_secs(),
                                limits.cooldown.as_secs()
                            ));
                        }
                        break;
                    }
                }
            }
            // conformance: dropped-error — the connection broke; closing the other side is how that end hears of it
            Err(_) => break,
        }
    }
    done.store(true, Ordering::SeqCst);
    for socket in [&from, &to] {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "it fails only for a socket that is closed already, which is the goal"
        )]
        let _ = socket.shutdown(Shutdown::Both);
    }
}

/// Whether a read ended without a word about the connection: its [`TICK`] is over, or a signal came.
fn nothing_yet(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
    matches!(e.kind(), WouldBlock | TimedOut | Interrupted)
}

/// A connection to `endpoint` (`host:port`) within `limit`, trying every address the name resolves to; else why the last one
/// failed.
fn connect(endpoint: &str, limit: Duration) -> std::io::Result<TcpStream> {
    let mut why = std::io::Error::other("the name has no address");
    for address in endpoint.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, limit) {
            Ok(stream) => return Ok(stream),
            Err(e) => why = e,
        }
    }
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::clock::ManualClock;

    thread_local! {
        /// A signal breaks off the next read of this thread.
        pub(super) static SIGNAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn quiet() -> Shared {
        Shared {
            upstream: String::new(),
            limits: Limits::default(),
            breaker: Mutex::new(Breaker::default()),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            log: Arc::new(|_| {}),
            clock: Arc::new(ManualClock::at_unix(0)),
        }
    }

    #[test]
    fn a_pump_goes_on_after_a_signal() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap();
        let pair = || {
            let near = TcpStream::connect(port.local_addr().unwrap()).unwrap();
            (near, port.accept().unwrap().0)
        };
        let ((mut client, from), (to, mut store)) = (pair(), pair());
        client.write_all(b"question").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let shared = quiet();
        let watch = Mutex::new(Watch::new(shared.clock.instant()));
        SIGNAL.set(true);
        pump(from, to, &watch, &AtomicBool::new(false), &shared, true);
        assert!(!SIGNAL.get(), "no signal came");
        let mut came = String::new();
        store
            .set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        store.read_to_string(&mut came).unwrap();
        assert_eq!(came, "question");
    }

    #[test]
    fn a_signal_does_not_cut_a_connection() {
        use std::io::ErrorKind::{ConnectionReset, Interrupted, TimedOut, WouldBlock};
        for kind in [WouldBlock, TimedOut, Interrupted] {
            assert!(nothing_yet(&kind.into()), "{kind:?}");
        }
        assert!(!nothing_yet(&ConnectionReset.into()));
    }

    #[test]
    fn a_port_that_only_fails_is_said_once_per_cause_and_the_guard_ends_at_the_idle_limit() {
        let clock = Arc::new(ManualClock::at_unix(0));
        let said = Arc::new(Mutex::new(Vec::new()));
        let limits = Limits {
            idle_exit: Duration::from_secs(100),
            ..Limits::default()
        };
        let shared = Arc::new(Shared {
            upstream: String::new(),
            limits,
            breaker: Mutex::new(Breaker::default()),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            log: {
                let said = said.clone();
                Arc::new(move |line: &str| lock(&said).push(line.to_string()))
            },
            clock: clock.clone(),
        });
        let mut looks = 0;
        accept_until_idle(&shared, || {
            looks += 1;
            assert!(looks < 10, "the guard goes on for ever");
            clock.advance(Duration::from_secs(30));
            Err(std::io::Error::other(if looks < 3 {
                "too many open files"
            } else {
                "out of memory"
            }))
        });
        assert_eq!(looks, 4, "30 s each: past 100 s");
        assert_eq!(
            *lock(&said),
            [
                "no connection can be taken (too many open files): the guard tries on",
                "no connection can be taken (out of memory): the guard tries on",
                "no connection for a long time: the guard ends"
            ]
        );
    }
}
