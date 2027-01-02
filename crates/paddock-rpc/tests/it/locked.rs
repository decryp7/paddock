//! T10: a worker that may not open files. Its two connections and tokio have to live with the lock.

use crate::runtime;
use debrief_ipc::process::{ChildProcess, SpawnSpec};
use debrief_ipc::sandbox::{Containment, SandboxSpec, files_confinable};
use paddock_ipc::Token;
use paddock_ipc::endpoint::Listener;
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::pair::accept;
use paddock_rpc::rpc::{Calls, Echo, Trial, serve};
use paddock_testkit::HANG_GUARD;
use std::path::Path;
use std::sync::atomic::Ordering;

const PROGRAM: &str = env!("CARGO_BIN_EXE_paddock-rpc-trial-child");

/// What a worker could do in a folder of the test that nobody gave it.
#[derive(Debug, PartialEq)]
struct Could {
    read: bool,
    write: bool,
}

/// The container's profile of this test on Windows, removed at the end.
struct Profile(String);

impl Drop for Profile {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Err(e) = debrief_ipc::contain::Container::delete(&self.0) {
            println!("the container's profile {} stays: {e}", self.0);
        }
    }
}

/// Opens the endpoint for the worker of `name`'s container. Both waiting pipes get the same rights.
#[cfg(windows)]
fn endpoint(container: Option<&str>) -> Listener {
    use paddock_ipc::endpoint::Access;
    let Some(name) = container else {
        return Listener::bind().unwrap();
    };
    let sid = debrief_ipc::contain::Container::open(name)
        .unwrap()
        .sid_string;
    let access = Access {
        sddl: format!("D:P(A;;GA;;;OW)(A;;GA;;;{sid})S:(ML;;NW;;;LW)"),
        ..Access::owner_only()
    };
    let pipe = format!(
        r"\\.\pipe\paddock-rpc-trial-{}",
        Token::random().unwrap().to_hex()
    );
    Listener::bind_fixed(&pipe, &access).unwrap()
}

#[cfg(unix)]
fn endpoint(_: Option<&str>) -> Listener {
    Listener::bind().unwrap()
}

/// Starts a worker, calls it, lets it call, and asks it to read and to write a file outside what it was given.
fn worker(mode: &str, locked_by_the_starter: bool) -> Could {
    let (own, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let secret = other.path().join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    // A contained program starts only from a folder given to it, and giving it cargo's would change the rights there.
    let bin = own.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let exe = bin.join(Path::new(PROGRAM).file_name().unwrap());
    std::fs::copy(PROGRAM, &exe).unwrap();
    let profile =
        locked_by_the_starter.then(|| Profile(format!("paddock-rpc-trial.{}", std::process::id())));
    let mut listener = endpoint(profile.as_ref().map(|p| p.0.as_str()));
    let token = Token::random().unwrap();
    let mut spec = SpawnSpec::new(exe, "a worker of the trial");
    spec.args = vec![mode.into()];
    spec.sandbox = match &profile {
        Some(p) => SandboxSpec {
            containment: Containment::Launcher {
                name: p.0.clone(),
                read: vec![bin],
                write: Vec::new(),
            },
            ..SandboxSpec::locked()
        },
        None => SandboxSpec::unrestricted(),
    };
    #[cfg(unix)]
    {
        spec.ipc_socket = Some(listener.name().into());
    }
    let child = ChildProcess::spawn(&spec).unwrap();
    child
        .send_line(&format!("{} {}", listener.name(), token.to_hex()))
        .unwrap();
    let pair = accept(&mut listener, &token, Some(child.pid()), HANG_GUARD)
        .unwrap_or_else(|e| panic!("no pair: {e:?}; the worker: {}", child.exit_text()));
    let rt = runtime();
    let could = rt.block_on(async {
        let service = Trial::default();
        let (stream, caller) = pair.child_calls;
        let conn = Conn::new(to_async(stream, End::Accepted).unwrap(), Some(caller));
        let served = tokio::spawn(serve(conn, service.clone(), 16, std::future::pending()));
        let conn = Conn::new(to_async(pair.app_calls.0, End::Accepted).unwrap(), None).0;
        let mut calls = Calls::on(conn).await.unwrap();
        // The worker answers a call only after its own call to us was answered.
        let echo = calls
            .echo(Echo {
                number: 5,
                ..Echo::default()
            })
            .await
            .unwrap();
        assert_eq!(echo.number, 5);
        assert_eq!(
            service.arrived.load(Ordering::SeqCst),
            1,
            "the worker's own call"
        );
        let read = calls.touch(&secret, false).await.unwrap();
        let write = calls
            .touch(&other.path().join("new.txt"), true)
            .await
            .unwrap();
        drop(calls);
        served.abort();
        Could { read, write }
    });
    assert_eq!(could.write, other.path().join("new.txt").exists());
    drop(rt);
    child.close(HANG_GUARD);
    could
}

/// The app's own worker: it connects twice, locks itself, and starts tokio after that.
#[test]
fn a_worker_that_locks_itself_before_tokio_starts_is_locked_and_can_be_called() {
    if !files_confinable() {
        paddock_testkit::not_measured!("this system can't lock files");
    }
    let could = worker("locks-itself", false);
    // Low integrity on Windows forbids writing only.
    assert_eq!(
        could,
        Could {
            read: cfg!(windows),
            write: false
        }
    );
}

/// The planted fault, on Linux: tokio's threads that started before the lock are not locked. The lock on Windows holds for the whole program.
#[test]
fn a_lock_after_tokio_has_started_leaves_its_threads_open_on_linux() {
    if !files_confinable() {
        paddock_testkit::not_measured!("this system can't lock files");
    }
    let could = worker("locks-too-late", false);
    let open = cfg!(target_os = "linux");
    assert_eq!(
        could,
        Could {
            read: open || cfg!(windows),
            write: open
        }
    );
}

/// A plugin that its starter has locked before its first instruction opens both connections from inside the lock.
#[test]
fn a_plugin_locked_by_its_starter_opens_both_connections() {
    if !files_confinable() {
        paddock_testkit::not_measured!("this system can't lock files");
    }
    assert_eq!(
        worker("worker", true),
        Could {
            read: false,
            write: false
        }
    );
}

/// The control: the same program without a lock reads and writes.
#[test]
fn the_same_program_without_a_lock_reads_and_writes() {
    assert_eq!(
        worker("worker", false),
        Could {
            read: true,
            write: true
        }
    );
}
