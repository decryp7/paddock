//! The one launcher (ADR 0001, Debrief ADR 0017 §5): creates a private endpoint and token, starts the child through
//! `paddock-proc` (no console window, its own process group, a kill-on-close job object on Windows, the whole tree ended on
//! drop, an optional memory cap),
//! hands it the [`Bootstrap`] as one JSON line on stdin, keeps stdin open as its lifeline, and accepts its authenticated
//! connection (token, protocol, and the pid of the process it started). The child side is [`crate::child`].
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::error::IpcError;
use crate::frame::{FrameLimit, ProtocolVersion};
use crate::handshake::{ACCEPT_SLICE, Host};
use crate::peer::{Handler, Peer, PeerOptions};
use crate::wire::Json;
use paddock_env::hang_guard::HANG_GUARD;
use paddock_jobs::CancelToken;
use paddock_jobs::time::{Clock, Deadline};
use paddock_proc::{
    Cpu, KEPT_ENV, Liveness, MemoryCap, Patience, Reading, StartJudge, StartState, Supervised,
    liveness_of, tree_cpu,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What a child reads first: one JSON line on stdin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    /// The host's endpoint.
    pub endpoint: String,
    /// The per-launch token, 64 hex digits.
    pub token: String,
    /// Largest frame on the connection.
    pub max_frame: usize,
    /// Free-form role the host asks for (e.g. a plugin's `elevated` role); empty for the default.
    #[serde(default)]
    pub role: String,
    /// What the app passes on top (Debrief: the child's sandbox), opaque here.
    #[serde(default)]
    pub extra: Option<Json>,
}

/// How to start one child.
#[derive(Debug, Clone)]
pub struct ChildSpec {
    /// The executable.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// Environment variables added for it.
    pub envs: Vec<(OsString, OsString)>,
    /// Start it with an empty environment plus [`KEPT_ENV`] and `envs` (default), or inherit ours.
    pub clean_env: bool,
    /// Start it at lower priority.
    pub lower_priority: bool,
    /// Its working directory (default: inherited).
    pub current_dir: Option<PathBuf>,
    /// End its process tree when it uses more than this many bytes (proportional memory, `paddock-proc`).
    pub memory_limit: Option<u64>,
    /// Windows: also make `memory_limit` a hard commit limit of the job object (see `MemoryCap::hard_commit`); ignored elsewhere.
    pub memory_hard: bool,
    /// Pass its stderr through to ours (default: discarded; an app that keeps child logs captures it itself).
    pub inherit_stderr: bool,
    /// The frame limit of the connection.
    pub limit: FrameLimit,
    /// The protocol this host serves; a child speaking another one is refused with what to update.
    pub protocol: ProtocolVersion,
    /// Names this host in version refusals ("Debrief").
    pub host_name: String,
    /// How long the child may use no CPU before it has connected (the start judge's idle limit, counted in looks, never a wall
    /// clock over a busy machine): a child that is working, or only slow, is waited for. Its CPU is read from the tree.
    pub start_timeout: Duration,
    /// How much CPU time the child's tree may use without connecting before it is called spinning. `None`: `min(start_timeout x cores, max(2 x start_timeout, 60 s))`, see `default_spin`.
    pub start_spin: Option<Duration>,
    /// Passed in the bootstrap.
    pub role: String,
    /// Passed in the bootstrap.
    pub extra: Option<Json>,
    /// How the connection runs (label, concurrency, pushes).
    pub peer: PeerOptions,
}

impl ChildSpec {
    /// `program` with no arguments, a clean environment, the default frame limit, an unversioned protocol and a start
    /// judged by [`paddock_proc::StartJudge`]: 30 s without CPU, or the CPU of `default_spin` without connecting, before it is called stuck.
    pub fn new(program: impl Into<PathBuf>, label: impl Into<String>) -> ChildSpec {
        ChildSpec {
            program: program.into(),
            args: Vec::new(),
            envs: Vec::new(),
            clean_env: true,
            lower_priority: false,
            current_dir: None,
            memory_limit: None,
            memory_hard: false,
            inherit_stderr: false,
            limit: FrameLimit::default(),
            protocol: ProtocolVersion::UNVERSIONED,
            host_name: "app".into(),
            start_timeout: Duration::from_secs(30),
            start_spin: None,
            role: String::new(),
            extra: None,
            peer: PeerOptions::new(label),
        }
    }

    /// Adds an argument.
    pub fn arg(mut self, a: impl Into<OsString>) -> ChildSpec {
        self.args.push(a.into());
        self
    }

    /// Adds an environment variable.
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> ChildSpec {
        self.envs.push((key.into(), value.into()));
        self
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A started child with its authenticated connection. Its whole process tree ends on drop.
pub struct Child {
    process: Mutex<Supervised>,
    stdin: Mutex<Option<ChildStdin>>,
    status: Mutex<Option<ExitStatus>>,
    /// The clock `exit_status` waits on (the spec's peer clock).
    clock: Arc<dyn Clock>,
    pid: u32,
    peer: Peer,
    /// Kept so the private socket folder lives as long as the connection.
    _host: Host,
}

impl Child {
    /// The connection.
    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    /// Its process id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it runs in a kill-on-close job object (Windows: it and every helper it starts end when this app's handle
    /// closes, also on a crash; elsewhere its process group plays that part).
    pub fn in_job(&self) -> bool {
        lock(&self.process).in_job()
    }

    /// Whether the process has exited.
    pub fn exited(&self) -> bool {
        !lock(&self.process).is_running()
    }

    /// How it ended: waits up to `wait` for the OS to report the exit, then returns the status (`None` while it still runs,
    /// or when its tree was already ended by [`Child::kill`] / [`Child::stop`], which reap it).
    pub fn exit_status(&self, wait: Duration) -> Option<ExitStatus> {
        let deadline = Deadline::after(self.clock.clone(), wait);
        // The process lock is held for one look at a time, never across a wait, so `kill` and `stop` are not held up.
        while lock(&self.process).is_running() {
            if deadline.passed() {
                return None;
            }
            // silent: Err(Cancelled) is the wake-up; the loop re-reads the process and the deadline right after
            #[allow(clippy::let_underscore_must_use, clippy::let_underscore_untyped)]
            let _ = self
                .clock
                .wait(Duration::from_millis(10), &CancelToken::new());
        }
        let mut status = lock(&self.status);
        if status.is_none() {
            *status = lock(&self.process).wait();
        }
        *status
    }

    /// The most memory its watcher saw, in bytes (0 without a memory limit).
    pub fn memory_peak(&self) -> u64 {
        lock(&self.process).memory_peak()
    }

    /// The memory limit it was ended over, if it was.
    pub fn stopped_over_memory(&self) -> Option<u64> {
        lock(&self.process).stopped_over_memory()
    }

    /// Closes its lifeline (stdin): a well-behaved child exits.
    pub fn close_stdin(&self) {
        lock(&self.stdin).take();
    }

    /// Closes the connection and the lifeline, gives it `grace` to exit, then ends its tree. Idempotent.
    pub fn stop(&self, grace: Duration) {
        self.peer.close();
        self.close_stdin();
        let end = Instant::now().checked_add(grace);
        let mut process = lock(&self.process);
        while process.is_running() && end.is_some_and(|e| Instant::now() < e) {
            std::thread::sleep(Duration::from_millis(10));
        }
        process.kill();
    }

    /// Ends its tree now.
    pub fn kill(&self) {
        self.peer.close();
        lock(&self.process).kill();
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The launch error for a bootstrap line that could not be written. A closed pipe means the child is already gone (a child
/// that exits at once may do so before the line is written, or after it): that is the same outcome as one that exits
/// before it connects, so both read alike and the OS error stays in the message.
fn bootstrap_failure(label: &str, e: &io::Error) -> IpcError {
    if e.kind() == io::ErrorKind::BrokenPipe {
        IpcError::Spawn(format!("{label} exited before it connected ({e})"))
    } else {
        IpcError::Spawn(format!("{label} did not take its bootstrap ({e})"))
    }
}

/// Looks at a starting child once per accept slice and judges it with the one start judge (ADR 0031): never a wall clock. Pure
/// apart from what it is handed, so a table of readings tests it.
pub(crate) struct StartLook {
    judge: StartJudge,
    looks: u32,
}

impl StartLook {
    /// A judge for `what`: idle after `idle` without CPU, spinning after `spin` of CPU, the hang guard when it cannot be observed.
    pub(crate) fn new(what: &str, idle: Duration, spin: Duration) -> StartLook {
        let patience = Patience {
            spin,
            idle,
            hang_guard: HANG_GUARD,
            note_after: 0,
            tick: ACCEPT_SLICE,
            cpu_every: START_CPU_EVERY,
        };
        StartLook {
            judge: StartJudge::new(patience, what),
            looks: 0,
        }
    }

    /// One look: `liveness` and the tree's CPU (`cpu`, called only on the CPU cadence). `Ok` goes on waiting; a stuck start is
    /// [`IpcError::Stalled`] with the judge's report, and one log line says the cause.
    pub(crate) fn look(
        &mut self,
        liveness: Liveness,
        cpu: impl FnOnce() -> Cpu,
    ) -> Result<(), IpcError> {
        let on_cadence = self.looks.is_multiple_of(START_CPU_EVERY);
        self.looks = self.looks.wrapping_add(1);
        let reading = Reading {
            liveness,
            ready: false,
            progress: 0,
            cpu: if on_cadence { cpu() } else { Cpu::NotRead },
        };
        match self.judge.observe(&reading) {
            StartState::Stalled(report) if report.cause.is_stuck() => {
                log::warn!(target: "paddock_ipc", "start stalled: {:?}: {}", report.cause, report.message);
                Err(IpcError::Stalled(report))
            }
            _ => Ok(()),
        }
    }
}

/// The CPU reading of the child's tree: `Unavailable` only when the child has no identity (gone) or the OS did not say.
fn cpu_of(child: Option<paddock_proc::ProcessId>) -> Cpu {
    child.map_or(Cpu::Unavailable, tree_cpu)
}

/// The default spin limit: `min(idle x cores, max(2 x idle, 60 s))`. The judge sums CPU over the tree's threads, so a healthy
/// multi-threaded start may use up to `idle` on every core (the CPU the old wall limit allowed); but a single-thread busy loop would
/// then run `idle x cores` (210 s at 15 s on 14 cores) before it is called stuck, so the allowance stops at 60 s (or twice `idle`
/// when that is longer).
fn default_spin(idle: Duration, cores: u32) -> Duration {
    let ceiling = idle.saturating_mul(2).max(Duration::from_secs(60));
    idle.saturating_mul(cores.max(1)).min(ceiling)
}

/// The cores this machine runs at once (1 when the OS does not say).
fn cores() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

/// The CPU time is read every this many looks (a look is one accept slice).
const START_CPU_EVERY: u32 = 5;

/// The host a launch listens on. The handshake of the connected child is bounded by the hang guard on the peer's clock, never by
/// the 10 s of a general host: a child that is busy or starved by a loaded machine is slow, not stalled, and its start is judged by
/// its progress ([`StartJudge`], in the accept loop), so a wall clock must not call it a timeout (ER-12).
fn start_host(spec: &ChildSpec) -> Result<Host, IpcError> {
    Ok(Host::listen(spec.limit, spec.protocol)?
        .named(spec.host_name.clone())
        .same_account_only()
        .clocked(spec.peer.clock.clone(), HANG_GUARD))
}

/// Starts the child of `spec`, writes its bootstrap, and waits for it to connect: until it exits, or makes no progress for
/// `spec.start_timeout` (its tree's CPU time and I/O, [`paddock_proc::hang`]), or the hang guard passes. The same judge is asked
/// while the connected child's hello is awaited, so only a child that never answers waits out the hang guard (300 s); a connection from
/// another process is refused at once. On any failure the child's tree is ended.
pub fn launch(spec: &ChildSpec, handler: Arc<dyn Handler>) -> Result<Child, IpcError> {
    let mut host = start_host(spec)?;
    let mut cmd = paddock_proc::command(&spec.program);
    if spec.clean_env {
        paddock_proc::clean_env(&mut cmd, KEPT_ENV);
    }
    if spec.lower_priority {
        paddock_proc::lower_priority(&mut cmd);
    }
    cmd.args(&spec.args)
        .envs(spec.envs.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(if spec.inherit_stderr {
            Stdio::inherit()
        } else {
            Stdio::null()
        });
    if let Some(dir) = &spec.current_dir {
        cmd.current_dir(dir);
    }
    let spawned = match spec.memory_limit {
        Some(limit) => {
            let cap = MemoryCap::new(limit, spec.peer.label.clone());
            Supervised::spawn_capped(
                cmd,
                if spec.memory_hard {
                    cap.hard_commit()
                } else {
                    cap
                },
            )
        }
        None => Supervised::spawn(cmd),
    };
    let mut process = spawned
        .map_err(|e| IpcError::Spawn(format!("{} could not be started ({e})", spec.peer.label)))?;
    if spec.lower_priority {
        process.lower_priority();
    }
    let pid = process
        .id()
        .ok_or_else(|| IpcError::Spawn(format!("{} exited at once", spec.peer.label)))?;
    let mut stdin = process.take_stdin();
    let bootstrap = Bootstrap {
        endpoint: host.endpoint().to_string(),
        token: host.token().to_hex(),
        max_frame: host.limit().get(),
        role: spec.role.clone(),
        extra: spec.extra.clone(),
    };
    let mut line = serde_json::to_string(&bootstrap).map_err(|e| IpcError::Spawn(e.to_string()))?;
    line.push('\n');
    let label = spec.peer.label.clone();
    let no_stdin = || Err(io::Error::from(io::ErrorKind::BrokenPipe));
    let written = stdin.as_mut().map_or_else(no_stdin, |s| {
        s.write_all(line.as_bytes()).and_then(|()| s.flush())
    });
    // On failure `process` is dropped, which ends its tree.
    written.map_err(|e| bootstrap_failure(&label, &e))?;
    let child_id = paddock_proc::ProcessId::of(pid);
    let mut look = StartLook::new(
        &label,
        spec.start_timeout,
        spec.start_spin
            .unwrap_or_else(|| default_spin(spec.start_timeout, cores())),
    );
    // The deadlines are only the hang guard, on the peer's clock like the rest of the launch: a start ends by the child's exit or
    // by the judge's word that it is stuck (a paused child waits). The same judge is asked while the child's hello is awaited
    // after it connected, so a child that stalls there is called so within the limit.
    let connected = std::sync::atomic::AtomicBool::new(false);
    let mut judge = || {
        if !process.is_running() {
            let phase = if connected.load(std::sync::atomic::Ordering::SeqCst) {
                "its hello"
            } else {
                "it connected"
            };
            return Err(IpcError::Spawn(format!("{label} exited before {phase}")));
        }
        let liveness = child_id.map_or(Liveness::Running, |id| liveness_of(id, None));
        look.look(liveness, || cpu_of(child_id))
    };
    let (stream, os_pid) = host
        .accept_stream_on(&spec.peer.clock, HANG_GUARD, &mut judge)
        .map_err(|e| match e {
            IpcError::Timeout => IpcError::Spawn(format!(
                "{label} did not connect within {} s",
                HANG_GUARD.as_secs()
            )),
            e => e,
        })?;
    connected.store(true, std::sync::atomic::Ordering::SeqCst);
    let conn = host
        .authenticator()
        .authenticate_judged(stream, os_pid, Some(pid), &mut judge)
        .map_err(|e| match e {
            IpcError::Timeout => IpcError::Spawn(format!(
                "{label} connected but sent no hello within {} s",
                HANG_GUARD.as_secs()
            )),
            e => e,
        })?;
    let peer = Peer::start(conn, handler, spec.peer.clone())?;
    Ok(Child {
        process: Mutex::new(process),
        stdin: Mutex::new(stdin),
        status: Mutex::new(None),
        clock: spec.peer.clock.clone(),
        pid,
        peer,
        _host: host,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::StallCause;

    fn message(e: IpcError) -> String {
        match e {
            IpcError::Spawn(m) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_cpu_of_a_live_process_is_read_not_unavailable() {
        let me = paddock_proc::ProcessId::of(std::process::id());
        assert!(
            matches!(cpu_of(me), Cpu::Used(_)),
            "the reading of this very process: {:?}",
            cpu_of(me)
        );
        assert_eq!(cpu_of(None), Cpu::Unavailable);
    }

    #[test]
    fn the_default_spin_is_the_idle_limit_on_every_core() {
        assert_eq!(default_spin(S(15), 1), S(15));
        assert_eq!(default_spin(S(15), 2), S(30));
        assert_eq!(default_spin(S(15), 8), S(60), "capped at 60 s");
        assert_eq!(default_spin(S(15), 14), S(60));
        assert_eq!(default_spin(S(5), 14), S(60), "70 s of cores, capped");
        assert_eq!(default_spin(S(5), 4), S(20));
        assert_eq!(
            default_spin(S(100), 14),
            S(200),
            "twice a long idle limit when that is longer"
        );
        assert_eq!(default_spin(S(15), 0), S(15), "no core count is one core");
        assert!(cores() >= 1);
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    /// The first stuck cause (and its look) of a start looked at once per accept slice for `looks`.
    fn ending(
        idle: u64,
        spin: u64,
        looks: u32,
        cpu: impl Fn(u32) -> Cpu,
        live: impl Fn(u32) -> Liveness,
    ) -> Option<(u32, StallCause)> {
        let mut l = StartLook::new("the child", S(idle), S(spin));
        (0..looks).find_map(|n| match l.look(live(n), || cpu(n)) {
            Err(IpcError::Stalled(r)) => Some((n, r.cause)),
            Err(e) => panic!("{e:?}"),
            Ok(()) => None,
        })
    }

    /// Looks enough to pass the hang guard (300 s of 50 ms slices) and every limit below.
    const LONG: u32 = 8000;

    #[test]
    fn a_start_is_judged_by_cpu_never_by_a_wall_clock() {
        let run = |_| Liveness::Running;
        // No CPU for the idle limit: Idle. The first reading is only the baseline.
        let still = |_| Cpu::Used(S(1));
        assert!(matches!(
            ending(5, 100, LONG, still, run),
            Some((_, StallCause::Idle(_)))
        ));
        // Working, below the spin limit, for the whole span: never stuck, however long it takes.
        let slow = |n: u32| Cpu::Used(Duration::from_micros(u64::from(n) * 10));
        assert_eq!(ending(5, 100, LONG, slow, run), None);
        // Spinning: CPU above the spin limit without connecting.
        let hot = |n: u32| Cpu::Used(Duration::from_millis(u64::from(n) * 40));
        assert!(matches!(
            ending(5, 3, LONG, hot, run),
            Some((_, StallCause::Spinning(_)))
        ));
        // Not observable: not stuck before the hang guard, and the hang guard ends it (not measured is never a pass).
        let blind = |_| Cpu::Unavailable;
        assert!(matches!(
            ending(5, 100, LONG, blind, run),
            Some((_, StallCause::Hung(_)))
        ));
        // Paused (SIGSTOP, App Tamer): it waits, whatever the CPU says.
        assert_eq!(ending(5, 100, LONG, still, |_| Liveness::Paused), None);
    }

    #[test]
    fn a_stalled_start_is_its_own_typed_error_that_says_the_cause() {
        let mut l = StartLook::new("the child", S(1), S(100));
        let e = (0..LONG)
            .find_map(|_| l.look(Liveness::Running, || Cpu::Used(S(1))).err())
            .expect("it stalls");
        assert!(
            matches!(&e, IpcError::Stalled(r) if matches!(r.cause, StallCause::Idle(_))),
            "{e:?}"
        );
        assert!(e.to_string().contains("done nothing"), "{e}");
    }

    #[test]
    fn a_child_that_exits_before_the_bootstrap_reads_like_one_that_exits_before_it_connects() {
        let pipe = io::Error::from(io::ErrorKind::BrokenPipe);
        let m = message(bootstrap_failure("plugin \"exit\"", &pipe));
        assert!(m.contains("exited before it connected"), "{m}");
        assert!(
            m.contains(&pipe.to_string()),
            "the OS error stays in the message: {m}"
        );
    }

    #[test]
    fn another_write_error_is_not_called_an_exit() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let m = message(bootstrap_failure("p", &denied));
        assert!(m.contains("did not take its bootstrap"), "{m}");
        assert!(!m.contains("exited"), "{m}");
    }

    /// What the launch's handshake tests share: a host on a fake clock, a client that connected and says nothing, and the
    /// authenticator that waits for its hello.
    struct Silent {
        clock: paddock_jobs::time::FakeClock,
        auth: crate::handshake::Authenticator,
        stream: Option<crate::endpoint::Stream>,
        held: Option<crate::endpoint::Stream>,
    }

    fn silent_child() -> Silent {
        use crate::endpoint::Stream;
        let clock = paddock_jobs::time::FakeClock::new();
        let mut spec = ChildSpec::new("unused", "the test child");
        spec.peer.clock = Arc::new(clock.clone());
        let mut host = start_host(&spec).unwrap();
        let client = Stream::connect(host.endpoint(), HANG_GUARD).unwrap();
        let (accepted, _) = host.accept_raw(HANG_GUARD).unwrap();
        Silent {
            clock,
            auth: host.authenticator(),
            stream: Some(accepted),
            held: Some(client),
        }
    }

    /// A child that connected and is slow to say hello (a loaded machine) is not timed out at the general handshake limit.
    #[test]
    fn a_connected_child_is_not_timed_out_at_the_general_handshake_limit() {
        use crate::handshake::HANDSHAKE_TIMEOUT;
        let mut c = silent_child();
        let (looked_tx, looked) = std::sync::mpsc::channel();
        let (auth, stream) = (c.auth.clone(), c.stream.take().unwrap());
        let ended = std::thread::spawn(move || {
            auth.authenticate_judged(stream, None, None, &mut move || {
                let _ = looked_tx.send(());
                Ok(())
            })
            .map(drop)
        });
        assert!(
            c.clock.wait_for_started(1, HANG_GUARD),
            "the hello wait started"
        );
        c.clock.advance(HANDSHAKE_TIMEOUT * 3);
        // The first slice ended and was judged; the wait goes on in the next slice, due at 50 ms past now, not at 10 s.
        looked.recv_timeout(HANG_GUARD).unwrap();
        // Waits on in its next slice, or (the old limit) is already over: read from state, so the old code is red at the assertion.
        assert!(paddock_testkit::poll_until_within(HANG_GUARD, || {
            c.clock.waits_started() >= 2 || ended.is_finished()
        }));
        assert_eq!(
            c.clock.pending(),
            1,
            "the hello wait is not due at the general limit"
        );
        drop(c.held.take());
        let ended = ended.join().unwrap();
        assert!(!matches!(ended, Err(IpcError::Timeout)), "{ended:?}");
    }

    /// A child that stalls after it connected is called so within the limit, by the same judge, between slices of the hello wait.
    #[test]
    fn a_stall_while_the_hello_is_awaited_ends_the_handshake_with_the_judges_word() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let mut c = silent_child();
        let stalled = Arc::new(AtomicBool::new(false));
        let (looked_tx, looked) = std::sync::mpsc::channel();
        let (auth, stream, flag) = (c.auth.clone(), c.stream.take().unwrap(), stalled.clone());
        let ended = std::thread::spawn(move || {
            auth.authenticate_judged(stream, None, None, &mut move || {
                let stall = flag.load(Ordering::SeqCst);
                let _ = looked_tx.send(());
                if stall {
                    Err(IpcError::Spawn("stalled".into()))
                } else {
                    Ok(())
                }
            })
            .map(drop)
        });
        assert!(c.clock.wait_for_started(1, HANG_GUARD));
        c.clock.advance(ACCEPT_SLICE);
        looked.recv_timeout(HANG_GUARD).unwrap();
        stalled.store(true, Ordering::SeqCst);
        assert!(c.clock.wait_for_started(2, HANG_GUARD));
        c.clock.advance(ACCEPT_SLICE);
        assert_eq!(
            ended.join().unwrap(),
            Err(IpcError::Spawn("stalled".into()))
        );
        assert_eq!(
            c.clock.pending(),
            0,
            "ended at the judge's word, far from any limit"
        );
    }

    /// A connection the OS says is not the started process is refused before the hello wait starts.
    #[test]
    fn a_connection_from_another_process_is_refused_before_the_hello_wait() {
        let mut c = silent_child();
        let (auth, stream) = (c.auth.clone(), c.stream.take().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = auth
                .authenticate_judged(stream, Some(1), Some(2), &mut || Ok(()))
                .map(drop);
            let _ = tx.send(r);
        });
        // A refusal needs no clock: it comes at once. Code that waits for the hello first starts a wait instead.
        let mut result = None;
        assert!(paddock_testkit::poll_until_within(HANG_GUARD, || {
            result = rx.try_recv().ok();
            result.is_some() || c.clock.waits_started() >= 1
        }));
        assert_eq!(c.clock.waits_started(), 0, "no wait was started");
        let r = result.expect("refused before any hello wait");
        assert!(matches!(r, Err(IpcError::Auth(_))), "{r:?}");
    }
}
