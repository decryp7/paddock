//! Unix: a socket in a fresh 0700 directory.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::token::random_hex;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Unix socket paths are limited to about 104 bytes.
const MAX_SOCKET_PATH: usize = 100;

pub(super) struct Listener {
    listener: UnixListener,
    name: String,
    /// What to remove on drop: the private directory, or just the socket file of a fixed endpoint.
    cleanup: Cleanup,
    /// A file descriptor held in reserve: when the process has none left, it is given up for one accept, so a waiting
    /// client can be told why it is turned away ([`Listener::accept_on_spare`]) instead of waiting in the queue.
    spare: Option<std::fs::File>,
}

/// The reserve descriptor: any file that is always there to open.
fn spare() -> Option<std::fs::File> {
    // Without a reserve a client is turned away without a word when no descriptor is left.
    // conformance: dropped-error — every accept tries again to take one
    std::fs::File::open("/dev/null").ok()
}

/// Whether `e` says the process (EMFILE) or the system (ENFILE) has no file descriptor left.
pub(super) fn out_of_descriptors(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
}

enum Cleanup {
    Dir(PathBuf),
    File(PathBuf),
}

impl Listener {
    /// A fresh 0700 folder with one socket, under `base` (the app's runtime folder) when the path fits, else under the
    /// temporary folder.
    pub(super) fn bind(base: Option<&Path>) -> io::Result<Listener> {
        let mut last = io::Error::other("no place for a private socket");
        let bases = base
            .map(Path::to_path_buf)
            .into_iter()
            .chain([std::env::temp_dir(), PathBuf::from("/tmp")]);
        for base in bases {
            let dir = base.join(format!("paddock-{}", random_hex(8)?));
            let sock = dir.join("s.sock");
            if sock.as_os_str().len() > MAX_SOCKET_PATH {
                continue;
            }
            if let Err(e) = std::fs::create_dir_all(&base)
                .and_then(|()| std::fs::DirBuilder::new().mode(0o700).create(&dir))
            {
                last = e;
                continue;
            }
            // Defend against a permissive umask or an odd file system.
            let bound = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .and_then(|()| UnixListener::bind(&sock));
            match bound.and_then(|l| l.set_nonblocking(true).map(|()| l)) {
                Ok(listener) => {
                    return Ok(Listener {
                        listener,
                        name: sock.to_string_lossy().into_owned(),
                        cleanup: Cleanup::Dir(dir),
                        spare: spare(),
                    });
                }
                Err(e) => {
                    paddock_proc::cleanup::remove_dir_all_warn(&dir);
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// A socket at the fixed `path` with the file mode `access.mode` (a service's endpoint). The
    /// parent folder must exist. A stale socket file from a crashed run is replaced; anything else at the path is an error.
    pub(super) fn bind_fixed(path: &str, access: &super::Access) -> io::Result<Listener> {
        use std::os::unix::fs::FileTypeExt;
        if path.len() > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the socket path is too long",
            ));
        }
        match std::fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_socket() => std::fs::remove_file(path)?,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{path} exists and is not a socket"),
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(path)?;
        let ready = std::fs::set_permissions(path, std::fs::Permissions::from_mode(access.mode))
            .and_then(|_| listener.set_nonblocking(true));
        if let Err(e) = ready {
            paddock_proc::cleanup::remove_file_warn(std::path::Path::new(path));
            return Err(e);
        }
        Ok(Listener {
            listener,
            name: path.to_string(),
            cleanup: Cleanup::File(PathBuf::from(path)),
            spare: spare(),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Accepts one waiting client on the reserve descriptor, after an accept failed because none was left; `None` when no
    /// client waits (on macOS the failed accept has already dropped it) or the reserve is in use. The reserve is taken
    /// again by the next [`Listener::accept`] once the caller has closed the stream.
    ///
    /// Linux's accept takes a descriptor before it looks for a client, so it fails with EMFILE with nobody connecting: the
    /// reserve is given up only while a client is waiting (`poll` says the listener is readable), else the freed descriptor
    /// would go to whatever opens a file next and the reserve would be gone when a client comes.
    pub(super) fn accept_on_spare(&mut self) -> Option<Stream> {
        if self.spare.is_none() || !client_waiting(&self.listener) {
            return None;
        }
        drop(self.spare.take());
        // conformance: dropped-error — the client went away meanwhile; the failed accept before this one is reported by the caller
        let (s, _) = self.listener.accept().ok()?;
        // conformance: dropped-error — as above
        Stream::new(s).ok()
    }

    pub(super) fn accept(&mut self, timeout: Duration) -> io::Result<(Stream, Option<u32>)> {
        if self.spare.is_none() {
            self.spare = spare();
        }
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((s, _)) => {
                    let pid = peer_pid(&s);
                    return Stream::new(s).map(|s| (s, pid));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "nobody connected in time",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// Whether a client waits in `listener`'s queue now (a `poll` that does not wait).
fn client_waiting(listener: &UnixListener) -> bool {
    let mut p = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // conformance: dropped-error — the reserve stays closed, and the failed accept before this is reported by the caller
    matches!(sys_poll(&mut p, 0), Ok(n) if n > 0 && p.revents & libc::POLLIN != 0)
}

/// A system service's socket folder must belong to the account running this process and be closed to others.
pub(super) fn check_own_folder(socket: &str) -> Result<(), crate::trust::Untrusted> {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    #[allow(unsafe_code)]
    let me = unsafe { libc::geteuid() };
    super::unix_peer::check_folder_of(socket, me)
}

impl Drop for Listener {
    fn drop(&mut self) {
        match &self.cleanup {
            Cleanup::Dir(d) => {
                paddock_proc::cleanup::remove_dir_all_warn(d);
            }
            Cleanup::File(f) => {
                paddock_proc::cleanup::remove_file_warn(f);
            }
        }
    }
}

/// Connects to the socket at `path` and waits at most `limit`, all tries together.
///
/// A server takes clients one by one, and the kernel keeps the others in a queue. Linux lets a client wait while that queue is full, without
/// an end when the server stands still. macOS never lets it wait: a full queue is refused at once, with the same error as a socket that nobody
/// serves (`unp_connect` and `sonewconn` in XNU; listen(2)), so there is nothing to wait for that we could tell from a dead server.
fn connect_within(path: &str, limit: Duration) -> io::Result<UnixStream> {
    let begun = Instant::now();
    loop {
        match connect_once(path, {
            let _ = begun;
            if limit > Duration::from_secs(1) {
                Duration::from_millis(10)
            } else {
                limit
            }
        }) {
            // A signal broke the wait off: what is left of the limit still counts.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "the server took no new connection within {limit:?}: too many already wait for it"
                    ),
                ));
            }
            other => return other,
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn connect_once(path: &str, _: Duration) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

/// One `connect` that the kernel ends with `EAGAIN` after `limit`. It counts `SO_SNDTIMEO` for a Unix socket's whole wait
/// (`unix_stream_connect`; socket(7)). The standard library gives no socket to set that on before it connects.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn connect_once(path: &str, limit: Duration) -> io::Result<UnixStream> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: all zeros is a valid address of this kind.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // As the standard library does: a shortened path would be another server's.
    if path.len() > 1_000_000 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the socket path is empty, too long or has a zero byte",
        ));
    }
    for (to, from) in addr.sun_path.iter_mut().zip(path.bytes()) {
        *to = from as libc::c_char;
    }
    // Zero would mean "without an end" to the kernel.
    let limit = limit.max(Duration::from_micros(1));
    let wait = libc::timeval {
        tv_sec: libc::time_t::try_from(limit.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_usec: limit.subsec_micros() as libc::suseconds_t,
    };
    // SAFETY: no pointers. Closed for the programs that we start from the first moment on.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nobody else owns.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: `wait` is valid for reads of the size passed; the descriptor is open for the call.
    let set = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_SNDTIMEO,
            (&raw const wait).cast(),
            std::mem::size_of_val(&wait) as libc::socklen_t,
        )
    };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `addr` is valid for reads of the size passed, and a zero byte ends its path.
    let connected = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&raw const addr).cast(),
            std::mem::size_of_val(&addr) as libc::socklen_t,
        )
    };
    if connected < 0 {
        return Err(io::Error::last_os_error());
    }
    // The limit stays on the socket and does nothing there: each of our streams is non-blocking.
    Ok(UnixStream::from(socket))
}

/// One handle of a connection. The socket is non-blocking and every wait is a `poll`: a read or write never sleeps inside
/// the socket itself. On macOS a socket can be left SS_DRAINING for good when a copy of it is closed while another
/// process inspects that copy (a socket lister such as Dyno's own network page, lsof, Activity Monitor; a spawned child
/// closes the copies it holds at exec); from then on every read or write that would WAIT in the socket fails at once with
/// EBADF, while `poll` and non-blocking calls keep working (docs/lessons.md, 2026-10-31).
pub(super) struct Stream {
    s: UnixStream,
    read_timeout: Option<Duration>,
}

impl Stream {
    fn new(s: UnixStream) -> io::Result<Stream> {
        s.set_nonblocking(true)?;
        Ok(Stream {
            s,
            read_timeout: None,
        })
    }

    /// This side's socket, for the endings harness's probe (ADR 0122). Test only (rule 99).
    #[cfg(feature = "test-support")]
    pub(super) fn queue_handle(&self) -> crate::testing::endings::QueueHandle {
        crate::testing::endings::QueueHandle::Fd(self.s.as_raw_fd())
    }

    /// The user id of the process on the other end, from the kernel.
    pub(super) fn peer_uid(&self) -> Option<u32> {
        peer_uid(&self.s)
    }

    /// The facts the kernel holds about the other end.
    pub(super) fn raw_peer(&self) -> Result<crate::identity::RawPeer, crate::identity::PeerError> {
        super::unix_peer::raw_peer(&self.s)
    }

    /// Connects to a system endpoint served by root; see [`super::Stream::connect_system`].
    pub(super) fn connect_system(
        name: &str,
        timeout: Duration,
    ) -> Result<Stream, super::SystemConnectError> {
        Stream::connect_expecting(name, timeout, 0)
    }

    /// [`Stream::connect_system`] for a server that runs as `expected_uid`.
    fn connect_expecting(
        name: &str,
        timeout: Duration,
        expected_uid: u32,
    ) -> Result<Stream, super::SystemConnectError> {
        use super::SystemConnectError::{Connect, Untrusted};
        // No folder at all means nothing is listening (the service was never installed): that is not an untrusted server.
        let parent = Path::new(name)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let Err(e) = std::fs::symlink_metadata(parent)
            && e.kind() == io::ErrorKind::NotFound
        {
            return Err(Connect(e));
        }
        super::unix_peer::check_folder_of(name, expected_uid).map_err(Untrusted)?;
        let stream = Stream::connect(name, timeout).map_err(Connect)?;
        let uid = peer_uid(&stream.s).ok_or_else(|| {
            Untrusted(crate::trust::Untrusted::Unreadable {
                what: "the listener's uid",
                cause: io::Error::last_os_error().to_string(),
            })
        })?;
        crate::trust::check_server_account(uid, expected_uid).map_err(Untrusted)?;
        Ok(stream)
    }

    pub(super) fn connect(name: &str, timeout: Duration) -> io::Result<Stream> {
        connect_within(name, timeout).and_then(Stream::new)
    }

    pub(super) fn try_clone(&self) -> io::Result<Stream> {
        // The copy shares the open file, so it is non-blocking too.
        self.s.try_clone().map(|s| Stream {
            s,
            read_timeout: None,
        })
    }

    pub(super) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        Ok(())
    }

    pub(super) fn closer(&self) -> io::Result<Closer> {
        self.s.try_clone().map(Closer)
    }

    pub(super) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let deadline = self.read_timeout.map(|t| Instant::now() + t);
        loop {
            match self.s.read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    let left = match deadline {
                        Some(d) => match d.checked_duration_since(Instant::now()) {
                            Some(left) if !left.is_zero() => Some(left),
                            _ => {
                                return Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "nothing arrived in time",
                                ));
                            }
                        },
                        None => None,
                    };
                    wait(&self.s, libc::POLLIN, left)?;
                }
                other => return other,
            }
        }
    }

    pub(super) fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            match self.s.write(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    wait(&self.s, libc::POLLOUT, None)?;
                }
                other => return other,
            }
        }
    }
}

/// Waits until `s` is ready for `events` (or has hung up or failed), up to `timeout`.
///
/// `Ok` means "look again": ready, timed out or interrupted; the caller's next read or write and its deadline check decide.
/// A descriptor that is not open (POLLNVAL) or has failed or hung up (POLLERR, POLLHUP) is not an error here: the
/// caller's next read or write reports its own error. A failing `poll` itself (EINVAL, ENOMEM, ...) is returned, else a
/// caller whose reads and writes keep giving EAGAIN would spin on it.
fn wait(s: &UnixStream, events: libc::c_short, timeout: Option<Duration>) -> io::Result<()> {
    wait_with(s, events, timeout, sys_poll)
}

/// The real `poll(2)` on one descriptor: the number of ready descriptors, or the OS error.
#[allow(unsafe_code)]
fn sys_poll(p: &mut libc::pollfd, ms: libc::c_int) -> io::Result<libc::c_int> {
    // SAFETY: one valid pollfd for the duration of the call.
    let rc = unsafe { libc::poll(p, 1, ms) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

/// [`wait`] with the poll call passed in (a test injects a failing one).
fn wait_with(
    s: &UnixStream,
    events: libc::c_short,
    timeout: Option<Duration>,
    poll: impl FnOnce(&mut libc::pollfd, libc::c_int) -> io::Result<libc::c_int>,
) -> io::Result<()> {
    let ms = timeout.map_or(-1, |t| {
        libc::c_int::try_from(t.as_millis().max(1)).unwrap_or(libc::c_int::MAX)
    });
    let mut p = libc::pollfd {
        fd: s.as_raw_fd(),
        events,
        revents: 0,
    };
    match poll(&mut p, ms) {
        Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
        _ => Ok(()),
    }
}

pub(super) struct Closer(UnixStream);

impl Closer {
    pub(super) fn close(&self) {
        paddock_proc::cleanup::logged("shutting the socket down", self.0.shutdown(Shutdown::Both));
    }

    /// The facts the kernel holds about the other end.
    pub(super) fn raw_peer(&self) -> Result<crate::identity::RawPeer, crate::identity::PeerError> {
        super::unix_peer::raw_peer(&self.0)
    }
}

/// The connected peer's process id, from the kernel.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn peer_pid(s: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes passed; the fd is open for the call.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (rc == 0).then(|| u32::try_from(cred.pid).ok()).flatten()
}

/// The connected peer's process id, from the kernel.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn peer_pid(s: &UnixStream) -> Option<u32> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `pid` and `len` are valid for writes of the sizes passed; the fd is open for the call.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    (rc == 0).then(|| u32::try_from(pid).ok()).flatten()
}

/// Other Unixes: unknown (the token still authenticates the peer).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_pid(_: &UnixStream) -> Option<u32> {
    None
}

/// The connected peer's user id, from the kernel.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes passed; the fd is open for the call.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(cred.uid)
}

/// The connected peer's user id, from the kernel (`getpeereid`).
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
    // SAFETY: `uid` and `gid` are valid for writes; the fd is open for the call.
    let rc = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

/// Other Unixes: unknown (a caller that needs the user refuses the connection).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_uid(_: &UnixStream) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    /// A server that takes nobody, with a full queue, and the clients that wait in it. Filled without the code under test.
    #[allow(unsafe_code)]
    fn full() -> (Listener, Vec<UnixStream>) {
        let listener = Listener::bind(None).unwrap();
        // SAFETY: the descriptor belongs to `listener`, which lives on; a second `listen` only changes the length of the queue.
        let set = unsafe { libc::listen(listener.listener.as_raw_fd(), QUEUE) };
        assert_eq!(set, 0, "{}", io::Error::last_os_error());
        // Linux takes one client more than the number says, and the next one would wait here.
        #[cfg(target_os = "linux")]
        let clients = (0..=QUEUE)
            .map(|_| UnixStream::connect(&listener.name).unwrap())
            .collect();
        #[cfg(not(target_os = "linux"))]
        let clients = {
            let clients: Vec<_> = std::iter::from_fn(|| UnixStream::connect(&listener.name).ok())
                .take(32)
                .collect();
            assert!(
                clients.len() < 32,
                "the queue took {} clients",
                clients.len()
            );
            clients
        };
        (listener, clients)
    }

    const QUEUE: libc::c_int = 2;

    /// Connects on a thread of its own. What comes of it, and the thread, which a signal can reach.
    fn connecting(
        name: &str,
        limit: Duration,
    ) -> (
        std::sync::mpsc::Receiver<io::Result<Stream>>,
        std::thread::JoinHandle<()>,
    ) {
        let (done, end) = std::sync::mpsc::channel();
        let name = name.to_owned();
        let thread = std::thread::spawn(move || drop(done.send(Stream::connect(&name, limit))));
        (end, thread)
    }

    /// The server takes nobody, so without a limit this never ends: then the guard below turns it red.
    #[test]
    fn a_connect_to_a_server_with_a_full_queue_ends_with_its_limit() {
        let (listener, _clients) = full();
        // conformance: expiry-under-test — nobody is accepted: the connect has to end by itself
        let (end, _) = connecting(&listener.name, Duration::from_millis(50));
        let e = end
            .recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the connect still waits, far beyond its limit")
            .err()
            .expect("nobody was accepted");
        #[cfg(target_os = "linux")]
        {
            assert_eq!(e.kind(), io::ErrorKind::TimedOut, "{e:?}");
            assert!(
                e.to_string().contains("no new connection within 50ms"),
                "{e}"
            );
        }
        // Refused at once: the system doesn't let a client wait.
        #[cfg(target_os = "macos")]
        assert_eq!(e.kind(), io::ErrorKind::ConnectionRefused, "{e:?}");
    }

    /// The limit counts for the whole wait: signals that come all the time break each try off, and if each began the limit anew, it would
    /// never end.
    #[cfg(target_os = "linux")]
    #[test]
    #[allow(unsafe_code)]
    fn signals_dont_make_the_wait_of_a_connect_longer() {
        use std::os::unix::thread::JoinHandleExt;
        extern "C" fn nothing(_: libc::c_int) {}
        // SAFETY: a handler that does nothing, for a signal that nothing else here uses. Without SA_RESTART, so the connect sees it.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = nothing as *const () as libc::sighandler_t;
            assert_eq!(
                libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut()),
                0
            );
        }
        let (listener, _clients) = full();
        // conformance: expiry-under-test — nobody is accepted: the connect has to end by itself
        let (end, thread) = connecting(&listener.name, Duration::from_millis(300));
        let mut ended = None;
        assert!(
            paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                // SAFETY: the thread is not joined yet, so its handle is valid, also when it has ended.
                unsafe { libc::pthread_kill(thread.as_pthread_t(), libc::SIGUSR1) };
                ended = end.try_recv().ok();
                ended.is_some()
            }),
            "the connect still waits: each signal began its limit anew"
        );
        let e = ended.unwrap().err().expect("nobody was accepted");
        assert_eq!(e.kind(), io::ErrorKind::TimedOut, "{e:?}");
        thread.join().unwrap();
    }

    /// A full queue is no refusal on Linux: who waits gets in as soon as the server takes the others.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_connect_that_waits_gets_in_when_the_server_goes_on() {
        let (mut listener, clients) = full();
        let (end, thread) = connecting(&listener.name, paddock_testkit::HANG_GUARD);
        // conformance: expiry-under-test — it waits; a connect that is refused instead says so in this moment
        let early = end.recv_timeout(Duration::from_millis(50));
        assert!(
            early.is_err(),
            "it didn't wait: {:?}",
            early.map(|e| e.err())
        );
        for _ in 0..=clients.len() {
            listener.accept(paddock_testkit::HANG_GUARD).unwrap();
        }
        assert!(
            end.recv_timeout(paddock_testkit::HANG_GUARD)
                .unwrap()
                .is_ok()
        );
        thread.join().unwrap();
    }

    /// A path that would be cut names another server, so it is refused before anything is asked.
    #[test]
    fn a_path_that_no_socket_can_have_is_refused() {
        for path in [String::new(), "/tmp/a\0b".into(), "/".repeat(200)] {
            let e = Stream::connect(&path, paddock_testkit::HANG_GUARD)
                .err()
                .expect("no such server");
            #[cfg(target_os = "linux")]
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{path:?}: {e:?}");
            drop(e);
        }
    }

    /// The client's checks of a system server, with this account standing in for root (a test cannot be root).
    #[test]
    fn a_server_run_by_the_expected_account_in_its_closed_folder_is_trusted() {
        use std::os::unix::fs::PermissionsExt;
        #[allow(unsafe_code)]
        let me = unsafe { libc::geteuid() };
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let name = dir.path().join("s.sock").to_string_lossy().into_owned();
        let mut listener =
            Listener::bind_fixed(&name, &crate::endpoint::Access::system_for_all_users()).unwrap();
        let ok = Stream::connect_expecting(&name, paddock_testkit::HANG_GUARD, me).unwrap();
        drop(ok);
        assert!(listener.accept(paddock_testkit::HANG_GUARD).is_ok());
        // The same server, expected to be another account: refused after the folder check, naming the owner.
        let e = Stream::connect_expecting(&name, paddock_testkit::HANG_GUARD, me.wrapping_add(1))
            .err()
            .unwrap();
        assert!(
            matches!(e, crate::endpoint::SystemConnectError::Untrusted(crate::trust::Untrusted::FolderOwner { uid }) if uid == me)
        );
        // Nobody listening: a connect error, not a trust error.
        drop(listener);
        let e = Stream::connect_expecting(&name, Duration::from_secs(1), me)
            .err()
            .unwrap();
        assert!(matches!(e, crate::endpoint::SystemConnectError::Connect(_)));
    }

    /// macOS: whether the socket behind `fd` is marked SS_DRAINING (0x4000 in `so_state`, read through
    /// `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)`; `soi_state` sits at byte 192 of the 792-byte `socket_fdinfo`).
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn draining(fd: std::os::fd::RawFd) -> bool {
        let mut info = [0u8; 792];
        // SAFETY: the buffer is valid for writes of the size passed; PROC_PIDFDSOCKETINFO is 3.
        let n =
            unsafe { libc::proc_pidfdinfo(libc::getpid(), fd, 3, info.as_mut_ptr().cast(), 792) };
        n > 0 && i16::from_ne_bytes([info[192], info[193]]) & 0x4000 != 0
    }

    /// Puts the socket behind `s` into the state an inspected close leaves it in (2026-10-31, docs/lessons.md): a copy
    /// of the descriptor is replaced while a thread is inside a read on that copy, so XNU drains it and marks the SOCKET
    /// (shared by every descriptor of it) SS_DRAINING for good. Call it while `s` is still blocking (the reader must
    /// wait inside the socket). The copy's slot is replaced by /dev/null with `dup2`, never closed, so a late reader
    /// gets end of file and can never read a number another thread has reused. Waits on the condition, bounded.
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn poison(s: &UnixStream) {
        let fd = s.as_raw_fd();
        let poisoned = (0..2000).any(|_| {
            // SAFETY: a copy of an open descriptor and a fresh /dev/null, each closed exactly once below.
            let (copy, null) = unsafe {
                (
                    libc::dup(fd),
                    libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY),
                )
            };
            assert!(copy >= 0 && null >= 0);
            let reader = std::thread::spawn(move || {
                let mut b = [0u8; 1];
                // SAFETY: reads into a valid one-byte buffer; the slot is replaced under it (that is the point).
                unsafe { libc::read(copy, b.as_mut_ptr().cast(), 1) }
            });
            std::thread::yield_now();
            // SAFETY: replaces our own copy's slot atomically, then closes the spare and (once the reader is done) the copy.
            unsafe {
                libc::dup2(null, copy);
                libc::close(null);
            }
            let _ = reader.join();
            // SAFETY: our own copy, no thread uses it any more.
            unsafe { libc::close(copy) };
            draining(fd)
        });
        assert!(poisoned, "could not put the socket into the draining state");
    }

    /// Regression (Dyno agent tests, 1 run in 20 under load): a socket another process inspected while one of its copies
    /// was closed (Dyno's own socket lister, lsof, Activity Monitor; a spawned child closes the copies it got at exec) is
    /// left SS_DRAINING, and from then on every read that has to WAIT fails at once with EBADF although the descriptor is
    /// open and healthy. A stream must keep working on such a socket: a read waits for data, a read timeout still times
    /// out, and a write into a full buffer waits for room.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_draining_socket_still_waits_for_data_times_out_and_writes() {
        let (a, b) = UnixStream::pair().unwrap();
        poison(&a);
        let (mut ours, mut theirs) = (Stream::new(a).unwrap(), Stream::new(b).unwrap());
        // Nothing comes: the read waits until its timeout (a draining socket fails at once with EBADF instead).
        // conformance: expiry-under-test — nothing comes: the read must time out (a draining socket fails at once instead)
        ours.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut buf = [0u8; 1];
        let err = ours.read(&mut buf).unwrap_err();
        assert!(
            matches!(
                err.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ),
            "{err:?}"
        );
        ours.set_read_timeout(None).unwrap();
        // Data that is there is read.
        theirs.write(b"x").unwrap();
        assert_eq!(ours.read(&mut buf).unwrap(), 1);
        // A write far larger than the socket buffer waits for room while the peer drains it.
        let drain = std::thread::spawn(move || {
            let mut sink = vec![0u8; 1 << 20];
            let mut got = 0;
            while got < 1 << 20 {
                got += theirs.read(&mut sink[got..]).unwrap();
            }
            got
        });
        let big = vec![7u8; 1 << 20];
        let mut sent = 0;
        while sent < big.len() {
            sent += ours
                .write(&big[sent..])
                .expect("a write on a draining socket waits for room");
        }
        assert_eq!(drain.join().unwrap(), 1 << 20);
    }

    /// A peer asks through its closer: what the system doesn't say is an error there too.
    #[test]
    fn a_closer_without_an_answer_from_the_system_gives_an_error() {
        let not_a_socket = UnixStream::from(std::os::fd::OwnedFd::from(
            std::fs::File::open("/dev/null").unwrap(),
        ));
        assert!(matches!(
            Closer(not_a_socket).raw_peer(),
            Err(crate::identity::PeerError::Unreadable { .. })
        ));
    }

    /// On every Unix: a timed read times out, a read with no timeout wakes when data arrives, a clone shares the
    /// non-blocking socket, and a closer wakes a waiting read with end of stream.
    #[test]
    fn reads_wait_on_poll_time_out_and_wake_on_data_or_close() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut ours, mut theirs) = (Stream::new(a).unwrap(), Stream::new(b).unwrap());
        // conformance: expiry-under-test — nothing comes: the read must end with TimedOut
        ours.set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let mut buf = [0u8; 4];
        assert_eq!(
            ours.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        ours.set_read_timeout(None).unwrap();
        let mut clone = ours.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 4];
            let n = clone.read(&mut b).unwrap();
            (n, b)
        });
        theirs.write(b"hi").unwrap();
        let (n, got) = t.join().unwrap();
        assert_eq!((n, &got[..n]), (2, &b"hi"[..]));
        let closer = ours.closer().unwrap();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 4];
            ours.read(&mut b)
        });
        closer.close();
        assert_eq!(t.join().unwrap().unwrap(), 0);
    }

    /// A failing `poll` (EINVAL, ENOMEM) is an error for the caller, not something to spin on; an interrupted one is not.
    #[test]
    fn a_failing_poll_is_returned_but_an_interrupted_one_is_not() {
        let (a, _b) = UnixStream::pair().unwrap();
        let fail =
            |_: &mut libc::pollfd, _: libc::c_int| Err(io::Error::from_raw_os_error(libc::EINVAL));
        let err = wait_with(&a, libc::POLLIN, None, fail).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EINVAL));
        let eintr =
            |_: &mut libc::pollfd, _: libc::c_int| Err(io::Error::from_raw_os_error(libc::EINTR));
        wait_with(&a, libc::POLLIN, None, eintr).unwrap();
        // A poll that reports a bad descriptor through revents (POLLNVAL) is Ok: the next read or write reports the error.
        let nval = |p: &mut libc::pollfd, _: libc::c_int| {
            p.revents = libc::POLLNVAL;
            Ok(1)
        };
        wait_with(&a, libc::POLLIN, None, nval).unwrap();
    }

    /// A closer's shutdown wakes a write that is blocked on a full buffer (the peer never reads) with an error.
    #[test]
    fn a_closer_wakes_a_write_blocked_on_a_full_buffer() {
        let (a, _never_reads) = UnixStream::pair().unwrap();
        let mut ours = Stream::new(a).unwrap();
        let closer = ours.closer().unwrap();
        let (full_tx, full_rx) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let chunk = [1u8; 4096];
            let mut signalled = false;
            loop {
                // Once a non-blocking write would block, the buffer is full: tell the test, then keep writing (it waits).
                if !signalled {
                    match ours.s.write(&chunk) {
                        Ok(_) => continue,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            signalled = true;
                            let _ = full_tx.send(());
                        }
                        Err(e) => return e,
                    }
                }
                if let Err(e) = ours.write(&chunk) {
                    return e;
                }
            }
        });
        full_rx.recv().unwrap();
        closer.close();
        let err = writer.join().unwrap();
        assert!(
            matches!(
                err.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::NotConnected
            ),
            "{err:?}"
        );
    }
}
