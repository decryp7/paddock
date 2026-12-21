//! `./dev ci stress-load`: a stress run that shares the runner with the rest of the crate suite (decisions 848 and 851).
//!
//! `cargo nextest run --stress-count N -E <filter>` repeats the selection one iteration after the other, so a test that fails only when
//! the machine is busy runs alone on the runner and passes N of N (five late failures on 2026-12-22). The runner's own job runs the
//! whole suite in parallel; this command makes each repeat run beside the same suite:
//!
//! 1. build once (`nextest run --no-run`, with the workspace's build flags from its contract, as `ci nextest-args` prints them),
//! 2. start `copies` background loops, each running the rest of the suite (`not (<filter>)`, the workspace's own nextest `default`
//!    profile: its hang guard, no JUnit file, so the stress run's results file is the only one) pass after pass into `load-<k>.log`,
//! 3. wait until the first load is running tests (bounded), then run the stress selection as CI's test step does, its output on this
//!    process's own output (the `ci run-test` reader reads it unchanged),
//! 4. end the load, and say what the load was: the host's CPU busy share every 2 s, whether the load was alive in the samples, the
//!    passes it ran and the tests that failed in it (evidence of a flake, ER-12).
//!
//! The exit code is the stress run's own. A load that never ran is `not measured` (exit 6), never a green stress (ER-33).

use super::stress_load_config::{self as config, Group};
use paddock_proc::own::Owned;
use paddock_proc::scope::{Held, Scope};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The most copies of the suite that run beside the stress selection.
pub const MAX_COPIES: u8 = 2;
/// How often the host is read while the stress runs. A sampling interval, not a limit.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// How long the first load is waited for before it is running tests (ER-32: a bound on a wait, not a speed limit).
pub const LOAD_START_MAX: Duration = Duration::from_secs(600);
/// The share of the samples in which every load copy must be alive for the load to count as present.
pub const PRESENT_SHARE: f64 = 0.8;
/// The most logs of failing load passes kept for each copy (`load-<k>-pass-<n>.log`), and the most bytes kept of each.
pub const KEPT_PASS_LOGS: usize = 5;
/// See [`KEPT_PASS_LOGS`].
pub const KEPT_PASS_BYTES: usize = 4 << 20;
/// The JUnit report of the `ci` profile, from the workspace folder: the file the results step reads.
pub const STALE_REPORT: &str = "target/nextest/ci/junit.xml";
/// The prefix of every line this command writes that the `ci run-test` reader reads.
pub const PREFIX: &str = "stress-load:";

/// What to run.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The cargo program (tests give a stand-in).
    pub program: PathBuf,
    /// The Cargo workspace folder to run in.
    pub dir: PathBuf,
    /// The workspace's build flags (and `--config-file`), from its contract.
    pub flags: Vec<String>,
    /// The nextest filterset of the stress selection.
    pub filter: String,
    /// The iterations.
    pub stress: u32,
    /// How many copies of the rest of the suite run beside it (0 = none, today's shape).
    pub copies: u8,
    /// Where the load logs go.
    pub out: PathBuf,
}

/// The workspace's build flags and nextest config file, from its contract (`paddock.ci.json`: `nextestArgs`, `nextestConfig`): the ones
/// CI's leg of the workspace builds with, so a stress run builds the same way (ER-62; run 10955 built `crates` without `--all-features`).
pub fn flags(root: &Path, workspace: &str) -> Result<Vec<String>, String> {
    crate::ci_run::contract::nextest_args(root, workspace, true)
}

/// The arguments of the shared build.
pub fn build_args(p: &Plan) -> Vec<String> {
    let mut a: Vec<String> = ["nextest", "run", "--workspace"].map(String::from).to_vec();
    a.extend(p.flags.iter().cloned());
    a.extend(["--profile", "ci", "--locked", "--no-run"].map(String::from));
    a
}

/// The arguments of the stress selection: the line `run-test.yml` has always run (ER-62).
pub fn stress_args(p: &Plan) -> Vec<String> {
    let mut a: Vec<String> = ["nextest", "run", "--workspace"].map(String::from).to_vec();
    a.extend(p.flags.iter().cloned());
    a.extend(
        [
            "--profile",
            "ci",
            "--locked",
            "--retries",
            "0",
            "--no-fail-fast",
            "--no-tests=fail",
            "--success-output",
            "immediate",
            "--stress-count",
        ]
        .map(String::from),
    );
    a.push(p.stress.to_string());
    a.extend(["-E".to_string(), p.filter.clone()]);
    a
}

/// The arguments of one pass of the load: the tests `filter` names (see [`config::load_filter`]), with the workspace's `default` profile
/// (its hang guard; no JUnit file, so the stress run's report is the only one the results step finds).
pub fn load_args(p: &Plan, filter: &str) -> Vec<String> {
    let mut a: Vec<String> = ["nextest", "run", "--workspace"].map(String::from).to_vec();
    a.extend(p.flags.iter().cloned());
    a.extend(["--locked", "--retries", "0", "--no-fail-fast", "--no-tests=pass"].map(String::from));
    a.extend(["-E".to_string(), filter.to_string()]);
    a
}

/// The arguments that list the tests of `filter` (one per line), to see whether two filtersets share a test.
pub fn list_args(p: &Plan, filter: &str) -> Vec<String> {
    let mut a: Vec<String> = ["nextest", "list", "--workspace"].map(String::from).to_vec();
    a.extend(p.flags.iter().cloned());
    a.extend(["--locked", "--message-format", "oneline", "-E"].map(String::from));
    a.push(filter.to_string());
    a
}

/// The CPU busy share over the stress step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cpu {
    /// Samples taken.
    pub samples: usize,
    /// Their mean, in percent.
    pub mean: f64,
    /// Their 90th percentile, in percent.
    pub p90: f64,
}

/// The mean and the 90th percentile of `busy` (percent per sample); `None` without samples.
pub fn cpu_of(busy: &[f64]) -> Option<Cpu> {
    if busy.is_empty() {
        return None;
    }
    let mut v = busy.to_vec();
    v.sort_by(f64::total_cmp);
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let at = ((v.len() as f64) * 0.9).ceil() as usize;
    Some(Cpu {
        samples: v.len(),
        mean,
        p90: v[at.saturating_sub(1).min(v.len() - 1)],
    })
}

/// Whether the load was present: every copy alive in at least [`PRESENT_SHARE`] of the samples. No samples is not present.
pub fn present(alive_samples: usize, samples: usize) -> bool {
    samples > 0 && alive_samples as f64 >= PRESENT_SHARE * samples as f64
}

/// What the load did, shared between its threads.
#[derive(Default)]
struct LoadState {
    started: AtomicU32,
    completed: AtomicU32,
    /// The copies whose current or an earlier pass has printed `Starting <n> tests` with n above 0.
    running_tests: AtomicUsize,
    alive: AtomicUsize,
    /// CPU time (microseconds) the trees of each copy's passes have used, as far as they were seen.
    cpu: [AtomicU64; MAX_COPIES as usize],
    failed: Mutex<BTreeSet<String>>,
    error: Mutex<Option<String>>,
}

impl LoadState {
    fn fail(&self, why: String) {
        let mut e = self.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        e.get_or_insert(why);
    }
    fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}

/// `Starting <n> test(s)` of a nextest log: how many tests a pass runs; `None` before it has started them.
pub fn starting_count(log: &str) -> Option<u64> {
    let text = crate::log_text::plain(log);
    text.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix("Starting ")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty() && rest[digits.len()..].trim_start().starts_with("test")).then(|| digits.parse().ok())?
    })
}

/// Starts `args` of the plan's program as a child of `scope` (ADR 0119: the one way a process is started and ended), with the job's
/// credentials removed from its environment and, when given, its output in the files.
fn start(scope: &Scope, p: &Plan, args: &[String], to: Option<(File, File)>) -> std::io::Result<Held> {
    let mut cmd = paddock_proc::command(&p.program);
    cmd.args(args).current_dir(&p.dir).stdin(Stdio::null());
    if let Some((out, err)) = to {
        cmd.stdout(out).stderr(err);
    }
    for name in crate::ci_run::JOB_ENV_DROPPED {
        cmd.env_remove(name);
    }
    scope.start(cmd)
}

/// Waits for `held` to exit: its exit code, or `None` when it was ended because `stop` was set, the scope was cancelled or `tick` (called
/// about every 200 ms) asked for it. The pauses are polls of a flag, never a verdict on speed.
fn wait_exit(scope: &Scope, held: &mut Held, stop: &AtomicBool, mut tick: impl FnMut(&Held) -> bool) -> Option<i32> {
    loop {
        if let Some(s) = held.exit_status() {
            return Some(s.code().unwrap_or(1));
        }
        if stop.load(Ordering::Relaxed) || scope.is_cancelled() || tick(held) {
            held.end();
            return None;
        }
        held.wait(Duration::from_millis(200));
    }
}

/// Keeps the log of a pass that failed tests, cut to [`KEPT_PASS_BYTES`].
fn keep_pass_log(p: &Plan, k: u8, pass: u32, text: &str) {
    let mut end = text.len().min(KEPT_PASS_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let _ = std::fs::write(p.out.join(format!("load-{k}-pass-{pass}.log")), &text[..end]);
}

/// One copy of the load: passes of the rest of the suite until `stop`.
fn load_loop(scope: &Scope, k: u8, p: &Plan, filter: &str, stop: &AtomicBool, st: &LoadState) {
    let log = p.out.join(format!("load-{k}.log"));
    let (mut pass, mut kept) = (0u32, 0usize);
    // The gate counts a copy once, at its first pass that ran tests.
    let mut copy_counted = false;
    while !stop.load(Ordering::Relaxed) {
        pass += 1;
        let opened = File::create(&log).and_then(|f| f.try_clone().map(|c| (f, c)));
        let (file, err) = match opened {
            Ok(pair) => pair,
            Err(e) => return st.fail(format!("{} cannot be opened for the load: {e}", log.display())),
        };
        let mut held = match start(scope, p, &load_args(p, filter), Some((file, err))) {
            Ok(h) => h,
            Err(e) => return st.fail(format!("{} cannot start: {e}", p.program.display())),
        };
        st.started.fetch_add(1, Ordering::Relaxed);
        st.alive.fetch_add(1, Ordering::Relaxed);
        let (mut starting, mut last_cpu) = (None::<u64>, 0u64);
        let note_start = |starting: &mut Option<u64>, copy_counted: &mut bool| -> bool {
            if starting.is_none() {
                *starting = std::fs::read_to_string(&log).ok().and_then(|t| starting_count(&t));
            }
            match *starting {
                Some(0) => {
                    st.fail(format!(
                        "the rest of the suite is empty: load copy {k} printed `Starting 0 tests` (the selection covers the workspace); not measured"
                    ));
                    true
                }
                Some(_) if !*copy_counted => {
                    *copy_counted = true;
                    st.running_tests.fetch_add(1, Ordering::Relaxed);
                    false
                }
                _ => false,
            }
        };
        let code = wait_exit(scope, &mut held, stop, |h| {
            // The tree's own CPU time is what proves the copy works (a hung one stands still); only growth is added.
            if let Some(d) = h.process().and_then(paddock_proc::tree_cpu_time) {
                let us = u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
                if us > last_cpu {
                    st.cpu[usize::from(k) - 1].fetch_add(us - last_cpu, Ordering::Relaxed);
                }
                last_cpu = us;
            }
            note_start(&mut starting, &mut copy_counted)
        });
        st.alive.fetch_sub(1, Ordering::Relaxed);
        let Some(_code) = code else {
            // Ended by the stop, the cancel or an empty suite: the pass is not read.
            if st.error().is_some() {
                return;
            }
            break;
        };
        // A pass can end between two looks: its log still says whether it ran tests.
        if note_start(&mut starting, &mut copy_counted) {
            return;
        }
        if starting.is_none() {
            // The pass ended before any test started (a build or config error): say so and stop this copy, never spin.
            return st.fail(format!("load copy {k} ended before it ran a test; read {}", log.display()));
        }
        st.completed.fetch_add(1, Ordering::Relaxed);
        if let Ok(text) = std::fs::read_to_string(&log)
            && let Some(seen) = crate::nextest_log::seen(&text)
            && !seen.failed.is_empty()
        {
            st.failed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(seen.failed.into_iter().map(|t| format!("{t} (load copy {k}, pass {pass})")));
            if kept < KEPT_PASS_LOGS {
                kept += 1;
                keep_pass_log(p, k, pass, &text);
            }
        }
    }
}

/// Whether every copy has a pass running now. A copy between two passes is back within moments, so a miss is asked again a few times.
fn all_alive(st: &LoadState, copies: u8) -> bool {
    for _ in 0..10 {
        if st.alive.load(Ordering::Relaxed) >= usize::from(copies) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The result of a whole run.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The exit code of the command: the stress run's, 6 when the load was asked and did not run, the build's when it failed.
    pub code: i32,
    /// Passes of the rest of the suite started and completed.
    pub passes: (u32, u32),
    /// The CPU over the stress step.
    pub cpu: Option<Cpu>,
    /// Whether the load was present for the stress step (always true for no load).
    pub present: bool,
    /// The tests that failed in the load, with the copy and the pass.
    pub load_failures: Vec<String>,
}

fn say(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{PREFIX} {line}");
}

/// Runs one cargo step to its end as a child of `scope`: its exit code (1 when it was ended by a cancel).
fn run_cargo(scope: &Scope, p: &Plan, args: &[String]) -> std::io::Result<i32> {
    let mut held = start(scope, p, args, None)?;
    Ok(wait_exit(scope, &mut held, &AtomicBool::new(false), |_| false).unwrap_or(1))
}

/// The groups of the config that the selection shares a test with: `nextest list` of the two filtersets together is not empty. A list
/// that cannot be read counts as shared (fail closed): the group is left out of the load.
fn shared_groups<'a>(scope: &Scope, p: &Plan, groups: &'a [Group], out: &mut dyn Write) -> Vec<&'a Group> {
    let mut shared = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        let file = p.out.join(format!("list-{i}.txt"));
        let both = format!("({}) & ({})", p.filter, g.filter);
        // per-item: one `nextest list` for each test group the config names (a handful), to see whether the selection reaches it
        let listed = File::create(&file).and_then(|f| f.try_clone().map(|c| (f, c)));
        let code = match listed {
            Ok(pair) => start(scope, p, &list_args(p, &both), Some(pair))
                .ok()
                .and_then(|mut h| wait_exit(scope, &mut h, &AtomicBool::new(false), |_| false)),
            Err(_) => None,
        };
        let any = std::fs::read_to_string(&file).is_ok_and(|t| t.lines().any(|l| !l.trim().is_empty()));
        if code != Some(0) || any {
            say(
                out,
                &format!(
                    "load: test group {} is left out of the load (the selection shares tests with it{})",
                    g.name,
                    if code == Some(0) { "" } else { "; its list could not be read" }
                ),
            );
            shared.push(g);
        }
        let _ = std::fs::remove_file(&file);
    }
    shared
}

/// Runs the plan: build, load, stress, report (lines on `out`; nextest's own output goes where the process's output goes).
pub fn run(p: &Plan, out: &mut dyn Write) -> Outcome {
    let fail = |code: i32| Outcome {
        code,
        passes: (0, 0),
        cpu: None,
        present: false,
        load_failures: Vec::new(),
    };
    say(
        out,
        &format!(
            "plan: {} iteration(s) of {} beside {} copy/copies of the rest of the suite",
            p.stress, p.filter, p.copies
        ),
    );
    if let Err(e) = std::fs::create_dir_all(&p.out) {
        say(out, &format!("::error::cannot make {}: {e}", p.out.display()));
        return fail(1);
    }
    // Everything this command starts is a child of one scope: an end of this process (SIGTERM, SIGKILL, a crash) ends the build, the load
    // and the stress run with it (ADR 0119, the orphan guardian on Unix, a kill-on-close job on Windows).
    let scope = match Scope::new("stress-load", &p.out) {
        Ok(s) => s,
        Err(e) => {
            say(
                out,
                &format!("::error::cannot prepare the scope of the run in {}: {e}", p.out.display()),
            );
            return fail(1);
        }
    };
    let began = Instant::now();
    match run_cargo(&scope, p, &build_args(p)) {
        Ok(0) => say(out, &format!("build: ok in {:.1} s", began.elapsed().as_secs_f64())),
        Ok(c) => {
            say(
                out,
                &format!("::error::build: cargo nextest --no-run exited {c}. Next: read the build error above"),
            );
            return fail(c);
        }
        Err(e) => {
            say(out, &format!("::error::build: {} cannot start: {e}", p.program.display()));
            return fail(1);
        }
    }
    let state = LoadState::default();
    let stop = AtomicBool::new(false);
    let mut filter = String::new();
    if p.copies > 0 {
        let cfg_path = config::path_of(&p.dir, &p.flags);
        let cfg = match config::read(&cfg_path) {
            Ok(c) => c,
            Err(e) => {
                say(
                    out,
                    &format!("::error::{e}. The load cannot be chosen; the stress run is not measured under load"),
                );
                say(out, "load running: no");
                return fail(6);
            }
        };
        let left_out = shared_groups(&scope, p, &cfg.groups, out);
        filter = config::load_filter(&p.filter, cfg.default_filter.as_deref(), &left_out);
        say(out, &format!("load: runs `{filter}`"));
    }
    std::thread::scope(|ts| {
        for k in 1..=p.copies {
            let (scope, filter, stop, state) = (&scope, &filter, &stop, &state);
            ts.spawn(move || load_loop(scope, k, p, filter, stop, state));
        }
        let outcome = measure(&scope, p, &state, &stop, out);
        stop.store(true, Ordering::Relaxed);
        outcome
    })
}

/// The stress step beside the load, once the load is started: wait until each copy runs tests, run the selection, sample, report.
fn measure(scope: &Scope, p: &Plan, state: &LoadState, stop: &AtomicBool, out: &mut dyn Write) -> Outcome {
    let fail = |code: i32| Outcome {
        code,
        passes: (0, 0),
        cpu: None,
        present: false,
        load_failures: Vec::new(),
    };
    if p.copies > 0 {
        let started = Instant::now();
        while state.running_tests.load(Ordering::Relaxed) < usize::from(p.copies) {
            let error = state.error();
            if error.is_some() || started.elapsed() >= LOAD_START_MAX || scope.is_cancelled() {
                let why = error.unwrap_or_else(|| format!("the load did not start in {} s", LOAD_START_MAX.as_secs()));
                say(
                    out,
                    &format!("::error::load not running: {why}. The stress run is not measured under load"),
                );
                say(out, "load running: no");
                return fail(6);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        say(
            out,
            &format!(
                "load: {} copy/copies running tests after {:.1} s",
                p.copies,
                started.elapsed().as_secs_f64()
            ),
        );
    }
    // A report of an earlier run on this host must never be taken for this run's: removed first (the results step reads this file).
    let _ = std::fs::remove_file(p.dir.join(STALE_REPORT));
    // Sampling beside the stress step.
    let sampling = AtomicBool::new(true);
    let cpu_at_start: Vec<u64> = state.cpu.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    let step = Instant::now();
    let (busy, alive_samples, code, alive_at_start, alive_at_end) = std::thread::scope(|ts| {
        let copies = usize::from(p.copies);
        let sampling = &sampling;
        let sampler = ts.spawn(move || {
            // A host that cannot be read gives no sample, and no sample is no proof of a load (fail closed).
            let Ok(mut sys) = sysinfo::System::new() else {
                return (Vec::new(), 0);
            };
            sys.refresh_cpu_usage();
            let (mut busy, mut alive_samples) = (Vec::new(), 0usize);
            let mut take = |sys: &mut sysinfo::System| {
                sys.refresh_cpu_usage();
                busy.push(f64::from(sys.global_cpu_usage()).clamp(0.0, 100.0));
                if state.alive.load(Ordering::Relaxed) >= copies {
                    alive_samples += 1;
                }
            };
            // The first read covers the CPU interval sysinfo needs; then one every SAMPLE_EVERY; one more when the stress ends, so a
            // short run still has samples. The sleeps are polls of the stop flag, never a verdict.
            let mut since = Instant::now();
            let mut first = true;
            while sampling.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                let due = if first {
                    sysinfo::MINIMUM_CPU_UPDATE_INTERVAL
                } else {
                    SAMPLE_EVERY
                };
                if since.elapsed() >= due {
                    take(&mut sys);
                    since = Instant::now();
                    first = false;
                }
            }
            if since.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
                take(&mut sys);
            }
            (busy, alive_samples)
        });
        let alive_at_start = all_alive(state, p.copies);
        let code = match run_cargo(scope, p, &stress_args(p)) {
            Ok(c) => c,
            Err(e) => {
                say(out, &format!("::error::stress: {} cannot start: {e}", p.program.display()));
                1
            }
        };
        let alive_at_end = all_alive(state, p.copies);
        sampling.store(false, Ordering::Relaxed);
        let (busy, alive_samples) = sampler.join().unwrap_or_default();
        (busy, alive_samples, code, alive_at_start, alive_at_end)
    });
    let step_secs = step.elapsed();
    stop.store(true, Ordering::Relaxed);
    let cpu = cpu_of(&busy);
    match cpu {
        Some(c) => say(
            out,
            &format!(
                "cpu busy: mean {:.1}% p90 {:.1}% over {} samples (every {} s); load alive in {} of them",
                c.mean,
                c.p90,
                c.samples,
                SAMPLE_EVERY.as_secs(),
                alive_samples
            ),
        ),
        None if step_secs < SAMPLE_EVERY => say(
            out,
            &format!(
                "cpu busy: no sample (the stress step ended within one interval, after {:.1} s)",
                step_secs.as_secs_f64()
            ),
        ),
        None => say(
            out,
            &format!(
                "cpu busy: not measured (no sample in a stress step of {:.1} s; the host's CPU could not be read)",
                step_secs.as_secs_f64()
            ),
        ),
    }
    // Why the load does not count as present, if it does not (ER-33): every copy ran tests when the selection started and ended, was alive
    // in most samples, the host was read unless the step was shorter than one interval, and each copy's own tree used CPU time meanwhile.
    let mut why: Vec<String> = Vec::new();
    if p.copies > 0 {
        if !alive_at_start || !alive_at_end {
            why.push("a load copy was not running a pass when the stress step started or ended".into());
        }
        if cpu.is_none() && step_secs >= SAMPLE_EVERY {
            why.push(format!(
                "no CPU sample was taken in a stress step of {:.1} s",
                step_secs.as_secs_f64()
            ));
        }
        if cpu.is_some() && !present(alive_samples, busy.len()) {
            why.push(format!("the load was alive in only {alive_samples} of {} samples", busy.len()));
        }
        for (k, before) in cpu_at_start.iter().enumerate().take(usize::from(p.copies)) {
            let grew = state.cpu[k].load(Ordering::Relaxed).saturating_sub(*before);
            say(
                out,
                &format!("load copy {} used {} ms of CPU time during the stress step", k + 1, grew / 1000),
            );
            if grew == 0 {
                why.push(format!(
                    "load copy {} used no CPU time during the stress step (hung or idle)",
                    k + 1
                ));
            }
        }
        if let Some(e) = state.error() {
            why.push(e);
        }
    }
    let present = why.is_empty();
    let (started, completed) = (state.started.load(Ordering::Relaxed), state.completed.load(Ordering::Relaxed));
    let load_failures: Vec<String> = state
        .failed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .cloned()
        .collect();
    if p.copies > 0 {
        say(
            out,
            &format!(
                "load passes: started {started}, completed {completed}, failing tests {}",
                load_failures.len()
            ),
        );
        for f in &load_failures {
            say(out, &format!("load failure: {f}"));
        }
    }
    if p.copies == 0 {
        say(out, "load running: none asked");
    } else if present {
        say(out, "load running: yes");
    } else {
        say(out, &format!("load running: no ({})", why.join("; ")));
    }
    let code = if code == 0 && !present { 6 } else { code };
    Outcome {
        code,
        passes: (started, completed),
        cpu,
        present,
        load_failures,
    }
}

/// Where the logs of the load go, relative to the results folder.
pub fn out_dir(results: &Path) -> PathBuf {
    results.join("stress-load")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(copies: u8) -> Plan {
        Plan {
            program: PathBuf::from("cargo"),
            dir: PathBuf::from("."),
            flags: vec!["--all-features".into()],
            filter: "test(=a::b)".into(),
            stress: 20,
            copies,
            out: PathBuf::from("out"),
        }
    }

    #[test]
    fn the_three_commands_share_the_flags_and_the_load_is_everything_but_the_selection() {
        let p = plan(1);
        let words = |a: Vec<String>| a.join(" ");
        assert_eq!(
            words(build_args(&p)),
            "nextest run --workspace --all-features --profile ci --locked --no-run"
        );
        assert_eq!(
            words(stress_args(&p)),
            "nextest run --workspace --all-features --profile ci --locked --retries 0 --no-fail-fast --no-tests=fail \
             --success-output immediate --stress-count 20 -E test(=a::b)"
        );
        assert_eq!(
            words(load_args(&p, &config::load_filter(&p.filter, None, &[]))),
            "nextest run --workspace --all-features --locked --retries 0 --no-fail-fast --no-tests=pass -E not (test(=a::b))"
        );
        assert_eq!(
            words(list_args(&p, "a & b")),
            "nextest list --workspace --all-features --locked --message-format oneline -E a & b"
        );
    }

    /// The command builds with the contract's flags and config (the check run-test.yml used to carry in its own line).
    #[test]
    fn the_flags_and_the_config_file_come_from_the_workspace_contract() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path().join("crates");
        std::fs::create_dir_all(ws.join(".config")).unwrap();
        std::fs::write(
            ws.join("paddock.ci.json"),
            r#"{"nextestArgs": ["--all-features"], "nextestConfig": ".config/nextest.toml"}"#,
        )
        .unwrap();
        let got = flags(d.path(), "crates").unwrap();
        assert_eq!(got[0], "--all-features", "{got:?}");
        assert!(got.iter().any(|f| f.contains("nextest.toml")), "the config file is named: {got:?}");
        assert_eq!(flags(d.path(), "nowhere").unwrap(), Vec::<String>::new(), "no contract, no flags");
    }

    #[test]
    fn cpu_mean_and_p90_are_read_from_the_samples_and_no_samples_say_so() {
        let c = cpu_of(&[10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0]).unwrap();
        assert_eq!((c.samples, c.mean, c.p90), (10, 55.0, 90.0));
        assert_eq!(cpu_of(&[]), None);
        assert_eq!(cpu_of(&[7.0]).unwrap().p90, 7.0);
    }

    #[test]
    fn the_load_is_present_in_four_fifths_of_the_samples_and_never_in_none() {
        assert!(present(8, 10));
        assert!(!present(7, 10));
        assert!(!present(0, 0), "no sample, no proof");
    }

    #[cfg(unix)]
    mod run {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// A stand-in `cargo` that is a shell script: `build`, `stress` and `load` are the bodies for the three kinds of call.
        fn fake(dir: &Path, build: &str, stress: &str, load: &str) -> PathBuf {
            let path = dir.join("fake-cargo");
            let text = format!(
                "#!/bin/sh\ncase \" $* \" in\n*\" --no-run \"*) {build};;\n*\" list \"*) exit 0;;\n*\" --stress-count \"*) {stress};;\n*) {load};;\nesac\n"
            );
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn plan_in(dir: &Path, program: PathBuf, copies: u8) -> Plan {
            Plan {
                program,
                dir: dir.to_path_buf(),
                out: dir.join("out"),
                ..plan(copies)
            }
        }

        fn lines(out: Vec<u8>) -> Vec<String> {
            String::from_utf8(out).unwrap().lines().map(String::from).collect()
        }

        /// A shell loop that uses CPU time for a while (the proof a load copy works is its tree's own CPU time).
        const BURN: &str = "i=0; while [ $i -lt 120000 ]; do i=$((i+1)); done";

        /// The load runs passes of the rest of the suite while the stress step waits for the third one to start and burn; a test that
        /// failed in a pass that completed is listed with its copy and pass and its log is kept; the stress run's exit code is the command's.
        #[test]
        fn a_load_that_runs_passes_beside_the_stress_run_names_what_failed_in_it() {
            let d = tempfile::tempdir().unwrap();
            let (count, burned) = (d.path().join("count"), d.path().join("burned"));
            let load = format!(
                "echo x >> {c}; echo '     Starting 3 tests across 1 binary'; echo '        FAIL [   0.100s] (1/3) pkg::bin load_test'; \
                 if [ \"$(wc -l < {c})\" -ge 3 ]; then {BURN}; touch {b}; sleep 60; fi",
                c = count.display(),
                b = burned.display()
            );
            // Hang guard of the test's own wait: 600 looks of 100 ms, not a verdict on speed. The pause after the marker lets the load's
            // CPU time be read once more before the stress step ends.
            let stress = format!(
                "echo 'STRESS OUTPUT'; i=0; while [ ! -f {b} ] && [ $i -lt 600 ]; do i=$((i+1)); sleep 0.1; done; sleep 0.7; exit 0",
                b = burned.display()
            );
            let prog = fake(d.path(), "exit 0", &stress, &load);
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 1), &mut out);
            let said = lines(out).join("\n");
            assert!(o.passes.0 >= 3 && o.passes.1 >= 2, "{o:?}\n{said}");
            assert!(
                o.load_failures
                    .iter()
                    .any(|f| f.starts_with("pkg::bin load_test (load copy 1, pass ")),
                "{o:?}"
            );
            assert!(said.contains("stress-load: load failure: pkg::bin load_test"), "{said}");
            assert!(said.contains("stress-load: cpu busy:"), "{said}");
            assert!(said.contains("stress-load: load running: yes"), "{said}");
            assert_eq!(o.code, 0, "{said}");
            let kept = d.path().join("out/load-1-pass-1.log");
            assert!(
                std::fs::read_to_string(kept).unwrap().contains("load_test"),
                "the log of a failing pass is kept"
            );
        }

        /// The load's own tree must use CPU time during the stress step: a copy that printed `Starting` and then hangs gives a stress run
        /// that is not measured (the control of the test above, which differs only in the burn).
        #[test]
        fn a_load_that_hangs_without_using_cpu_is_not_measured() {
            let d = tempfile::tempdir().unwrap();
            let load = "echo '     Starting 3 tests across 1 binary'; sleep 60";
            let prog = fake(d.path(), "exit 0", "sleep 0.5; exit 0", load);
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 1), &mut out);
            let said = lines(out).join("\n");
            assert_eq!(o.code, 6, "{said}");
            assert!(said.contains("load running: no (") && said.contains("used no CPU time"), "{said}");
        }

        /// A selection that covers the workspace leaves a load of 0 tests: `Starting 0 tests` is not measured, and the stress run never starts.
        #[test]
        fn a_load_of_zero_tests_is_not_measured_and_the_stress_run_does_not_start() {
            let d = tempfile::tempdir().unwrap();
            let started = d.path().join("stress-started");
            let stress = format!("touch {}; exit 0", started.display());
            let prog = fake(
                d.path(),
                "exit 0",
                &stress,
                "echo '     Starting 0 tests across 0 binaries'; exit 0",
            );
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 1), &mut out);
            let said = lines(out).join("\n");
            assert_eq!(o.code, 6, "{said}");
            assert!(
                said.contains("the rest of the suite is empty") && said.contains("load running: no"),
                "{said}"
            );
            assert!(!started.exists(), "the stress run must not start without a load");
        }

        #[test]
        fn starting_counts_are_read_from_a_nextest_log() {
            assert_eq!(starting_count("   Compiling x\n     Starting 1 test across 1 binary\n"), Some(1));
            assert_eq!(
                starting_count("\u{1b}[32;1m    Starting\u{1b}[0m 27 tests across 3 binaries"),
                Some(27)
            );
            assert_eq!(starting_count("     Starting 0 tests across 0 binaries"), Some(0));
            assert_eq!(starting_count("Starting the build\nno tests"), None);
        }

        /// A stress step shorter than one interval has no CPU sample and is still measured; the stand-in load works throughout.
        #[test]
        fn a_step_shorter_than_one_interval_needs_no_cpu_sample() {
            let d = tempfile::tempdir().unwrap();
            let burned = d.path().join("burned");
            let load = format!(
                "echo '     Starting 3 tests across 1 binary'; {BURN}; touch {}; sleep 60",
                burned.display()
            );
            let stress = format!(
                "i=0; while [ ! -f {b} ] && [ $i -lt 600 ]; do i=$((i+1)); sleep 0.1; done; sleep 0.7; exit 0",
                b = burned.display()
            );
            let prog = fake(d.path(), "exit 0", &stress, &load);
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 1), &mut out);
            let said = lines(out).join("\n");
            assert_eq!(o.code, 0, "{said}");
        }

        /// A load that ends without running a test (a broken build or config) is not measured: exit 6, "load running: no", and the stress
        /// run never starts.
        #[test]
        fn a_load_that_never_runs_a_test_is_not_measured_and_the_stress_run_does_not_start() {
            let d = tempfile::tempdir().unwrap();
            let started = d.path().join("stress-started");
            let stress = format!("touch {}; exit 0", started.display());
            let prog = fake(d.path(), "exit 0", &stress, "echo 'error: no such command'; exit 101");
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 1), &mut out);
            let said = lines(out).join("\n");
            assert_eq!(o.code, 6, "{said}");
            assert!(said.contains("stress-load: load running: no"), "{said}");
            assert!(!started.exists(), "the stress run must not start without its load");
        }

        /// A report of an earlier run is removed before the stress step; the stand-in stress step sees none (and writes none).
        #[test]
        fn an_earlier_runs_report_is_removed_before_the_stress_step() {
            let d = tempfile::tempdir().unwrap();
            let report = d.path().join(STALE_REPORT);
            std::fs::create_dir_all(report.parent().unwrap()).unwrap();
            std::fs::write(&report, "old").unwrap();
            let seen = d.path().join("seen");
            let stress = format!("if [ -f {} ]; then echo stale > {}; fi; exit 0", report.display(), seen.display());
            let prog = fake(d.path(), "exit 0", &stress, "exit 99");
            let o = run(&plan_in(d.path(), prog, 0), &mut Vec::new());
            assert_eq!(o.code, 0);
            assert!(
                !seen.exists() && !report.exists(),
                "the old report is gone when the stress step starts"
            );
        }

        #[test]
        fn no_load_is_the_stress_run_alone_with_its_own_exit_code_and_a_failed_build_stops_it() {
            let d = tempfile::tempdir().unwrap();
            let prog = fake(d.path(), "exit 0", "echo 'STRESS'; exit 3", "exit 99");
            let mut out = Vec::new();
            let o = run(&plan_in(d.path(), prog, 0), &mut out);
            let said = lines(out).join("\n");
            assert_eq!((o.code, o.passes), (3, (0, 0)), "{said}");
            assert!(said.contains("stress-load: load running: none asked"), "{said}");
            let prog = fake(d.path(), "exit 7", "exit 0", "exit 0");
            let o = run(&plan_in(d.path(), prog, 1), &mut Vec::new());
            assert_eq!(o.code, 7);
        }
    }
}
