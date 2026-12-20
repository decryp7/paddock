//! The compile probe and the proof that a server is stuck (decision 815 of 2026-12-20).
//!
//! A server that accepts a connection can still be stuck: on 2026-12-20 the machine's server (0.20.1) took connections, used 0% CPU and
//! compiled nothing, while the shim only tested that the port accepts (docs/lessons.md, "A stuck sccache server held every build again").
//! So [`check`] sends one tiny real compile through the server with a time limit before a build; a server that does not answer is
//! never waited for (the build runs without the cache) and is only ever restarted when [`judge`] has ALL of: two compiles in a row got no
//! answer, nothing else moves through the server (children, CPU of the verified server process, the request counter), and it is our
//! server. A slow, busy, mismatched, foreign or newer server is never touched. The restart itself is `restart_with`'s, the one place that
//! stops the server.

use super::{Look, Server, compile_requests, error_log};
use paddock_proc::{ProcessId, Terminated};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest a test compile may take before the server counts as not answering. Measured (docs/benchmarks.md, "sccache stuck probe"):
/// a cache-missing compile of the probe takes 0.08 to 0.85 s through a local server on a 14-core machine at load average 78, and a server
/// whose second level does not answer needs 10.04 s (the connect time-out) at its start; 20 s is twice the longest wait a slow server was
/// measured to take, so a slow or busy one answers inside it.
pub(super) const PROBE_LIMIT: Duration = Duration::from_secs(20);
/// Longest a statistics request may take when the counter is read as evidence (a healthy server answers in well under a second).
pub(super) const STATS_LIMIT: Duration = Duration::from_secs(10);
/// How long the request counter is watched after the second probe.
pub(super) const COUNTER_WINDOW: Duration = Duration::from_secs(2);
/// The most CPU time the server's process may use over both probes and still count as not moving.
pub(super) const CPU_QUIET: Duration = Duration::from_millis(250);
/// The least time between two restarts of a stuck server: a server that is stuck again at once has another cause, and a loop of restarts
/// would cut every build.
pub(super) const MIN_RESTART_GAP: Duration = Duration::from_secs(30 * 60);
/// A probe that was answered is not repeated for this long by the same server.
pub(super) const PROBE_REUSE: Duration = Duration::from_secs(30);
/// How long the shim runs compiles without the cache after a probe got no answer (the shim reads the file's age, `find -mmin -10`).
pub(super) const BYPASS_MINUTES: u32 = 10;
/// How long a stuck server gets to end after the polite request before it is killed.
pub(super) const END_GRACE: Duration = Duration::from_secs(5);
/// The most saved states kept (each folder is bounded, [`SAVED_BYTES`] a file).
const KEEP_STATES: usize = 5;
/// The most bytes of one saved file.
const SAVED_BYTES: usize = 256 * 1024;
/// The event file is moved aside when it grows past this.
const EVENTS_LIMIT: u64 = 1024 * 1024;

/// The times that decide stuck from slow; the real ones are the constants above, tests give short ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub probe: Duration,
    pub stats: Duration,
    pub window: Duration,
    pub cpu_quiet: Duration,
    pub gap: Duration,
    pub reuse: Duration,
    pub grace: Duration,
}

impl Limits {
    /// The measured limits.
    pub(super) const fn real() -> Limits {
        Limits {
            probe: PROBE_LIMIT,
            stats: STATS_LIMIT,
            window: COUNTER_WINDOW,
            cpu_quiet: CPU_QUIET,
            gap: MIN_RESTART_GAP,
            reuse: PROBE_REUSE,
            grace: END_GRACE,
        }
    }
}

/// What the check asks of the operating system about the server's process: the real one, or a recorder in a test (a test never ends a
/// process it did not start).
pub(super) trait Procs {
    /// The process that listens on `port`, by identity (pid and start time).
    fn listener(&self, port: u16) -> Option<ProcessId>;
    /// The CPU time the process and its children have used so far.
    fn cpu(&self, id: ProcessId) -> Option<Duration>;
    /// Asks the process to stop and ends it after `grace`, only while its pid still belongs to it.
    fn end(&self, id: ProcessId, grace: Duration) -> Terminated;
}

/// [`Procs`] on this machine, through `paddock_proc` (a pid is never signalled without its start time).
pub(super) struct RealProcs;

impl Procs for RealProcs {
    fn listener(&self, port: u16) -> Option<ProcessId> {
        super::listener_pid(port)?.parse::<u32>().ok().and_then(ProcessId::of)
    }

    fn cpu(&self, id: ProcessId) -> Option<Duration> {
        paddock_proc::tree_cpu_time(id)
    }

    fn end(&self, id: ProcessId, grace: Duration) -> Terminated {
        paddock_proc::terminate(id, grace)
    }
}

/// One test compile.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Probe {
    /// The server answered (the compile ended, well or badly) after this many seconds.
    Answered(f64),
    /// Nothing came back within the limit.
    Unanswered,
    /// The probe could not look (no `rustc`, no folder): neither healthy nor stuck (ER-33).
    NotMeasured(String),
}

/// Whether anything moves through the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moving {
    /// It does.
    Yes,
    /// It does not.
    No,
    /// It could not be told.
    Unknown,
}

/// The request counter over the probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Counter {
    /// It moved by more than the probes themselves, or between two readings: other builds use the server.
    Moved,
    /// It did not move.
    Still,
    /// The statistics request itself got no answer within its limit.
    Silent,
    /// It could not be read for another reason.
    Unreadable,
}

/// Everything [`judge`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Evidence {
    /// Test compiles in a row that got no answer.
    pub unanswered: u32,
    /// The listener is a sccache binary of this tool's home, and this tool may touch it (not a newer one's).
    pub ours: bool,
    /// The listener has a child process (a compile it started).
    pub children: Moving,
    /// The server's process used CPU.
    pub cpu: Moving,
    /// The request counter.
    pub counter: Counter,
    /// The verified identity of the listener.
    pub identified: bool,
}

/// What the evidence says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Proven stuck.
    Stuck,
    /// Not proven, with the reason; the server is left alone.
    NotProven(String),
}

/// The proof of "stuck": all of its conditions, and a reason for the first that fails (a server is never stopped on a guess).
pub(super) fn judge(e: &Evidence) -> Verdict {
    let no = |why: &str| Verdict::NotProven(why.to_string());
    if e.unanswered < 2 {
        return no("fewer than two test compiles in a row went unanswered");
    }
    if !e.ours {
        return no("it is not our server (or a newer tool set it up)");
    }
    if !e.identified {
        return no("the process that listens could not be identified");
    }
    match e.children {
        Moving::Yes => return no("it has a child process, so a compile runs through it (busy)"),
        Moving::Unknown => return no("its child processes could not be read"),
        Moving::No => {}
    }
    match e.cpu {
        Moving::Yes => return no("its process uses CPU (busy)"),
        Moving::Unknown => return no("its CPU use could not be read"),
        Moving::No => {}
    }
    match e.counter {
        Counter::Moved => no("its request counter moves (other builds use it)"),
        Counter::Unreadable => no("its request counter could not be read"),
        Counter::Still | Counter::Silent => Verdict::Stuck,
    }
}

/// How the request counter moved: `before` and `after` are the readings around the probes, `later` one a window after `after`, `probes`
/// the requests the probes themselves may have added.
pub(super) fn counter_moved(before: Option<u64>, after: Option<u64>, later: Option<u64>, probes: u64) -> Counter {
    match (before, after, later) {
        (Some(b), Some(a), Some(l)) if l != a || l.saturating_sub(b) > probes => Counter::Moved,
        (Some(_), Some(_), Some(_)) => Counter::Still,
        _ => Counter::Unreadable,
    }
}

/// A server proven stuck: the identity it was proven by and the evidence (the restart acts on this process and no other).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Proof {
    pub id: ProcessId,
    pub evidence: Evidence,
}

/// The request counter before the probes (the evidence compares it with the readings after them).
pub(super) fn baseline(server: &Server<'_>, env: &HashMap<String, String>, limit: Duration) -> Option<u64> {
    read_counter(server, env, limit).ok()
}

/// What [`check`] found.
#[derive(Debug)]
pub(super) enum Checked {
    /// The server answered a test compile.
    Healthy,
    /// The probe could not look.
    NotMeasured(String),
    /// The first compile got no answer and the second did: slow, not stuck.
    Slow(f64),
    /// Two compiles got no answer; the evidence says what that means.
    Unanswered {
        verdict: Verdict,
        evidence: Evidence,
        id: Option<ProcessId>,
    },
}

/// One structured event in `<run>/events.jsonl`: one JSON object a line, bounded (the file is moved aside past [`EVENTS_LIMIT`]). Never an
/// environment or a credential.
pub(super) fn event(run: &Path, name: &str, fields: serde_json::Value) {
    use std::io::Write;
    let file = run.join("events.jsonl");
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > EVENTS_LIMIT) {
        let _ = std::fs::rename(&file, run.join("events.jsonl.1"));
    }
    let mut line = serde_json::json!({ "at": jiff::Timestamp::now().to_string(), "pid": std::process::id(), "event": name });
    if let (Some(into), Some(from)) = (line.as_object_mut(), fields.as_object()) {
        into.extend(from.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{line}");
    }
}

fn bypass_file(run: &Path) -> PathBuf {
    run.join("bypass")
}

/// The shim runs compiles without the cache for [`BYPASS_MINUTES`] (builds that no tool of ours started read this file, never the
/// environment).
pub(super) fn set_bypass(run: &Path) {
    let _ = std::fs::write(bypass_file(run), format!("{}\n", jiff::Timestamp::now()));
}

/// The server answers again: the shim uses it.
pub(super) fn clear_bypass(run: &Path) {
    let _ = std::fs::remove_file(bypass_file(run));
}

fn ok_file(run: &Path) -> PathBuf {
    run.join("probe-ok")
}

/// Whether this server (by identity) answered a probe within `reuse`: nothing runs twice for one input.
fn answered_lately(run: &Path, id: Option<ProcessId>, reuse: Duration) -> bool {
    let Some(id) = id else { return false };
    let fresh = std::fs::metadata(ok_file(run))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < reuse);
    fresh && std::fs::read_to_string(ok_file(run)).is_ok_and(|t| t.trim() == format!("{id:?}"))
}

/// One test compile through the server on this call's port, with `limit`.
fn probe_once(server: &Server<'_>, env: &HashMap<String, String>, cwd: Option<&Path>, limit: Duration, n: u32) -> Probe {
    use crate::ci_tool::ToolCall;
    let dir = server.run.join("probe");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Probe::NotMeasured(format!("cannot make {}: {e}", dir.display()));
    }
    // A new text every time, so the compile misses the cache and goes the whole way (the compiler is started by the server).
    let source = dir.join(format!("probe-{}-{n}.rs", std::process::id()));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    if let Err(e) = std::fs::write(&source, format!("// {nanos}\npub fn paddock_sccache_probe() {{}}\n")) {
        return Probe::NotMeasured(format!("cannot write {}: {e}", source.display()));
    }
    let here = cwd.map_or_else(|| server.run.to_path_buf(), Path::to_path_buf);
    let sink = &mut std::io::sink();
    // The compiler itself must answer first, or a slow `rustup` would be read as a silent server.
    let compiler = ToolCall::new("rustc")
        .args(["-vV"])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .cwd(here.clone())
        .timeout(Duration::from_secs(10))
        .run(env, sink);
    let seen = match compiler {
        Ok(r) if r.success => Ok(()),
        Ok(r) => Err(format!("`rustc -vV` failed ({})", r.how)),
        Err(e) => Err(format!("`rustc -vV` could not run: {e}")),
    };
    if let Err(why) = seen {
        let _ = std::fs::remove_file(&source);
        return Probe::NotMeasured(why);
    }
    let started = std::time::Instant::now();
    let ran = ToolCall::new(server.bin.to_string_lossy())
        .args([
            "rustc",
            "--crate-name",
            "paddock_sccache_probe",
            "--crate-type",
            "lib",
            "--emit=metadata",
            "--out-dir",
        ])
        .args([dir.to_string_lossy().to_string(), source.to_string_lossy().to_string()])
        .pass(["SCCACHE_SERVER_PORT"])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("TMPDIR", server.run.to_string_lossy())
        .cwd(here)
        .timeout(limit)
        .run(env, sink);
    let secs = started.elapsed().as_secs_f64();
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(dir.join("libpaddock_sccache_probe.rmeta"));
    match ran {
        Ok(r) if r.how.starts_with("timed out") => Probe::Unanswered,
        Ok(_) => Probe::Answered(secs),
        Err(e) => Probe::NotMeasured(format!("the probe could not run: {e}")),
    }
}

/// The request counter, read with the statistics limit: `Err(true)` when the request itself got no answer.
fn read_counter(server: &Server<'_>, env: &HashMap<String, String>, limit: Duration) -> Result<u64, bool> {
    match server.call("--show-adv-stats").timeout(limit).run(env, &mut std::io::sink()) {
        Ok(r) if r.success => compile_requests(&r.stdout).ok_or(false),
        Ok(r) => Err(r.how.starts_with("timed out")),
        Err(_) => Err(false),
    }
}

/// The probe, as a build's preparation runs it: one test compile; when it gets no answer a second one, and then the evidence. `requests` is
/// the counter the caller already read from the server's statistics (the first reading, taken before the probes), `ours` whether the
/// listener is our program and nothing newer set it up.
pub(super) fn check(
    server: &Server<'_>,
    env: &HashMap<String, String>,
    look: &Look<'_>,
    port: u16,
    cwd: Option<&Path>,
    requests: Option<u64>,
    ours: bool,
) -> Checked {
    let lim = &look.limits;
    let id = look.procs.listener(port);
    if answered_lately(server.run, id, lim.reuse) {
        return Checked::Healthy;
    }
    let cpu_before = id.and_then(|i| look.procs.cpu(i));
    let first = probe_once(server, env, cwd, lim.probe, 1);
    match first {
        Probe::NotMeasured(why) => return Checked::NotMeasured(why),
        Probe::Answered(secs) => {
            if let Some(i) = id {
                let _ = std::fs::write(ok_file(server.run), format!("{i:?}\n"));
            }
            event(server.run, "probe-answered", serde_json::json!({ "port": port, "secs": secs }));
            return Checked::Healthy;
        }
        Probe::Unanswered => {}
    }
    event(
        server.run,
        "probe-failed",
        serde_json::json!({ "port": port, "try": 1, "limit_secs": lim.probe.as_secs_f64() }),
    );
    match probe_once(server, env, cwd, lim.probe, 2) {
        Probe::NotMeasured(why) => return Checked::NotMeasured(why),
        Probe::Answered(secs) => {
            event(server.run, "probe-slow", serde_json::json!({ "port": port, "secs": secs }));
            return Checked::Slow(secs);
        }
        Probe::Unanswered => {}
    }
    event(
        server.run,
        "probe-failed",
        serde_json::json!({ "port": port, "try": 2, "limit_secs": lim.probe.as_secs_f64() }),
    );
    // Nothing else may move through the server between the first request and now.
    let after = read_counter(server, env, lim.stats);
    std::thread::sleep(lim.window);
    let later = read_counter(server, env, lim.stats);
    let counter = match (&after, &later) {
        (Err(true), _) | (_, Err(true)) => Counter::Silent,
        (Ok(a), Ok(l)) => counter_moved(requests, Some(*a), Some(*l), 2),
        _ => Counter::Unreadable,
    };
    let cpu = match (id.and_then(|i| look.procs.cpu(i)), cpu_before) {
        (Some(now), Some(before)) => {
            if now.saturating_sub(before) > lim.cpu_quiet {
                Moving::Yes
            } else {
                Moving::No
            }
        }
        _ => Moving::Unknown,
    };
    let children = if (look.has_children)(port) { Moving::Yes } else { Moving::No };
    let evidence = Evidence {
        unanswered: 2,
        ours,
        children,
        cpu,
        counter,
        identified: id.is_some(),
    };
    let verdict = judge(&evidence);
    event(
        server.run,
        "stuck-assessed",
        serde_json::json!({ "port": port, "stuck": verdict == Verdict::Stuck, "evidence": format!("{evidence:?}"),
            "why_not": match &verdict { Verdict::NotProven(w) => w.as_str(), Verdict::Stuck => "" } }),
    );
    Checked::Unanswered { verdict, evidence, id }
}

/// Whether `exe` is the installed, main-built tool: it lives under `<home>/bin`, or is a hold of such an entry (`<home>/held/<entry>/...`).
pub(super) fn is_installed_tool(home: &Path, exe: &Path) -> bool {
    if exe.starts_with(home.join("bin")) {
        return true;
    }
    exe.strip_prefix(home.join("held"))
        .ok()
        .and_then(|rest| rest.components().next())
        .is_some_and(|entry| home.join("bin").join(entry).is_dir())
}

/// The installed tool a person can run: the newest entry of `<home>/bin` that holds a `paddock-dev`.
pub(super) fn installed_tool_hint(home: &Path) -> Option<PathBuf> {
    let program = crate::tool_cache::exe("paddock-dev");
    std::fs::read_dir(home.join("bin"))
        .ok()?
        .flatten()
        .map(|e| e.path().join(&program))
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

fn restart_stamp(run: &Path) -> PathBuf {
    run.join("last-stuck-restart")
}

/// Whether a stuck restart was made less than `gap` ago.
pub(super) fn restarted_lately(run: &Path, gap: Duration) -> Option<Duration> {
    let age = std::fs::metadata(restart_stamp(run))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())?;
    (age < gap).then_some(age)
}

/// Records that a stuck restart is being made now.
pub(super) fn note_restart(run: &Path) {
    let _ = std::fs::write(restart_stamp(run), format!("{}\n", jiff::Timestamp::now()));
}

/// Saves what a stuck server looks like before it is ended, in a new folder of `run`: its sample (the platform's own tool), its sockets,
/// the tail of its log and a summary. Bounded ([`SAVED_BYTES`] a file, the newest [`KEEP_STATES`] folders), and never the environment or
/// the credentials: only what the tools below print about a process. Returns the folder.
pub(super) fn save_state(run: &Path, id: ProcessId, port: u16, evidence: &Evidence) -> std::io::Result<PathBuf> {
    let stamp = jiff::Timestamp::now().as_second();
    let dir = run.join(format!("stuck-{stamp}-{}", id.pid()));
    std::fs::create_dir_all(&dir)?;
    let save = |name: &str, text: String| {
        let mut t = text;
        if t.len() > SAVED_BYTES {
            let mut cut = SAVED_BYTES;
            while !t.is_char_boundary(cut) {
                cut -= 1;
            }
            t.truncate(cut);
        }
        let _ = std::fs::write(dir.join(name), t);
    };
    save(
        "summary.txt",
        format!(
            "pid {}\nport {port}\nevidence {evidence:?}\nsaved {}\n",
            id.pid(),
            jiff::Timestamp::now()
        ),
    );
    let pid = id.pid().to_string();
    let bounded = |program: &str, args: &[&str]| -> String {
        if cfg!(windows) {
            return format!("{program}: not available on this OS\n");
        }
        let mut cmd = paddock_proc::command(program);
        cmd.args(args);
        match paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(Duration::from_secs(20)).max_output(SAVED_BYTES)) {
            Ok(o) => o.stdout_text(),
            Err(e) => format!("{program}: could not run: {e}\n"),
        }
    };
    if cfg!(target_os = "macos") {
        save("sample.txt", bounded("sample", &[&pid, "1"]));
    } else {
        save("threads.txt", thread_states(&pid));
    }
    save("sockets.txt", bounded("lsof", &["-nP", "-a", "-p", &pid, "-i"]));
    save(
        "server-log-tail.txt",
        crate::ci_tool::read_tail(&error_log(run), SAVED_BYTES as u64),
    );
    prune_states(run);
    Ok(dir)
}

/// Linux: each thread's name, state and the kernel function it waits in (`/proc/<pid>/task/*`; never `environ`).
fn thread_states(pid: &str) -> String {
    let mut out = String::new();
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return "the thread list is not readable on this OS\n".into();
    };
    for t in tasks.flatten() {
        let read = |f: &str| std::fs::read_to_string(t.path().join(f)).unwrap_or_default().trim().to_string();
        let state = read("status")
            .lines()
            .find(|l| l.starts_with("State:"))
            .unwrap_or_default()
            .to_string();
        out.push_str(&format!(
            "{} {} {state} wchan={}\n",
            t.file_name().to_string_lossy(),
            read("comm"),
            read("wchan")
        ));
    }
    out
}

fn prune_states(run: &Path) {
    let Ok(rd) = std::fs::read_dir(run) else { return };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("stuck-")))
        .collect();
    dirs.sort();
    while dirs.len() > KEEP_STATES {
        let old = dirs.remove(0);
        // Only a folder inside the run folder, and only when nothing runs inside it.
        let _ = crate::safe_remove::remove(&old, std::slice::from_ref(&run.to_path_buf()));
    }
}

#[cfg(all(test, unix))]
mod tests;
