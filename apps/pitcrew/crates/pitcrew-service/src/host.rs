//! Running the service: the supervisor on its own thread and the IPC server on a small async runtime. Used by
//! `run` (console, macOS launch agent) and by the Windows service entry point.

use crate::error::{Error, Guard};
use crate::ipc;
use crate::supervisor::{os_env, Msg, Supervisor};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;

/// A running service.
pub struct Host {
    tx: Sender<Msg>,
    supervisor: Option<JoinHandle<()>>,
    runtime: Option<tokio::runtime::Runtime>,
    /// The folder locks of this service, held until it stops (rule 53): the one authority for "a service runs here".
    _locks: Vec<paddock_proc::InstanceLock>,
}

/// The lock file of a service folder.
#[cfg(unix)]
const LOCK_FILE: &str = "service.lock";

/// Makes `folder` (and the parents it needs) private: mode 0700 whatever the umask says (a umask of 0002 would make a plain
/// `create_dir_all` give 0775), and returns its resolved path. A folder that exists is left as it is; the claim tightens a loose
/// one of ours.
#[cfg(unix)]
fn make_private(folder: &std::path::Path) -> Result<PathBuf, Error> {
    use std::os::unix::fs::DirBuilderExt;
    let io = |source| Error::Io {
        path: folder.display().to_string(),
        source,
    };
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(io)?;
    // The per-user service resolves a folder first (a data folder moved to another disk and linked is an ordinary setup), and
    // compares the resolved paths, never the text: `Pitcrew` and `pitcrew`, a link and its target, are one folder.
    std::fs::canonicalize(folder).map_err(io)
}

/// The longest Unix socket path, in bytes, with the terminating NUL left out (`sun_path` is 104 bytes on macOS and the BSDs, 108 on
/// Linux; man 7 unix and the XNU `sockaddr_un`).
#[cfg(unix)]
const SOCKET_PATH_MAX: usize = if cfg!(any(target_os = "linux", target_os = "android")) {
    107
} else {
    103
};

/// Whether a socket in `folder` has a path a Unix socket can take.
#[cfg(unix)]
fn socket_fits(folder: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    folder.join(crate::ipc::SOCKET_FILE).as_os_str().as_bytes().len() <= SOCKET_PATH_MAX
}

/// The folder the socket is bound in. The RESOLVED folder the lock is in, always, unless its socket path is too long for a Unix
/// socket (a data folder moved to another disk and linked, with a long real path; the app connects through the short given path):
/// then the given path, but only when it names the very folder that was locked (same device and inode, read now, just before the
/// bind), and refused with [`Guard::SocketFolderMoved`] when it does not (a link retargeted after the claim). A path that is too long
/// either way is returned resolved, and the bind says so.
#[cfg(unix)]
fn socket_bind_dir(given: &std::path::Path, resolved: &std::path::Path) -> Result<PathBuf, Error> {
    use std::os::unix::fs::MetadataExt;
    if socket_fits(resolved) || !socket_fits(given) {
        return Ok(resolved.to_path_buf());
    }
    let id = |folder: &std::path::Path| std::fs::metadata(folder).map(|m| (m.dev(), m.ino()));
    match (id(given), id(resolved)) {
        (Ok(a), Ok(b)) if a == b => Ok(given.to_path_buf()),
        _ => Err(Error::Refused {
            guard: Guard::SocketFolderMoved,
            reason: format!(
                "{} is not the folder that was locked ({}) any more: a link was changed while the service started; start it again",
                given.display(),
                resolved.display()
            ),
        }),
    }
}

/// What a claim of the lock in `folder` means for the start: the lock itself, or the refusal with its own guard. `held` is the guard of
/// the folder this is (the data folder's lock or the socket folder's).
#[cfg(unix)]
fn judge_claim(
    claim: Result<paddock_proc::Claim, paddock_proc::InstanceError>,
    folder: &std::path::Path,
    held: Guard,
) -> Result<paddock_proc::InstanceLock, Error> {
    let refuse = |guard, reason| Error::Refused { guard, reason };
    match claim {
        Ok(paddock_proc::Claim::Acquired(l)) => Ok(l),
        Ok(paddock_proc::Claim::Held) => Err(refuse(
            held,
            format!(
                "{} is already in use: another Pitcrew service runs on this folder; stop it first",
                folder.display()
            ),
        )),
        Ok(paddock_proc::Claim::Unsupported) => Err(refuse(
            Guard::LockUnsupported,
            format!(
                "{} cannot be locked on this file system, so a second service could not be refused; use a local folder",
                folder.display()
            ),
        )),
        Err(e) => Err(refuse(Guard::Folder(e.guard), e.to_string())),
    }
}

/// The folders a start claimed and the locks on them. The RESOLVED paths are what the start binds, supervises and writes in, so the
/// lock and the socket and state can never be in different folders when a link is retargeted between the claim and the use (review
/// 3, finding 6): `start_claimed` takes this and no other path.
struct Claimed {
    /// The data folder, resolved (Unix; as given on Windows, where the pipe name is hashed from the text).
    data: PathBuf,
    /// The socket folder, resolved (Unix; as given on Windows).
    socket: PathBuf,
    /// The socket folder as it was given: bound through only when the resolved socket path is too long for a Unix socket (review 4,
    /// finding N2), and then only after [`socket_bind_dir`] compared it with the locked folder.
    socket_given: PathBuf,
    /// The folder locks, held until the service stops (rule 53): the one authority for "a service runs here".
    locks: Vec<paddock_proc::InstanceLock>,
}

/// The folder locks of a service on `data_dir` and `socket_dir`, in this order (on Linux they come from different variables), each
/// the shared private claim of `paddock_proc` (a folder of this account that others cannot write, tightened when it is ours and
/// loose; `service.lock` created 0600 without following a link, taken on that descriptor, never removed while the service runs). A
/// second service on a folder is refused here, before anything starts: the supervisor adopts the live service's runners, and a
/// refused one would stop what it adopted. Each guard refuses with its own [`Guard`]: the data folder's lock, the socket folder's
/// lock, a lock that cannot be taken on this file system, and each check of the claim.
///
/// Windows takes no file lock: `LockFileEx` needs only read access, so any account that can read the folder could hold it and keep
/// a LocalSystem service from starting. The first instance of the pipe, made before the supervisor ([`ipc::bind`]), is the lock.
///
/// Limit (review 3, finding 7; recorded, not closed): a released Pitcrew that holds no lock, started with `XDG_RUNTIME_DIR`, and a new
/// one started without it (or the reverse) have different socket folders, and the new one's data lock is free, so the probe looks at
/// the wrong folder and the runners are adopted twice until the old service stops. Only while an old service runs beside a new one.
fn claim_folders(data_dir: &std::path::Path, socket_dir: &std::path::Path) -> Result<Claimed, Error> {
    #[cfg(unix)]
    {
        let (data, socket) = (make_private(data_dir)?, make_private(socket_dir)?);
        let mut locks = Vec::new();
        for (folder, held) in
            std::iter::once((&data, Guard::DataFolderLock)).chain((socket != data).then_some((&socket, Guard::SocketFolderLock)))
        {
            locks.push(judge_claim(
                paddock_proc::InstanceLock::claim_private(&folder.join(LOCK_FILE)),
                folder,
                held,
            )?);
        }
        Ok(Claimed {
            data,
            socket,
            socket_given: socket_dir.to_path_buf(),
            locks,
        })
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(data_dir).map_err(|source| Error::Io {
            path: data_dir.display().to_string(),
            source,
        })?;
        Ok(Claimed {
            data: data_dir.to_path_buf(),
            socket: socket_dir.to_path_buf(),
            socket_given: socket_dir.to_path_buf(),
            locks: Vec::new(),
        })
    }
}

/// Starts the supervisor thread. It takes the bound endpoint by reference (it uses nothing of it but the token that keeps the name
/// held), so the supervisor cannot be started before the endpoint exists: a [`ipc::Bound`] only comes from [`ipc::bind`], and a start
/// that is refused there ends before a runner is adopted (review 3, finding 9: this order is a type, not a test of a race).
fn spawn_supervisor(
    bound: &ipc::Bound,
    data_dir: PathBuf,
    tx: Sender<Msg>,
    rx: std::sync::mpsc::Receiver<Msg>,
) -> Result<JoinHandle<()>, Error> {
    let supervisor = Supervisor::new(os_env(data_dir), tx);
    spawn_holding(bound.hold(), move || supervisor.run(rx))
}

/// Runs `body` on a thread of its own that owns `hold` and drops it after `body` has returned or panicked: the endpoint's name is
/// held exactly as long as the supervisor runs (a job's drain included), whatever happens to the accept task, to `stop`'s caller or
/// to the [`Host`]; a stop ends the name last (pipe-owner design, WP-2).
fn spawn_holding(hold: ipc::Hold, body: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, Error> {
    std::thread::Builder::new()
        .name("supervisor".into())
        .spawn(move || {
            let _hold = hold;
            body();
        })
        .map_err(|e| Error::Os {
            what: "Starting the supervisor",
            reason: e.to_string(),
        })
}

impl Host {
    /// Starts supervising the runners configured in `data_dir` and serving the app. `on_fatal` is kept for the callers' sake and
    /// is never called by the IPC server any more: its accept loop notes a failing endpoint and tries again; a start the OS refuses
    /// (another service owns the pipe) is the `Err` of this call.
    pub fn start(data_dir: PathBuf, on_fatal: impl FnOnce(String) + Send + 'static) -> Result<Host, Error> {
        let socket_dir = data_dir.clone();
        Host::start_at(data_dir, socket_dir, on_fatal)
    }

    /// [`Host::start`] with the Unix socket in `socket_dir` (Linux: the user's runtime folder).
    pub fn start_at(data_dir: PathBuf, socket_dir: PathBuf, on_fatal: impl FnOnce(String) + Send + 'static) -> Result<Host, Error> {
        Host::start_gated(data_dir, socket_dir, ipc::Gate::default(), on_fatal)
    }

    /// [`Host::start`] whose IPC server holds each accepted connection at `gate` before it reads it (ADR 0122). Test only
    /// (rule 99): a shipped build has no gate.
    #[cfg(any(test, feature = "test-support"))]
    pub fn start_with_act_gate(
        data_dir: PathBuf,
        gate: ipc::ActGate,
        on_fatal: impl FnOnce(String) + Send + 'static,
    ) -> Result<Host, Error> {
        let socket_dir = data_dir.clone();
        Host::start_gated(data_dir, socket_dir, ipc::Gate(Some(gate)), on_fatal)
    }

    fn start_gated(
        data_dir: PathBuf,
        socket_dir: PathBuf,
        gate: ipc::Gate,
        on_fatal: impl FnOnce(String) + Send + 'static,
    ) -> Result<Host, Error> {
        // First, before anything runs: the supervisor adopts live runners (rule 53). Data folder, then socket folder, always in
        // this order (on Linux they come from different variables).
        Host::start_claimed(claim_folders(&data_dir, &socket_dir)?, gate, on_fatal)
    }

    /// The rest of a start, on the folders [`claim_folders`] claimed (their resolved paths, never the ones asked for).
    fn start_claimed(claimed: Claimed, gate: ipc::Gate, on_fatal: impl FnOnce(String) + Send + 'static) -> Result<Host, Error> {
        let Claimed {
            data,
            socket,
            socket_given,
            locks,
        } = claimed;
        #[cfg(unix)]
        let socket = socket_bind_dir(&socket_given, &socket)?;
        #[cfg(not(unix))]
        let _ = socket_given;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("pitcrew-ipc")
            .build()
            .map_err(|e| Error::Os {
                what: "Starting the IPC runtime",
                reason: e.to_string(),
            })?;
        // The endpoint is made before the supervisor starts: an endpoint that is in use (an older service without a lock, on
        // any OS) refuses the start here, before a runner is adopted, never by stopping runners afterwards.
        let bound = runtime.block_on(ipc::bind(&socket)).map_err(|e| match e {
            ipc::BindError::Probe(reason) => Error::Refused {
                guard: Guard::Probe,
                reason,
            },
            ipc::BindError::Pipe(reason) => Error::Refused {
                guard: Guard::Pipe,
                reason,
            },
            ipc::BindError::Io(reason) => Error::Os {
                what: "Opening the service endpoint",
                reason,
            },
        })?;
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = spawn_supervisor(&bound, data, tx.clone(), rx)?;
        let ipc_tx = tx.clone();
        // The accept loop has no error exit: it notes what fails and tries again, so `on_fatal` is never called by it. It stays in
        // the signature for the callers that report a start the OS refused.
        drop(on_fatal);
        runtime.spawn(async move { match ipc::run(bound, ipc_tx, gate).await {} });
        Ok(Host {
            tx,
            supervisor: Some(handle),
            runtime: Some(runtime),
            _locks: locks,
        })
    }

    /// Sends a message to the supervisor (e.g. a log-on change).
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    /// Whether the supervisor has stopped by itself (fatal IPC error).
    pub fn finished(&self) -> bool {
        self.supervisor.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops supervising (runners are asked to stop; running jobs finish) and waits for it.
    pub fn stop(mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        if let Some(h) = self.supervisor.take() {
            let _ = h.join();
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// `run`: supervise in the foreground until Ctrl+C / SIGTERM (launchd stops agents with SIGTERM).
pub fn run_foreground(data_dir: PathBuf) -> Result<(), Error> {
    let socket_dir = crate::paths::socket_dir().unwrap_or_else(|| data_dir.clone());
    let (fatal_tx, fatal_rx) = std::sync::mpsc::channel::<String>();
    let host = Host::start_at(data_dir, socket_dir, move |e| {
        let _ = fatal_tx.send(e);
    })?;
    let signals = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Os {
            what: "Waiting for a stop signal",
            reason: e.to_string(),
        })?;
    signals.block_on(async {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        #[cfg(unix)]
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        loop {
            #[cfg(unix)]
            let term_fut = async {
                match term.as_mut() {
                    Some(t) => {
                        t.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            };
            #[cfg(not(unix))]
            let term_fut = std::future::pending::<()>();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                _ = term_fut => break,
                _ = tick.tick() => if host.finished() { break },
            }
        }
    });
    let fatal = fatal_rx.try_recv().ok();
    host.stop();
    match fatal {
        Some(reason) => Err(Error::Os {
            what: "Serving the Pitcrew app",
            reason,
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// The guard that refused a start (panics when the start was not refused or was refused another way).
    fn guard_of(started: Result<Host, Error>) -> Guard {
        match started {
            Err(Error::Refused { guard, .. }) => guard,
            Err(other) => panic!("refused, but not by a guard: {other}"),
            Ok(host) => {
                host.stop();
                panic!("the start was not refused")
            }
        }
    }

    /// The guard that refuses a second service on a folder a first one runs on: the data folder's lock on Unix, the first pipe
    /// instance on Windows (which takes no file lock).
    const FIRST_GUARD: Guard = if cfg!(windows) { Guard::Pipe } else { Guard::DataFolderLock };

    /// A second service on a folder is refused before it builds a supervisor, so it adopts nothing and shuts nothing down; the
    /// first stays up and a stopped one frees the folder (rule 53). Refused by the DATA folder's lock (the pipe on Windows).
    #[test]
    fn a_second_host_on_a_live_folder_is_refused_by_the_first_guard_before_it_runs_anything() {
        let data = paddock_testkit::canonical_tempdir();
        let first = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let second = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        assert_eq!(guard_of(second), FIRST_GUARD);
        assert!(!fatal.load(Ordering::SeqCst), "the refused host started its server");
        assert!(!first.finished(), "the first host was stopped");
        first.stop();
        let again = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        again.stop();
    }

    /// Review 3, finding 6: a start uses the folders it LOCKED. A link that is retargeted between the claim and the use must not put the
    /// lock in one folder and the socket and state in another: the socket is made in the folder the lock is in.
    #[cfg(unix)]
    #[test]
    fn a_start_uses_the_folders_it_locked_when_a_link_is_retargeted_after_the_claim() {
        let (real, other, root) = (
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
        );
        let link = root.join("link");
        std::os::unix::fs::symlink(&*real, &link).unwrap();
        let claimed = claim_folders(&link, &link).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&*other, &link).unwrap();
        let host = Host::start_claimed(claimed, ipc::Gate::default(), |_| {}).unwrap();
        assert!(
            real.join(crate::ipc::SOCKET_FILE).exists(),
            "the socket is not in the folder that was locked"
        );
        assert!(
            !other.join(crate::ipc::SOCKET_FILE).exists(),
            "the socket was made through the retargeted link"
        );
        host.stop();
    }

    /// A real folder whose socket path is too long for a Unix socket, and a short link to it whose socket path fits (the precondition of
    /// both tests below, asserted: a test on paths that do not differ would pass for nothing). Returns (real, link, root).
    #[cfg(unix)]
    fn long_real_folder_with_short_link() -> (PathBuf, PathBuf, paddock_testkit::CanonicalTempDir) {
        let root = paddock_testkit::canonical_tempdir();
        let real = root
            .join("a-folder-name-of-thirty-characters")
            .join("and-another-of-thirty-characters");
        std::fs::create_dir_all(&real).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(!socket_fits(&real), "the real path is not too long: {}", real.display());
        assert!(socket_fits(&link), "the link path is too long: {}", link.display());
        (real, link, root)
    }

    /// Review 4, finding N2: a linked data folder whose resolved socket path is too long for a Unix socket still starts. The socket is
    /// bound through the given short path, which is the folder that was locked, so the app connects through it as before.
    #[cfg(unix)]
    #[test]
    fn a_linked_folder_with_a_long_real_path_starts_and_answers_on_the_given_path() {
        let (real, link, _root) = long_real_folder_with_short_link();
        let host = Host::start_at(link.clone(), link.clone(), |_| {}).unwrap();
        assert!(
            std::os::unix::net::UnixStream::connect(link.join(crate::ipc::SOCKET_FILE)).is_ok(),
            "nothing answers on the given path"
        );
        assert!(real.join(LOCK_FILE).exists(), "the lock is not in the real folder");
        host.stop();
    }

    /// The comparison with the locked folder: a link retargeted to another folder after the claim is refused by its own guard, and no
    /// socket is made in the other folder.
    #[cfg(unix)]
    #[test]
    fn a_long_path_link_retargeted_after_the_claim_is_refused_not_bound() {
        let (_real, link, root) = long_real_folder_with_short_link();
        let claimed = claim_folders(&link, &link).unwrap();
        let other = root.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert_eq!(
            guard_of(Host::start_claimed(claimed, ipc::Gate::default(), |_| {})),
            Guard::SocketFolderMoved
        );
        assert!(!other.join(crate::ipc::SOCKET_FILE).exists());
    }

    /// What a claim holds is the RESOLVED data folder, not the one asked for (the supervisor writes there; a link retargeted later
    /// must not move it away from the lock).
    #[cfg(unix)]
    #[test]
    fn a_claim_holds_the_resolved_data_folder_not_the_linked_one() {
        let (real, root) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let link = root.join("link");
        std::os::unix::fs::symlink(&*real, &link).unwrap();
        let claimed = claim_folders(&link, &link).unwrap();
        assert_eq!(claimed.data, real.to_path_buf(), "the claim kept the linked path");
        assert_eq!(claimed.socket, real.to_path_buf());
    }

    /// The data folder's lock is taken BEFORE the socket folder's, as the contract says: with both held by other processes the start is
    /// refused by the data folder's lock (swapped, it would name the socket folder's).
    #[cfg(unix)]
    #[test]
    fn the_data_folder_lock_is_claimed_before_the_socket_folder_lock() {
        let (data, sock) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let (first, second) = (child::hold(&data.join(LOCK_FILE)), child::hold(&sock.join(LOCK_FILE)));
        let refused = Host::start_at(data.to_path_buf(), sock.to_path_buf(), |_| {});
        assert_eq!(guard_of(refused), Guard::DataFolderLock);
        drop((first, second));
    }

    /// Two data folders that share one socket folder (Linux's runtime folder): the second is refused by the SOCKET folder's lock,
    /// the data folder's own lock being free.
    #[cfg(unix)]
    #[test]
    fn two_hosts_never_share_a_socket_folder() {
        let (a, b, sock) = (
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
        );
        let first = Host::start_at(a.to_path_buf(), sock.to_path_buf(), |_| {}).unwrap();
        assert_eq!(
            guard_of(Host::start_at(b.to_path_buf(), sock.to_path_buf(), |_| {})),
            Guard::SocketFolderLock
        );
        first.stop();
    }

    /// An older service that holds no lock but still answers on the socket refuses the start (by the probe, the locks being free)
    /// before a supervisor exists: nothing is adopted and nothing is stopped; a socket nobody answers on is replaced.
    #[cfg(unix)]
    #[test]
    fn an_old_service_that_still_answers_is_refused_by_the_probe_before_any_runner_is_touched() {
        let data = paddock_testkit::canonical_tempdir();
        let path = data.join(crate::ipc::SOCKET_FILE);
        let old = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        assert_eq!(guard_of(refused), Guard::Probe);
        assert!(!fatal.load(Ordering::SeqCst));
        assert!(
            std::os::unix::net::UnixStream::connect(&path).is_ok(),
            "the old service was displaced"
        );
        drop(old);
        let again = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        again.stop();
    }

    /// Windows: the pipe is the only guard, and a held first instance of the hashed pipe name refuses the start by it before the
    /// supervisor exists. NEVER RUN on Windows in this change (no Windows machine; a Windows trial is the first run). The name is
    /// the hash of an invented temporary folder, never the installed service's pipe.
    #[cfg(windows)]
    #[test]
    fn a_held_first_pipe_instance_refuses_the_start_by_the_pipe_guard() {
        use tokio::net::windows::named_pipe::ServerOptions;
        let data = paddock_testkit::canonical_tempdir();
        let name = crate::ipc::pipe_name(&data);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // The same instance limit as the service asks for: a different one is refused with the same ERROR_ACCESS_DENIED as the first-
        // instance flag, which would hide a deleted flag (review 3, finding 10).
        let _held = rt
            .block_on(async {
                ServerOptions::new()
                    .first_pipe_instance(true)
                    .max_instances(crate::ipc::MAX_CONNECTIONS + 1)
                    .create(&name)
            })
            .unwrap();
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        assert_eq!(guard_of(refused), Guard::Pipe);
        assert!(!fatal.load(Ordering::SeqCst));
    }

    /// Child processes of this test binary, started again on one of their own tests and told what to do by the environment (run by
    /// themselves they do nothing). A lock held by this process proves nothing: `flock` conflicts per open file, so only another
    /// process shows what a real second service sees.
    #[cfg(unix)]
    mod child {
        use std::io::{BufRead, BufReader, Read};
        use std::path::Path;
        use std::process::{Child, Stdio};

        const HOLD: &str = "PADDOCK_TEST_HOLD_LOCK";
        const TRY: &str = "PADDOCK_TEST_TRY_LOCK";
        const UMASK: &str = "PADDOCK_TEST_UMASK_FOLDERS";

        fn start(test: &str, var: &str, arg: &Path) -> Child {
            crate::process::quiet_command(&std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env(var, arg)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        }

        fn line_with(c: &mut Child, prefix: &str) -> Option<String> {
            let mut r = BufReader::new(c.stdout.take().unwrap());
            let mut line = String::new();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 {
                    return None;
                }
                if line.starts_with(prefix) {
                    return Some(line.trim().to_string());
                }
            }
        }

        pub struct Holder(Child);

        pub fn hold(lock: &Path) -> Holder {
            let mut c = start("host::tests::child::child_holds_lock", HOLD, lock);
            assert!(line_with(&mut c, "CHILD HOLDING").is_some(), "the child could not take the lock");
            Holder(c)
        }

        impl Drop for Holder {
            fn drop(&mut self) {
                drop(self.0.stdin.take());
                let _ = self.0.wait();
            }
        }

        /// What a child that tries to take the lock at `lock` finds: `HELD` or `ACQUIRED`.
        pub fn try_claim(lock: &Path) -> String {
            let mut c = start("host::tests::child::child_tries_lock", TRY, lock);
            let line = line_with(&mut c, "CHILD ").expect("the child said nothing");
            let _ = c.wait();
            line.trim_start_matches("CHILD ").to_string()
        }

        /// The modes (octal) the data and socket folders get when a service creates them under umask 0002, as `data socket`.
        pub fn folder_modes_under_umask_0002(root: &Path) -> String {
            let mut c = start("host::tests::child::child_creates_folders_under_umask", UMASK, root);
            let line = line_with(&mut c, "CHILD MODES").expect("the child said nothing");
            let _ = c.wait();
            line.trim_start_matches("CHILD MODES ").to_string()
        }

        #[test]
        fn child_holds_lock() {
            let Some(path) = std::env::var_os(HOLD) else { return };
            let paddock_proc::Claim::Acquired(held) = paddock_proc::InstanceLock::claim_private(Path::new(&path)).unwrap() else {
                return;
            };
            println!("CHILD HOLDING");
            let _ = std::io::stdin().read(&mut [0u8; 1]);
            drop(held);
        }

        #[test]
        fn child_tries_lock() {
            let Some(path) = std::env::var_os(TRY) else { return };
            match paddock_proc::InstanceLock::claim_private(Path::new(&path)).unwrap() {
                paddock_proc::Claim::Held => println!("CHILD HELD"),
                _ => println!("CHILD ACQUIRED"),
            }
        }

        #[test]
        #[allow(unsafe_code)]
        fn child_creates_folders_under_umask() {
            use std::os::unix::fs::PermissionsExt;
            let Some(root) = std::env::var_os(UMASK) else { return };
            let root = Path::new(&root);
            // SAFETY: `umask` only sets this process's file creation mask; this test child runs nothing else.
            unsafe { libc::umask(0o002) };
            let (data, socket) = (root.join("data"), root.join("run").join("pitcrew"));
            let claimed = super::super::claim_folders(&data, &socket).unwrap();
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            println!("CHILD MODES {:o} {:o}", mode(&data), mode(&socket));
            drop(claimed);
        }
    }

    /// The data folder lock alone refuses a start (no listener, no socket anywhere): the guard the connect probe would hide. Refused
    /// by the data folder's lock, not the probe, not the socket folder's lock.
    #[cfg(unix)]
    #[test]
    fn a_data_folder_lock_held_by_another_process_refuses_the_start_by_that_lock() {
        let data = paddock_testkit::canonical_tempdir();
        let holder = child::hold(&data.join(LOCK_FILE));
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        assert_eq!(guard_of(refused), Guard::DataFolderLock);
        assert!(!fatal.load(Ordering::SeqCst));
        assert!(!data.join(crate::ipc::SOCKET_FILE).exists(), "a refused start made the socket");
        drop(holder);
        Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap().stop();
    }

    /// A lock file that is a link is refused by the claim's file-link check, which the start reports as that guard (not as a held
    /// lock, not as the probe), and nothing is made behind the link.
    #[cfg(unix)]
    #[test]
    fn a_lock_file_that_is_a_link_refuses_the_start_by_the_file_link_guard() {
        let data = paddock_testkit::canonical_tempdir();
        let target = data.join("elsewhere");
        std::os::unix::fs::symlink(&target, data.join(LOCK_FILE)).unwrap();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {});
        assert_eq!(guard_of(refused), Guard::Folder(paddock_proc::Guard::FileLink));
        assert!(!target.exists(), "a lock was made behind the link");
    }

    /// The socket folder lock alone refuses a start when the folders differ (Linux): the second guard, in its fixed order, with the
    /// data folder's lock free (and released again: a refused start keeps no lock).
    #[cfg(unix)]
    #[test]
    fn a_socket_folder_lock_held_by_another_process_refuses_the_start_by_that_lock() {
        let (data, sock) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let holder = child::hold(&sock.join(LOCK_FILE));
        let refused = Host::start_at(data.to_path_buf(), sock.to_path_buf(), |_| {});
        assert_eq!(guard_of(refused), Guard::SocketFolderLock);
        assert!(!sock.join(crate::ipc::SOCKET_FILE).exists(), "a refused start made the socket");
        assert_eq!(
            child::try_claim(&data.join(LOCK_FILE)),
            "ACQUIRED",
            "a refused start kept the data folder lock"
        );
        drop(holder);
    }

    /// Review 2, finding 5: the lock LIFETIME. A running host keeps both locks (another process cannot take either) and a stopped
    /// one frees both. The probe and the sockets cannot show this: only a child that tries the lock files does.
    #[cfg(unix)]
    #[test]
    fn a_running_host_keeps_both_folder_locks_and_a_stopped_one_frees_them() {
        let (data, sock) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let host = Host::start_at(data.to_path_buf(), sock.to_path_buf(), |_| {}).unwrap();
        assert_eq!(
            child::try_claim(&data.join(LOCK_FILE)),
            "HELD",
            "a running host does not keep the data folder lock"
        );
        assert_eq!(
            child::try_claim(&sock.join(LOCK_FILE)),
            "HELD",
            "a running host does not keep the socket folder lock"
        );
        host.stop();
        assert_eq!(
            child::try_claim(&data.join(LOCK_FILE)),
            "ACQUIRED",
            "a stopped host kept the data folder lock"
        );
        assert_eq!(
            child::try_claim(&sock.join(LOCK_FILE)),
            "ACQUIRED",
            "a stopped host kept the socket folder lock"
        );
    }

    /// Review 2, finding 5: two services on one data folder with DIFFERENT socket folders (one started without `XDG_RUNTIME_DIR`)
    /// share no socket, so the data folder's lock is the only guard against adopting the same runners twice.
    #[cfg(unix)]
    #[test]
    fn two_hosts_on_one_data_folder_with_different_socket_folders_are_refused_by_the_data_lock() {
        let (data, sock_a, sock_b) = (
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
        );
        let first = Host::start_at(data.to_path_buf(), sock_a.to_path_buf(), |_| {}).unwrap();
        assert_eq!(
            guard_of(Host::start_at(data.to_path_buf(), sock_b.to_path_buf(), |_| {})),
            Guard::DataFolderLock
        );
        assert!(!sock_b.join(crate::ipc::SOCKET_FILE).exists(), "a refused start made its socket");
        first.stop();
    }

    /// Review 2, finding 1: a folder that already exists with mode 0775 (a 1.0.x install under umask 0002) is made private and the
    /// service starts; it was a permanent refusal that stopped the runners for good. The folders keep no group or other write bit.
    #[cfg(unix)]
    #[test]
    fn folders_that_exist_with_mode_0775_are_made_private_and_the_service_starts() {
        use std::os::unix::fs::PermissionsExt;
        let (data, sock) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        for f in [&data, &sock] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o775)).unwrap();
        }
        let host = Host::start_at(data.to_path_buf(), sock.to_path_buf(), |_| {}).expect("a 0775 folder of ours stopped the service");
        for f in [&data, &sock] {
            assert_eq!(std::fs::metadata(f).unwrap().permissions().mode() & 0o022, 0, "{}", f.display());
        }
        host.stop();
    }

    /// Review 2, finding 1, the creation half: under umask 0002 the folders the service creates are 0700, not 0775 (a child sets the
    /// umask; it is process-wide and must not touch this test binary's other tests).
    #[cfg(unix)]
    #[test]
    fn folders_the_service_creates_under_umask_0002_are_0700() {
        let root = paddock_testkit::canonical_tempdir();
        assert_eq!(child::folder_modes_under_umask_0002(&root), "700 700");
    }

    /// Review 2, finding 10: a data folder moved to another disk and linked is an ordinary setup. The service resolves it, takes its
    /// lock in the real folder, and the link, its target and the text of either are one folder: no self-deadlock when the socket
    /// folder is the same one under another name, and a second service started by the real path is refused by the lock.
    #[cfg(unix)]
    #[test]
    fn a_linked_data_folder_is_resolved_and_is_one_folder_with_its_target() {
        let (real, base) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let link = base.join("Pitcrew");
        std::os::unix::fs::symlink(&*real, &link).unwrap();
        let first = Host::start_at(link.clone(), real.to_path_buf(), |_| {}).expect("a linked data folder was refused");
        assert_eq!(child::try_claim(&real.join(LOCK_FILE)), "HELD");
        assert_eq!(
            guard_of(Host::start_at(real.to_path_buf(), real.to_path_buf(), |_| {})),
            Guard::DataFolderLock
        );
        first.stop();
    }

    /// The mapping of a claim to the start's refusal, guard by guard: a file system that cannot lock is its own guard (never "in use"
    /// and never accepted), and a held lock takes the guard of the folder it is on. A real file system that cannot lock is not
    /// available to a test, so the answers are given.
    #[cfg(unix)]
    #[test]
    fn each_answer_of_a_claim_maps_to_its_own_guard() {
        let folder = std::path::Path::new("an-invented-folder");
        let guard = |claim, held| match judge_claim(claim, folder, held) {
            Err(Error::Refused { guard, .. }) => guard,
            Err(other) => panic!("not a guard: {other}"),
            Ok(_) => panic!("accepted"),
        };
        assert_eq!(
            guard(Ok(paddock_proc::Claim::Unsupported), Guard::DataFolderLock),
            Guard::LockUnsupported
        );
        assert_eq!(guard(Ok(paddock_proc::Claim::Held), Guard::DataFolderLock), Guard::DataFolderLock);
        assert_eq!(
            guard(Ok(paddock_proc::Claim::Held), Guard::SocketFolderLock),
            Guard::SocketFolderLock
        );
        let refused = paddock_proc::InstanceError {
            path: folder.join(LOCK_FILE),
            source: std::io::Error::other("x"),
            guard: paddock_proc::Guard::FileOwner,
        };
        assert_eq!(
            guard(Err(refused), Guard::DataFolderLock),
            Guard::Folder(paddock_proc::Guard::FileOwner)
        );
    }

    /// A token that says when it is dropped, standing in for the endpoint's name holder.
    struct Token(Arc<AtomicBool>);

    impl Drop for Token {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// P8: the name holder lives while the supervisor body runs (a gated body is a job draining) and is gone after it returned.
    /// Mutant: the holder not moved into the thread is dropped at once, and the first assertion fails.
    #[test]
    fn p8_the_name_is_held_until_the_supervisor_has_ended() {
        let dropped = Arc::new(AtomicBool::new(false));
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let (started_tx, started) = std::sync::mpsc::channel::<()>();
        let handle = spawn_holding(Arc::new(Token(dropped.clone())), move || {
            started_tx.send(()).unwrap();
            let _ = gate.recv();
        })
        .unwrap();
        started.recv().unwrap();
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the name was let go while the supervisor still ran"
        );
        release.send(()).unwrap();
        handle.join().unwrap();
        assert!(dropped.load(Ordering::SeqCst), "the name outlived the supervisor");
    }

    /// P8: a supervisor that panics lets the name go too (the thread's unwinding drops it).
    #[test]
    fn p8_a_panicking_supervisor_still_lets_the_name_go() {
        let dropped = Arc::new(AtomicBool::new(false));
        let handle = spawn_holding(Arc::new(Token(dropped.clone())), || panic!("the supervisor panicked")).unwrap();
        assert!(handle.join().is_err());
        assert!(dropped.load(Ordering::SeqCst));
    }

    /// P8: the token outlives the IPC task. The bound endpoint is what the accept task owns; dropping it (a panicked or ended
    /// task) must not free the name while the supervisor's token is alive. Unix: the socket still answers; and answers no more
    /// once the token is gone.
    #[cfg(unix)]
    #[test]
    fn p8_the_token_keeps_the_socket_after_the_ipc_task_dropped_its_endpoint() {
        let dir = paddock_testkit::canonical_tempdir();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let bound = runtime.block_on(ipc::bind(dir.path())).unwrap();
        let hold = bound.hold();
        drop(bound);
        let path = dir.path().join(crate::ipc::SOCKET_FILE);
        assert!(
            std::os::unix::net::UnixStream::connect(&path).is_ok(),
            "the name was lost with the accept task's endpoint"
        );
        drop(hold);
        assert!(
            std::os::unix::net::UnixStream::connect(&path).is_err(),
            "the socket answers with no holder"
        );
    }
}
