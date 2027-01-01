//! The compile probe (decision 815 of 2026-12-20).
//!
//! A server that accepts a connection can still answer nothing: on 2026-12-20 the machine's server took connections, used 0% CPU and
//! compiled nothing, while the shim only tested that the port accepts (docs/lessons.md, "A stuck sccache server held every build again").
//! So [`check`] sends one tiny real compile through the server with a time limit before a build. No answer within the limit: this build
//! runs without the cache, one warning names the next step, and a bypass file of the server's port tells the shim (and the next tool
//! start, which does not wait again) for [`BYPASS_MINUTES`]. A slow answer is an answer, and a test compile that waits behind a queue is
//! not a stuck server (the finished work between two statistics answers says which). Nothing here stops or restarts a server (the restart of
//! a proven-stuck server is a change of its own); a sccache client that finds none may start one, now with our settings.
//!
//! Known limit: a listener with a child process counts as busy, so a stuck server that holds a hung child is not given a bypass either (each
//! build then asks again and goes uncached); a person ends the hung child.

use super::{Look, Server};
use crate::log_text::or_warn;
use crate::look;
use crate::sccache_answer::Answer;
const fn at_most(shipped: std::time::Duration) -> std::time::Duration {
    shipped
}
use paddock_env::{There, there};
use paddock_proc::ProcessId;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest a test compile may take before the server counts as not answering. Measured (docs/benchmarks.md, "sccache stuck probe"): a
/// cache-missing compile takes 0.08 to 0.85 s through a local server at load average 80, but it makes several requests to the second level
/// one after the other, so a store that needs 7 s a request needs about 21 s, and a store that is down needs 10 s (its connect time-out)
/// at the server's start. 20 s is what a healthy server and a store of normal speed stay well inside; a slower store leads to a bypass
/// of [`BYPASS_MINUTES`], which ends nothing and is fine.
pub(super) const PROBE_LIMIT: Duration = Duration::from_secs(20);
/// Longest a statistics request may take (a healthy server answers in well under a second).
pub(super) const STATS_LIMIT: Duration = Duration::from_secs(10);
/// How long a bypass lasts: the shim and every tool start run without the cache that long, unless the server is restarted by hand.
pub(super) const BYPASS_MINUTES: u32 = 10;
/// How long lies between the two statistics answers ([`Limits::window`]).
pub(super) const COUNTER_WINDOW: Duration = Duration::from_secs(2);
/// A probe that was answered is not repeated for this long by the same server.
pub(super) const PROBE_REUSE: Duration = Duration::from_secs(30);
/// The event file is moved aside when it grows past this.
const EVENTS_LIMIT: u64 = 1024 * 1024;

/// The client variable that makes a client run the compiler itself when it cannot reach the server (`paddock_ci_config` `CLIENT_ENV`).
/// Measured 2026-12-20 with the 0.22.0 client on `SCCACHE_SERVER_PORT=0` (connect fails with os error 49, EADDRNOTAVAIL, the error of the
/// builds that failed under load): without the variable exit 2 `sccache: error: Can't assign requested address (os error 49)`, with it exit 0
/// `sccache: warning: failed to connect to or start server, compiling locally instead: ...`.
const CLIENT_FALLBACK: &str = "SCCACHE_IGNORE_SERVER_IO_ERROR";

/// The times of the probe; the real ones are the constants above, tests give short ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub probe: Duration,
    pub stats: Duration,
    /// How long lies between the two statistics answers that tell a busy server from a stuck one.
    pub window: Duration,
    pub reuse: Duration,
}

impl Limits {
    /// The measured limits; in a build for tests each waits for a late answer ([`at_most`]).
    pub(super) const fn real() -> Limits {
        Limits {
            probe: at_most(PROBE_LIMIT),
            stats: at_most(STATS_LIMIT),
            window: COUNTER_WINDOW,
            reuse: PROBE_REUSE,
        }
    }
}

/// The process that listens on `port`, by identity (pid and start time); `None` when it cannot be told (Windows too).
pub(super) fn listener_id(port: u16) -> Option<ProcessId> {
    super::listener_pid(port)?.parse::<u32>().ok().and_then(ProcessId::of)
}

/// What [`check`] found.
#[derive(Debug, PartialEq)]
pub(super) enum Checked {
    /// The server answered a test compile (or answered one a moment ago).
    Healthy,
    /// The probe could not look (no `rustc`, no folder, the listener is not known or changed meanwhile): neither healthy nor silent (ER-33).
    NotMeasured(String),
    /// The test compile got no answer, but finished work (hits, misses, writes) moved between two statistics answers: the server is working
    /// through a queue. Only this build may go uncached; nothing is written for others.
    Busy,
    /// Nothing came back within the limit and nothing finished between two statistics answers (or they did not answer).
    Unanswered,
}

/// The finished work in a `--show-adv-stats` text: cache hits plus misses plus writes. Not `Compile requests`, which rises when a request
/// is taken in, also by a server that finishes nothing. `None` when no such line is there (not a statistics text).
pub(super) fn finished_work(text: &str) -> Option<u64> {
    let mut seen = false;
    let mut sum = 0u64;
    for line in text.lines() {
        let line = line.trim_start();
        for label in ["Cache hits", "Cache misses", "Cache writes"] {
            if let Some(rest) = line.strip_prefix(label)
                && rest.starts_with(' ')
                && let Some(n) = rest.split_whitespace().next().and_then(|t| t.parse::<u64>().ok())
            {
                seen = true;
                sum = sum.saturating_add(n);
            }
        }
    }
    seen.then_some(sum)
}

/// `Compile requests` of a statistics text (written to the event, never judged on).
fn requests_in(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.trim_start().strip_prefix("Compile requests ").and_then(|r| r.trim().parse().ok()))
}

/// One statistics answer: `(finished work, compile requests, seconds)`; `None` when no server answered within `limit`.
fn stats_once(server: &Server<'_>, env: &HashMap<String, String>, limit: Duration) -> Option<(u64, Option<u64>, f64)> {
    let t = std::time::Instant::now();
    let Answer::Numbers(said) = server.ask(env, Some(limit)) else {
        return None;
    };
    Some((finished_work(&said)?, requests_in(&said), t.elapsed().as_secs_f64()))
}

/// One structured event in `<run>/events.jsonl`: one JSON object a line, bounded (the file is moved aside past [`EVENTS_LIMIT`]). Never an
/// environment or a credential.
pub(super) fn event(run: &Path, name: &str, fields: serde_json::Value) {
    let file = run.join("events.jsonl");
    super::rotate_log(&file, EVENTS_LIMIT);
    let mut line = serde_json::json!({ "at": jiff::Timestamp::now().to_string(), "pid": std::process::id(), "event": name });
    if let (Some(into), Some(from)) = (line.as_object_mut(), fields.as_object()) {
        into.extend(from.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    crate::log_text::keep(&file, line);
}

fn bypass_file(run: &Path, port: &str) -> PathBuf {
    run.join(format!("bypass-{port}"))
}

/// The shim runs compiles without the cache for [`BYPASS_MINUTES`] (builds that no tool of ours started read this file, never the
/// environment), and says so once per window.
pub(super) fn set_bypass(run: &Path, port: &str) {
    look::done_with(&run.join(format!("bypass-{port}.said")));
    or_warn(
        std::fs::write(bypass_file(run, port), format!("{}\n", jiff::Timestamp::now())),
        "local-sccache: other builds are not told to go without the cache, so each of them asks the server that does not answer",
    );
}

/// The server answers again, or was started fresh: the shim and the tools use it.
pub(super) fn clear_bypass(run: &Path, port: &str) {
    look::done_with(&bypass_file(run, port));
    look::done_with(&run.join(format!("bypass-{port}.said")));
}

/// How old the bypass of this port is, when it is fresh (under [`BYPASS_MINUTES`]); a file dated in the future counts as none. So does one
/// that cannot be looked at: the server is asked again then, and a warning says why.
pub(super) fn bypass_age(run: &Path, port: &str) -> Option<Duration> {
    let file = bypass_file(run, port);
    let modified = match there(std::fs::metadata(&file).and_then(|m| m.modified())) {
        There::Yes(modified) => modified,
        There::No => return None,
        There::NotKnown(e) => {
            crate::log_text::eline(&format!("::warning::local-sccache: {} cannot be looked at: {e}", file.display()));
            return None;
        }
    };
    let age = std::time::SystemTime::now().duration_since(modified).ok()?;
    (age < Duration::from_secs(u64::from(BYPASS_MINUTES) * 60)).then_some(age)
}

fn ok_file(run: &Path) -> PathBuf {
    run.join("probe-ok")
}

/// Whether this server (by identity) answered a probe within `reuse`: nothing runs twice for one input.
fn answered_lately(run: &Path, id: ProcessId, reuse: Duration) -> bool {
    let file = ok_file(run);
    let written = std::fs::metadata(&file).and_then(|m| m.modified());
    // conformance: dropped-error — an answer that can't be told is none: the server is asked once more
    let fresh = written.is_ok_and(|t| t.elapsed().is_ok_and(|age| age < reuse));
    fresh && look::text(&file).is_some_and(|t| t.trim() == format!("{id:?}"))
}

/// One test compile through the server on this call's port, with `limit`, in the same environment the server was started with (so a server
/// that is gone at that moment and started by this very client gets our settings, never the defaults). `Ok(false)`: no answer in time.
fn probe_once(server: &Server<'_>, env: &HashMap<String, String>, cwd: Option<&Path>, limit: Duration) -> Result<bool, String> {
    use crate::ci_tool::ToolCall;
    let dir = server.run.join("probe");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    // A new text every time, so the compile misses the cache and goes the whole way (the compiler is started by the server).
    let source = dir.join(format!("probe-{}.rs", std::process::id()));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::fs::write(&source, format!("// {nanos}\npub fn paddock_sccache_probe() {{}}\n"))
        .map_err(|e| format!("cannot write {}: {e}", source.display()))?;
    let here = cwd.map_or_else(|| server.run.to_path_buf(), Path::to_path_buf);
    let sink = &mut std::io::sink();
    // The compiler itself must answer first, or a slow `rustup` would be read as a silent server.
    let compiler = ToolCall::new("rustc")
        .args(["-vV"])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .cwd(here.clone())
        .run(env, sink);
    let seen = match compiler {
        Ok(r) if r.success => Ok(()),
        Ok(r) => Err(format!("`rustc -vV` failed ({})", r.how)),
        Err(e) => Err(format!("`rustc -vV` could not run: {e}")),
    };
    if let Err(why) = seen {
        look::done_with(&source);
        return Err(why);
    }
    let ran = server
        .call("rustc")
        .args([
            "--crate-name",
            "paddock_sccache_probe",
            "--crate-type",
            "lib",
            "--emit=metadata",
            "--out-dir",
        ])
        .args([dir.to_string_lossy().to_string(), source.to_string_lossy().to_string()])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .cwd(here)
        // Without the fallback: a client that cannot reach the server would run the compiler itself and report a dead server as healthy.
        .without_own(CLIENT_FALLBACK)
        // clock: matter — only the cache is left out
        .timeout(limit)
        .run(env, sink);
    look::done_with(&source);
    look::done_with(&dir.join("libpaddock_sccache_probe.rmeta"));
    match ran {
        Ok(r) if r.gave_up => Ok(false),
        Ok(r) if r.success => Ok(true),
        // A compile that ended with an error is no answer about the server: not measured (ER-33), never healthy.
        Ok(r) => Err(format!(
            "the test compile failed ({}): {}",
            r.how,
            r.stderr.lines().last().unwrap_or("").trim()
        )),
        Err(e) => Err(format!("the probe could not run: {e}")),
    }
}

/// The probe, as a build's preparation runs it: one test compile through the server. An answer counts only when the listener is still the
/// process it was before the compile (a client that found no server starts one of its own and would answer for it).
pub(super) fn check(server: &Server<'_>, env: &HashMap<String, String>, look: &Look<'_>, port: u16, cwd: Option<&Path>) -> Checked {
    let Some(before) = (look.listener_id)(port) else {
        return Checked::NotMeasured("the process that listens could not be identified".into());
    };
    if answered_lately(server.run, before, look.limits.reuse) {
        return Checked::Healthy;
    }
    // The first statistics answer comes BEFORE the test compile: the whole probe window is then the span in which finished work is compared
    // (a few seconds would call a server with every slot busy on minutes-long compiles stuck).
    let first = stats_once(server, env, look.limits.stats);
    let first_at = std::time::Instant::now();
    let started = std::time::Instant::now();
    let answered = match probe_once(server, env, cwd, look.limits.probe) {
        Ok(a) => a,
        Err(why) => return Checked::NotMeasured(why),
    };
    let secs = started.elapsed().as_secs_f64();
    if !answered {
        // A queue is not a stuck server: the test compile waits behind the compiles in front of it (measured: 68 s behind 60 waiting clients
        // while statistics answered in 0.02 to 0.06 s). A listener with a child process is compiling (sccache runs each compile as a child),
        // and finished work between the answer before and the one after says the same.
        let children = (look.has_children)(port);
        let second = first.and_then(|_| {
            if let Some(rest) = look.limits.window.checked_sub(first_at.elapsed()) {
                std::thread::sleep(rest);
            }
            stats_once(server, env, look.limits.stats)
        });
        let mut fields = serde_json::json!({
            "port": port,
            "limit_secs": look.limits.probe.as_secs_f64(),
            "server_pid": before.pid(),
            "children": children,
            "requests_before": first.and_then(|f| f.1),
            "requests_after": second.and_then(|f| f.1),
            "stats_secs": second.or(first).map(|f| f.2),
        });
        return match (first, second) {
            (Some(a), Some(b)) if b.0 > a.0 => {
                fields["finished_before"] = a.0.into();
                fields["finished_after"] = b.0.into();
                event(server.run, "probe-busy", fields);
                Checked::Busy
            }
            _ if children => {
                event(server.run, "probe-busy", fields);
                Checked::Busy
            }
            _ => {
                event(server.run, "probe-failed", fields);
                Checked::Unanswered
            }
        };
    }
    if (look.listener_id)(port) != Some(before) {
        return Checked::NotMeasured("the listener changed while the probe ran".into());
    }
    or_warn(
        std::fs::write(ok_file(server.run), format!("{before:?}\n")),
        "local-sccache: that the server answered is not recorded, so the next build asks it again",
    );
    event(
        server.run,
        "probe-answered",
        serde_json::json!({ "port": port, "secs": secs, "server_pid": before.pid() }),
    );
    Checked::Healthy
}

#[cfg(all(test, unix))]
mod tests;
