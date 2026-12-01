//! Running the service: the supervisor on its own thread and the IPC server on a small async runtime. Used by
//! `run` (console, macOS launch agent) and by the Windows service entry point.

use crate::error::Error;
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

/// The folder locks of a service on `data_dir` and `socket_dir`, in this order (on Linux they come from different variables), each
/// the shared private claim of `paddock_proc` (a folder of this account that others cannot write, `service.lock` created 0600
/// without following a link, taken on that descriptor, never removed while the service runs). A second service on a folder is
/// refused here, before anything starts: the supervisor adopts the live service's runners, and a refused one would stop what it
/// adopted.
///
/// Windows takes no file lock: `LockFileEx` needs only read access, so any account that can read the folder could hold it and keep
/// a LocalSystem service from starting. The first instance of the pipe, made before the supervisor ([`ipc::bind`]), is the lock.
fn claim_folders(data_dir: &std::path::Path, socket_dir: &std::path::Path) -> Result<Vec<paddock_proc::InstanceLock>, Error> {
    #[cfg(unix)]
    {
        let mut locks = Vec::new();
        for folder in std::iter::once(data_dir).chain((socket_dir != data_dir).then_some(socket_dir)) {
            std::fs::create_dir_all(folder).map_err(|source| Error::Io {
                path: folder.display().to_string(),
                source,
            })?;
            match paddock_proc::InstanceLock::claim_private(&folder.join(LOCK_FILE)) {
                Ok(paddock_proc::Claim::Acquired(l)) => locks.push(l),
                Ok(paddock_proc::Claim::Held) => {
                    return Err(Error::Os {
                        what: "Starting the service",
                        reason: format!(
                            "{} is already in use: another Pitcrew service runs on this folder; stop it first",
                            folder.display()
                        ),
                    })
                }
                Ok(paddock_proc::Claim::Unsupported) => {
                    return Err(Error::Os {
                        what: "Starting the service",
                        reason: format!(
                            "{} cannot be locked on this file system, so a second service could not be refused; use a local folder",
                            folder.display()
                        ),
                    })
                }
                Err(e) => {
                    return Err(Error::Io {
                        path: e.path.display().to_string(),
                        source: e.source,
                    })
                }
            }
        }
        Ok(locks)
    }
    #[cfg(not(unix))]
    {
        let _ = (data_dir, socket_dir);
        std::fs::create_dir_all(data_dir).map_err(|source| Error::Io {
            path: data_dir.display().to_string(),
            source,
        })?;
        Ok(Vec::new())
    }
}

impl Host {
    /// Starts supervising the runners configured in `data_dir` and serving the app. `on_fatal` is called when the
    /// IPC server cannot run (e.g. another service owns the pipe).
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
        let locks = claim_folders(&data_dir, &socket_dir)?;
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
        let bound = runtime.block_on(ipc::bind(&socket_dir)).map_err(|reason| Error::Os {
            what: "Opening the service endpoint",
            reason,
        })?;
        let (tx, rx) = std::sync::mpsc::channel();
        let supervisor = Supervisor::new(os_env(data_dir.clone()), tx.clone());
        let handle = std::thread::Builder::new()
            .name("supervisor".into())
            .spawn(move || supervisor.run(rx))
            .map_err(|e| Error::Os {
                what: "Starting the supervisor",
                reason: e.to_string(),
            })?;
        let ipc_tx = tx.clone();
        let stop_tx = tx.clone();
        runtime.spawn(async move {
            if let Err(e) = ipc::run(bound, ipc_tx, gate).await {
                on_fatal(e);
                let _ = stop_tx.send(Msg::Shutdown);
            }
        });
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

    /// A second service on a folder is refused before it builds a supervisor, so it adopts nothing and shuts nothing down; the
    /// first stays up and a stopped one frees the folder (rule 53).
    #[test]
    fn a_second_host_on_a_live_folder_is_refused_before_it_runs_anything() {
        let data = paddock_testkit::canonical_tempdir();
        let first = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let second = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        let reason = second.err().map(|e| e.to_string());
        assert!(
            reason.is_some() && (cfg!(windows) || reason.as_deref().is_some_and(|r| r.contains("already in use"))),
            "a live service's folder was taken: {reason:?}"
        );
        assert!(!fatal.load(Ordering::SeqCst), "the refused host started its server");
        assert!(!first.finished(), "the first host was stopped");
        first.stop();
        let again = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        again.stop();
    }

    /// Two data folders that share one socket folder (Linux's runtime folder): the second is refused too.
    #[cfg(unix)]
    #[test]
    fn two_hosts_never_share_a_socket_folder() {
        let (a, b, sock) = (
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
            paddock_testkit::canonical_tempdir(),
        );
        let first = Host::start_at(a.to_path_buf(), sock.to_path_buf(), |_| {}).unwrap();
        let second = Host::start_at(b.to_path_buf(), sock.to_path_buf(), |_| {});
        assert!(second.err().is_some_and(|e| e.to_string().contains("already in use")));
        first.stop();
    }

    /// An older service that holds no lock but still answers on the socket refuses the start before a supervisor exists: nothing is
    /// adopted and nothing is stopped; a socket nobody answers on is replaced.
    #[cfg(unix)]
    #[test]
    fn an_old_service_that_still_answers_refuses_the_start_before_any_runner_is_touched() {
        let data = paddock_testkit::canonical_tempdir();
        let path = data.join(crate::ipc::SOCKET_FILE);
        let old = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        let reason = refused.err().map(|e| e.to_string());
        assert!(
            reason.as_deref().is_some_and(|r| r.contains("already in use")),
            "an answering owner's socket was taken: {reason:?}"
        );
        assert!(!fatal.load(Ordering::SeqCst));
        assert!(
            std::os::unix::net::UnixStream::connect(&path).is_ok(),
            "the old service was displaced"
        );
        drop(old);
        let again = Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap();
        again.stop();
    }

    /// A lock holder in a CHILD process (a lock held by this process proves nothing: `flock` conflicts per open file, so only
    /// another process shows what a real second service sees). The child is this test binary started again on `child_holds_lock`,
    /// told the lock file by the environment; run by itself it does nothing.
    #[cfg(unix)]
    mod child {
        use std::io::{BufRead, BufReader, Read};
        use std::path::Path;
        use std::process::{Child, Stdio};

        const HOLD: &str = "PADDOCK_TEST_HOLD_LOCK";

        pub struct Holder(Child);

        pub fn hold(lock: &Path) -> Holder {
            let mut c = crate::process::quiet_command(&std::env::current_exe().unwrap())
                .args(["--exact", "host::tests::child::child_holds_lock", "--nocapture"])
                .env(HOLD, lock)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut r = BufReader::new(c.stdout.take().unwrap());
            let mut line = String::new();
            let ok = loop {
                line.clear();
                if r.read_line(&mut line).unwrap() == 0 {
                    break false;
                }
                if line.trim() == "CHILD HOLDING" {
                    break true;
                }
            };
            assert!(ok, "the child could not take the lock");
            Holder(c)
        }

        impl Drop for Holder {
            fn drop(&mut self) {
                drop(self.0.stdin.take());
                let _ = self.0.wait();
            }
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
    }

    /// The data folder lock alone refuses a start (no listener, no socket anywhere): the guard the connect probe would hide.
    #[cfg(unix)]
    #[test]
    fn a_data_folder_lock_held_by_another_process_refuses_the_start() {
        let data = paddock_testkit::canonical_tempdir();
        let holder = child::hold(&data.join(LOCK_FILE));
        let fatal = Arc::new(AtomicBool::new(false));
        let flag = fatal.clone();
        let refused = Host::start_at(data.to_path_buf(), data.to_path_buf(), move |_| flag.store(true, Ordering::SeqCst));
        let reason = refused.err().map(|e| e.to_string());
        assert!(reason.as_deref().is_some_and(|r| r.contains("already in use")), "{reason:?}");
        assert!(!fatal.load(Ordering::SeqCst));
        assert!(!data.join(crate::ipc::SOCKET_FILE).exists(), "a refused start made the socket");
        drop(holder);
        Host::start_at(data.to_path_buf(), data.to_path_buf(), |_| {}).unwrap().stop();
    }

    /// The socket folder lock alone refuses a start when the folders differ (Linux): the second guard, in its fixed order.
    #[cfg(unix)]
    #[test]
    fn a_socket_folder_lock_held_by_another_process_refuses_the_start() {
        let (data, sock) = (paddock_testkit::canonical_tempdir(), paddock_testkit::canonical_tempdir());
        let holder = child::hold(&sock.join(LOCK_FILE));
        let refused = Host::start_at(data.to_path_buf(), sock.to_path_buf(), |_| {});
        let reason = refused.err().map(|e| e.to_string());
        assert!(reason.as_deref().is_some_and(|r| r.contains("already in use")), "{reason:?}");
        assert!(!sock.join(crate::ipc::SOCKET_FILE).exists(), "a refused start made the socket");
        drop(holder);
    }
}
