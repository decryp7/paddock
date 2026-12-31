//! The door of an endpoint that many clients come to: it lets them in one after another and checks each on a thread of its own, so a
//! client that connects and stays silent delays nobody. How many are inside and how many are checked at once has a limit; one more is
//! told `busy` at once. [`crate::link::LinkServer`] and a program with a server of its own use the same door.

use crate::endpoint::Stream;
use crate::error::{IpcError, RemoteError, codes};
use crate::handshake::{Authenticator, Connection, Host};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The pause after an accept that failed (no descriptor left, for example) before the next one, so a failing accept does not spin.
const ACCEPT_ERROR_PAUSE: Duration = Duration::from_millis(50);

/// How many a [`Door`] lets in.
#[derive(Debug, Clone, Copy)]
pub struct DoorLimits {
    /// Open connections plus checks at most.
    pub open: usize,
    /// Checks in progress at most.
    pub checks: usize,
}

/// One endpoint's door; see the module.
pub struct Door {
    host: Host,
    limits: DoorLimits,
    checks: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Door {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Door")
            .field("endpoint", &self.host.endpoint())
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// One check in progress; it ends when this is dropped, a panic included.
struct Check(Arc<AtomicUsize>);

impl Drop for Check {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Door {
    /// The door of `host`.
    pub fn new(host: Host, limits: DoorLimits) -> Door {
        Door {
            host,
            limits,
            checks: Arc::default(),
        }
    }

    /// Waits at most `slice` (OS time) for one client and hands it to a thread of its own, where it is checked within the host's
    /// handshake limit and `checked` gets the result. The client counts as a check until `checked` returns, so that it is in one of
    /// the two numbers all the time: put it among the open ones there.
    ///
    /// `open` says how many are open. `refused` hears, on this thread, of each client that never got to its check, and why.
    /// A stop doesn't wait for the checks: `checked` can run after it, and has to look.
    pub fn admit(
        &mut self,
        slice: Duration,
        open: impl FnOnce() -> usize,
        refused: impl Fn(IpcError),
        checked: impl FnOnce(Result<Connection, IpcError>) + Send + 'static,
    ) {
        let (stream, os_pid) = match self.host.accept_raw(slice) {
            Ok(accepted) => accepted,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return,
            Err(e) => {
                // Recorded before `turn_away` answers the client (Linux). On macOS the failed accept has already dropped the client
                // in the kernel, so the client can see its end before this line runs (CI run 9150).
                refused(IpcError::from(std::io::Error::new(e.kind(), e.to_string())));
                self.host.turn_away(&e);
                std::thread::sleep(ACCEPT_ERROR_PAUSE);
                return;
            }
        };
        let auth = self.host.authenticator();
        // The checks first: one that ends in between then counts twice, never not at all.
        let checks = self.checks.load(Ordering::SeqCst);
        if checks >= self.limits.checks || open() + checks >= self.limits.open {
            refused(IpcError::Remote(RemoteError::new(
                codes::BUSY,
                "too many connections",
            )));
            auth.refuse_busy(stream, "too many connections; try again");
            return;
        }
        self.checks.fetch_add(1, Ordering::SeqCst);
        let check = Check(self.checks.clone());
        let theirs = auth.clone();
        hand_over(
            &auth,
            stream,
            |work| {
                std::thread::Builder::new()
                    .name("paddock-ipc-handshake".into())
                    .spawn(work)
                    .map(drop)
            },
            move |stream| {
                let _until_the_end = check;
                checked(theirs.authenticate(stream, os_pid, None));
            },
            refused,
        );
    }
}

/// Runs `work` with `stream` on a thread from `spawn` and returns whether it started; when no thread can be started, the
/// failure goes to `record` and then the client is told `busy` with the cause instead of seeing its connection end (CI run 7763; a stopgap of ADR 0072 for I7).
fn hand_over(
    auth: &Authenticator,
    stream: Stream,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    work: impl FnOnce(Stream) + Send + 'static,
    record: impl FnOnce(IpcError),
) -> bool {
    // The stream waits in a slot the thread empties; a thread that never started leaves it there to be answered.
    let slot = Arc::new(Mutex::new(Some(stream)));
    let theirs = slot.clone();
    let started = spawn(Box::new(move || {
        let taken = lock(&theirs).take();
        if let Some(stream) = taken {
            work(stream);
        }
    }));
    let Err(e) = started else { return true };
    let why = format!("cannot start a handshake thread: {e}");
    // Recorded before the client is answered, so the server's record never trails what the client was told.
    record(IpcError::Spawn(why.clone()));
    let left = lock(&slot).take();
    if let Some(stream) = left {
        auth.refuse_busy(
            stream,
            &format!("the host cannot take a connection now ({why}); try again later"),
        );
    }
    false
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Listener;
    use crate::frame::{self, Frame, FrameLimit, ProtocolVersion};
    use std::sync::atomic::AtomicBool;

    /// A handshake thread that cannot start leaves the client told `busy` with the cause, not a connection that just ends.
    #[test]
    fn a_client_whose_handshake_thread_cannot_start_is_told_busy_with_the_cause() {
        let host = Host::listen(FrameLimit::default(), ProtocolVersion::UNVERSIONED).unwrap();
        let mut listener = Listener::bind().unwrap();
        let mut client = Stream::connect(listener.name(), paddock_testkit::HANG_GUARD).unwrap();
        client
            .set_read_timeout(Some(paddock_testkit::HANG_GUARD))
            .unwrap();
        let (stream, _) = listener.accept(paddock_testkit::HANG_GUARD).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        let recorded = Arc::new(Mutex::new(None));
        let rec = recorded.clone();
        let started = hand_over(
            &host.authenticator(),
            stream,
            |_| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "no thread left",
                ))
            },
            move |_| r.store(true, Ordering::SeqCst),
            move |e| *lock(&rec) = Some(e),
        );
        assert!(!started);
        let e = lock(&recorded).take();
        assert!(
            matches!(&e, Some(IpcError::Spawn(m)) if m.contains("no thread left")),
            "{e:?}"
        );
        assert!(!ran.load(Ordering::SeqCst));
        let told = frame::read_frame(&mut client, FrameLimit::default());
        assert!(
            matches!(&told, Ok(Frame::Fail { id: 0, error }) if error.is(codes::BUSY) && error.message.contains("no thread left")),
            "{told:?}"
        );
    }

    /// A thread that starts gets the stream.
    #[test]
    fn a_started_handshake_thread_gets_the_stream() {
        let host = Host::listen(FrameLimit::default(), ProtocolVersion::UNVERSIONED).unwrap();
        let mut listener = Listener::bind().unwrap();
        let _client = Stream::connect(listener.name(), paddock_testkit::HANG_GUARD).unwrap();
        let (stream, _) = listener.accept(paddock_testkit::HANG_GUARD).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        let started = hand_over(
            &host.authenticator(),
            stream,
            |work| {
                work();
                Ok(())
            },
            move |_| r.store(true, Ordering::SeqCst),
            |e| panic!("nothing to record: {e:?}"),
        );
        assert!(started);
        assert!(ran.load(Ordering::SeqCst));
    }
}
