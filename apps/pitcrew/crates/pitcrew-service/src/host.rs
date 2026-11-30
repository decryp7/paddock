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
const LOCK_FILE: &str = "service.lock";

/// Takes the lock of `folder` (made if missing): `<folder>/service.lock`, 0600 and never followed through a link on Unix, never
/// removed while the service runs. A second service on a folder is refused here, before anything starts: the supervisor adopts the
/// live service's runners, and a refused one would stop what it adopted.
fn claim_folder(folder: &std::path::Path) -> Result<paddock_proc::InstanceLock, Error> {
    let io = |source| Error::Io {
        path: folder.display().to_string(),
        source,
    };
    std::fs::create_dir_all(folder).map_err(io)?;
    let lock = folder.join(LOCK_FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(&lock)
            .map_err(io)?;
        let m = file.metadata().map_err(io)?;
        let me = nix::unistd::Uid::effective().as_raw();
        if !m.is_file() || m.uid() != me || m.mode() & 0o077 != 0 {
            return Err(Error::Os {
                what: "Starting the service",
                reason: format!("{} is not a private regular file of this account", lock.display()),
            });
        }
    }
    match paddock_proc::InstanceLock::claim(&lock) {
        Ok(paddock_proc::Claim::Acquired(l)) => Ok(l),
        Ok(paddock_proc::Claim::Held) => Err(Error::Os {
            what: "Starting the service",
            reason: format!(
                "{} is already in use: another Pitcrew service runs on this folder",
                folder.display()
            ),
        }),
        Ok(paddock_proc::Claim::Unsupported) => Err(Error::Os {
            what: "Starting the service",
            reason: format!(
                "{} cannot be locked on this file system, so a second service could not be refused",
                lock.display()
            ),
        }),
        Err(e) => Err(io(e.source)),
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
        let mut locks = vec![claim_folder(&data_dir)?];
        if socket_dir != data_dir {
            locks.push(claim_folder(&socket_dir)?);
        }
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
            reason.as_deref().is_some_and(|r| r.contains("already in use")),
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
}
