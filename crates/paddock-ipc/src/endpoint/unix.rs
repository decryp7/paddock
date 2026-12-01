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
    /// The held lock beside a fixed endpoint's socket (`<socket>.lock`): the one authority for "a live owner has this
    /// endpoint" (rule 53). Released after `Drop::drop` has unlinked the socket, so a successor never meets it half removed.
    _owner: Option<paddock_proc::InstanceLock>,
}

/// The reserve descriptor: any file that is always there to open.
fn spare() -> Option<std::fs::File> {
    std::fs::File::open("/dev/null").ok()
}

/// Whether `e` says the process (EMFILE) or the system (ENFILE) has no file descriptor left.
pub(super) fn out_of_descriptors(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
}

enum Cleanup {
    Dir(PathBuf),
    /// The socket file of a fixed endpoint and the identity (device, inode) it was bound with: it is unlinked only while it
    /// still is that file, never a successor's.
    File(PathBuf, Option<(u64, u64)>),
}

/// The device and inode of the file at `path` (not following a symlink).
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|m| (m.dev(), m.ino()))
}

/// How many times a refused connect is tried before the socket is taken for dead, and the pace between tries. On macOS a full
/// listen queue also answers `ECONNREFUSED` (XNU `unp_connect`: queue length at its limit), so a busy owner that holds no lock reads
/// as dead on one look; a queue that drains within the tries reads as alive. A queue that stays full for all the tries still reads
/// as dead: that owner (an older version without a lock) is only caught by the install order (the old service is stopped first).
const PROBES: u32 = 5;
const PROBE_TICK: Duration = Duration::from_millis(100);

/// One non-blocking connect to the socket at `path`: the connected descriptor, or what the OS answered.
#[allow(unsafe_code)]
fn connect_nonblocking(path: &str) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: plain libc calls; the descriptor is owned by the `OwnedFd` from the moment it exists (closed on every path), and
    // `addr` is zeroed, then its path is copied in with the length checked and a terminating NUL left.
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = std::os::fd::OwnedFd::from_raw_fd(fd);
        if libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let bytes = path.as_bytes();
        if bytes.len() >= addr.sun_path.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the socket path is too long",
            ));
        }
        for (d, b) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *b as libc::c_char;
        }
        let rc = libc::connect(
            fd.as_raw_fd(),
            (&raw const addr).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
        );
        if rc == 0 {
            Ok(fd)
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// Whether something listens on the socket at `path`: [`PROBES`] non-blocking connects, `between` run after each refused one (the
/// product waits [`PROBE_TICK`] there; a test counts the waits), so a stuck owner cannot hold us. Only a socket that is missing, or
/// refused on every try, says nobody does; any other answer (connected, would block, an error) counts as listening: the probe only
/// ever refuses.
fn answers(path: &str, between: &mut dyn FnMut(u32)) -> bool {
    answers_paced(path, PROBES, between)
}

/// [`answers`] with the number of tries given (a test drains a full queue in the wait).
fn answers_paced(path: &str, probes: u32, between: &mut dyn FnMut(u32)) -> bool {
    for attempt in 0..probes {
        match connect_nonblocking(path) {
            Ok(_) => return true,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return false,
            Err(e) if e.raw_os_error() == Some(libc::ECONNREFUSED) => {
                if attempt + 1 < probes {
                    between(attempt);
                }
            }
            Err(_) => return true,
        }
    }
    false
}

/// The product's look at an endpoint: [`answers`], really waiting [`PROBE_TICK`] after each refused try. The one entry the bind and
/// the elevated uninstall (`endpoint::endpoint_answers`) both use, so the number of tries and the pace are one definition.
pub(super) fn endpoint_answers(path: &str) -> bool {
    endpoint_answers_with(path, &mut std::thread::sleep)
}

/// [`endpoint_answers`] with the wait given (a test records what is asked of it and does not sleep).
fn endpoint_answers_with(path: &str, sleep: &mut dyn FnMut(Duration)) -> bool {
    answers(path, &mut |_| sleep(PROBE_TICK))
}

/// Takes the owner lock at `lock` (the shared claim of `paddock_proc`, the STRICT one: it never changes a folder): a held lock is
/// [`OwnerError::Held`], a file system that cannot lock fails closed, every refusal says what to do and names its guard. A loose folder
/// is refused, not repaired: the folder's mode is evidence a root service judges (what was planted in a loose folder is not trusted),
/// and a repair first would make that check pass on what it exists to catch.
pub(super) fn claim_owner(lock: &Path) -> Result<paddock_proc::InstanceLock, super::OwnerError> {
    owner_from(paddock_proc::InstanceLock::claim_private_strict(lock), lock)
}

/// What a claim means for an endpoint's owner: the lock, or the refusal that names why.
fn owner_from(
    claim: Result<paddock_proc::Claim, paddock_proc::InstanceError>,
    lock: &Path,
) -> Result<paddock_proc::InstanceLock, super::OwnerError> {
    match claim? {
        paddock_proc::Claim::Acquired(l) => Ok(l),
        paddock_proc::Claim::Held => Err(super::OwnerError::Held {
            lock: lock.to_path_buf(),
        }),
        paddock_proc::Claim::Unsupported => Err(super::OwnerError::Unsupported {
            lock: lock.to_path_buf(),
        }),
    }
}

/// What the connect probe refuses with: a live service answers on `path`. A payload of the `io::Error`, so [`untrusted_bind`] can
/// tell this guard from every other `AddrInUse`.
#[derive(Debug)]
struct Answering {
    path: String,
}

impl std::fmt::Display for Answering {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is already in use by a running service", self.path)
    }
}

impl std::error::Error for Answering {}

/// A bind error of a system endpoint as the caller sees it: the probe's refusal is its own [`Untrusted::AlreadyServed`].
pub(super) fn untrusted_bind(e: io::Error) -> crate::trust::Untrusted {
    match e.get_ref().and_then(|i| i.downcast_ref::<Answering>()) {
        Some(a) => crate::trust::Untrusted::AlreadyServed {
            path: a.path.clone(),
        },
        None => crate::trust::Untrusted::create_failed(e),
    }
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
                        _owner: None,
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
        Listener::bind_fixed_owned(path, access, None)
    }

    /// [`Listener::bind_fixed`] under the owner lock `owner` the caller already holds (a system service claims it before it
    /// writes anything), else under `<path>.lock`.
    pub(super) fn bind_fixed_owned(
        path: &str,
        access: &super::Access,
        owner: Option<paddock_proc::InstanceLock>,
    ) -> io::Result<Listener> {
        Listener::bind_fixed_owned_with(path, access, owner, &mut std::thread::sleep)
    }

    /// [`Listener::bind_fixed_owned`] with the wait of the connect probe given (a test records what the bind asks of it, so the
    /// number of looks is shown through the bind itself, never by the time it takes).
    fn bind_fixed_owned_with(
        path: &str,
        access: &super::Access,
        owner: Option<paddock_proc::InstanceLock>,
        sleep: &mut dyn FnMut(Duration),
    ) -> io::Result<Listener> {
        use std::os::unix::fs::FileTypeExt;
        if path.len() > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the socket path is too long",
            ));
        }
        // Held for the listener's life: only the holder may replace a socket file, so a live owner's endpoint is never taken.
        let owner = match owner {
            Some(held) => held,
            None => claim_owner(Path::new(&format!("{path}.lock")))?,
        };
        match std::fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_socket() => {
                // An owner that holds no lock (an older version) and still answers keeps its endpoint; the probe only ever
                // refuses, and a socket refused on every try is stale (see `PROBES`).
                if endpoint_answers_with(path, sleep) {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        Answering {
                            path: path.to_string(),
                        },
                    ));
                }
                std::fs::remove_file(path)?;
            }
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
            cleanup: Cleanup::File(PathBuf::from(path), identity(Path::new(path))),
            spare: spare(),
            _owner: Some(owner),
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
        let (s, _) = self.listener.accept().ok()?;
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
            Cleanup::File(f, owned) => {
                // Only what this server still owns: a displaced server must not remove its successor's socket.
                if owned.is_some() && identity(f) == *owned {
                    paddock_proc::cleanup::remove_file_warn(f);
                }
            }
        }
    }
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

    pub(super) fn connect(name: &str, _timeout: Duration) -> io::Result<Stream> {
        // A Unix listener is never busy: the kernel queues the connection until `accept`.
        UnixStream::connect(name).and_then(Stream::new)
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

    /// Each answer of a claim is its own `OwnerError`: a file system that cannot lock must not read as "held" or as success (the
    /// service would run unguarded), and a refusal of a check keeps the check's own guard. A file system that cannot lock is not
    /// available to a test, so the answers are given.
    #[test]
    fn each_answer_of_a_claim_is_its_own_owner_error() {
        use crate::endpoint::OwnerError;
        let lock = Path::new("an-invented-lock");
        assert!(matches!(
            owner_from(Ok(paddock_proc::Claim::Unsupported), lock),
            Err(OwnerError::Unsupported { .. })
        ));
        assert!(matches!(
            owner_from(Ok(paddock_proc::Claim::Held), lock),
            Err(OwnerError::Held { .. })
        ));
        let refused = paddock_proc::InstanceError {
            path: lock.to_path_buf(),
            source: io::Error::other("x"),
            guard: paddock_proc::Guard::FolderOwner,
        };
        assert!(
            matches!(owner_from(Err(refused), lock), Err(OwnerError::Refused(r)) if r.guard == paddock_proc::Guard::FolderOwner)
        );
    }

    /// The probe looks FIVE times at a refused socket (a busy owner on macOS answers `ECONNREFUSED` while its queue is full), so a busy
    /// owner is not taken for dead on one look. It runs the product's own entry, `answers`, and counts the waits it makes: four waits
    /// between five looks. The count is a literal on purpose: a test that compared with `PROBES` would pass for any value of it.
    #[test]
    fn the_probe_looks_five_times_at_a_refused_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        drop(UnixListener::bind(&path).unwrap()); // the file stays, nobody listens: ECONNREFUSED
        let mut waits = 0;
        assert!(!answers(&path, &mut |_| waits += 1));
        assert_eq!(waits, 4, "the probe did not look five times");
    }

    /// The product's entry (the one the bind and the uninstall call) looks five times and asks for four waits of 100 ms, a literal on
    /// purpose; a missing socket is dead at once, a listener alive at once, with no wait.
    #[test]
    fn the_products_entry_looks_five_times_with_four_waits_of_a_tick() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        let mut asked = Vec::new();
        assert!(
            !endpoint_answers_with(&path, &mut |d| asked.push(d)),
            "a missing socket answered"
        );
        assert!(asked.is_empty());
        let listener = UnixListener::bind(&path).unwrap();
        assert!(endpoint_answers_with(&path, &mut |d| asked.push(d)));
        assert!(asked.is_empty());
        drop(listener); // the file stays, nobody listens: refused on every look
        assert!(!endpoint_answers_with(&path, &mut |d| asked.push(d)));
        assert_eq!(
            asked,
            vec![Duration::from_millis(100); 4],
            "the product's pace is not four ticks of 100 ms"
        );
    }

    /// The same count through the BIND (the product's call site of the probe): a socket file nobody listens on is looked at five times,
    /// with four waits of a tick, and replaced; one a listener answers on is looked at once and keeps its owner.
    #[test]
    fn the_bind_looks_five_times_at_a_dead_socket_and_once_at_a_live_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        drop(UnixListener::bind(&path).unwrap());
        let mut asked = Vec::new();
        let access = super::super::Access::owner_only();
        let bound = Listener::bind_fixed_owned_with(&path, &access, None, &mut |d| asked.push(d))
            .expect("a dead socket was not replaced");
        assert_eq!(
            asked,
            vec![Duration::from_millis(100); 4],
            "the bind did not look five times, a tick apart"
        );
        drop(bound);
        let _ = std::fs::remove_file(&path);
        let live = UnixListener::bind(&path).unwrap();
        let mut again = Vec::new();
        let refused = Listener::bind_fixed_owned_with(&path, &access, None, &mut |d| again.push(d))
            .err()
            .expect("a live socket was replaced");
        assert_eq!(refused.kind(), io::ErrorKind::AddrInUse);
        assert!(again.is_empty(), "a live socket was looked at again");
        drop(live);
    }

    /// An error that is neither "missing" nor "refused" reads as a live owner, at once: the probe only ever refuses. A missing socket
    /// is dead at once. (A path below a file gives `ENOTDIR` on every Unix.)
    #[test]
    fn any_other_connect_error_reads_as_a_live_owner_and_a_missing_socket_as_dead() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain");
        std::fs::write(&file, b"x").unwrap();
        let mut waits = 0;
        assert!(answers(&file.join("s.sock").to_string_lossy(), &mut |_| {
            waits += 1
        }));
        assert_eq!(
            waits, 0,
            "an error that is not a refusal was looked at again"
        );
        assert!(!answers(
            &dir.path().join("none.sock").to_string_lossy(),
            &mut |_| waits += 1
        ));
        assert_eq!(waits, 0);
    }

    /// The probe's socket is non-blocking: a connect to an owner whose queue is full must come back, never hang the start (Linux
    /// blocks a full queue on a blocking socket). Read from the descriptor the connect returns, so it holds on every OS.
    #[test]
    #[allow(unsafe_code)]
    fn the_probe_connects_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        let _listener = UnixListener::bind(&path).unwrap();
        let fd = connect_nonblocking(&path).unwrap();
        // SAFETY: `fd` is an open descriptor owned by this test; F_GETFL only reads its flags.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        assert!(
            flags >= 0 && flags & libc::O_NONBLOCK != 0,
            "the probe's socket is blocking"
        );
    }

    /// A busy owner with a full listen queue: macOS answers `ECONNREFUSED` for it (XNU `unp_connect`), Linux would block, so the
    /// probe looks again; a queue that drains within the tries reads as alive, one that never does reads as dead (the hole the
    /// install order closes, `PROBES`).
    #[test]
    fn a_full_listen_queue_that_drains_reads_as_a_live_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        // Fill the queue with connections nobody accepts, until the OS turns one away.
        let mut queued = Vec::new();
        let refused = loop {
            match connect_nonblocking(&path) {
                Ok(fd) => queued.push(fd),
                Err(e) => break e,
            }
            assert!(queued.len() < 100_000, "the queue never filled");
        };
        assert!(
            matches!(
                refused.raw_os_error(),
                Some(libc::ECONNREFUSED | libc::EAGAIN)
            ),
            "{refused}"
        );
        // Never drained: refused on every try reads as dead (when the OS says ECONNREFUSED; elsewhere as alive).
        let mut waits = 0;
        let never = answers_paced(&path, 3, &mut |_| waits += 1);
        assert_eq!(never, refused.raw_os_error() != Some(libc::ECONNREFUSED));
        // Drained between two tries (the owner accepts again): alive.
        let alive = answers_paced(&path, 3, &mut |_| while listener.accept().is_ok() {});
        assert!(alive, "a busy owner that drained its queue read as dead");
    }

    /// The same full queue as above, now in front of a real bind: a lock-less owner (an older version) whose listen queue is full.
    /// Where the OS makes a full queue block the connect (Linux) the owner reads alive and `bind_fixed` refuses, by the probe, and
    /// the owner's socket stays the same file. Where it answers `ECONNREFUSED` (macOS, XNU `unp_connect`) the owner reads dead and
    /// `bind_fixed` replaces the socket: the documented hole that only the install order closes, asserted here so a change in
    /// either direction shows. The owner holds no lock and nothing here is root's, so it runs everywhere.
    #[test]
    fn bind_fixed_against_a_lock_less_owner_with_a_full_queue_is_decided_by_the_probe() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock").to_string_lossy().into_owned();
        let owner = UnixListener::bind(&path).unwrap();
        owner.set_nonblocking(true).unwrap();
        let mut queued = Vec::new();
        let refused = loop {
            match connect_nonblocking(&path) {
                Ok(fd) => queued.push(fd),
                Err(e) => break e,
            }
            assert!(queued.len() < 100_000, "the queue never filled");
        };
        // Why the fill stopped (as the sibling test asserts): a full queue answers ECONNREFUSED (macOS) or EAGAIN (Linux); EMFILE
        // (a low `ulimit -n`: every queued client costs a descriptor) would send the probe down the wrong branch with a wrong cause.
        assert!(
            matches!(
                refused.raw_os_error(),
                Some(libc::ECONNREFUSED | libc::EAGAIN)
            ),
            "the fill stopped for another reason than a full queue: {refused}"
        );
        let inode = std::fs::symlink_metadata(&path).unwrap().ino();
        let got = Listener::bind_fixed(&path, &crate::endpoint::Access::owner_only());
        if refused.raw_os_error() == Some(libc::ECONNREFUSED) {
            assert!(
                got.is_ok(),
                "the documented hole closed or moved: a refused full queue now reads alive"
            );
            assert_ne!(
                std::fs::symlink_metadata(&path).unwrap().ino(),
                inode,
                "the socket was not replaced"
            );
        } else {
            let e = got
                .err()
                .expect("a lock-less owner with a full queue lost its socket");
            assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
            assert!(
                e.get_ref().is_some_and(|i| i.is::<Answering>()),
                "refused, but not by the probe: {e}"
            );
            assert_eq!(
                std::fs::symlink_metadata(&path).unwrap().ino(),
                inode,
                "the owner's socket was replaced"
            );
        }
        drop((owner, queued));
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
        let ok = Stream::connect_expecting(&name, Duration::from_secs(5), me).unwrap();
        drop(ok);
        assert!(listener.accept(Duration::from_secs(5)).is_ok());
        // The same server, expected to be another account: refused after the folder check, naming the owner.
        let e = Stream::connect_expecting(&name, Duration::from_secs(5), me.wrapping_add(1))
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

    /// On every Unix: a timed read times out, a read with no timeout wakes when data arrives, a clone shares the
    /// non-blocking socket, and a closer wakes a waiting read with end of stream.
    #[test]
    fn reads_wait_on_poll_time_out_and_wake_on_data_or_close() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut ours, mut theirs) = (Stream::new(a).unwrap(), Stream::new(b).unwrap());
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
