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

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most copies of the suite that run beside the stress selection.
pub const MAX_COPIES: u8 = 2;
/// How often the host is read while the stress runs. A sampling interval, not a limit.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// How long the first load is waited for before it is running tests (ER-32: a bound on a wait, not a speed limit).
pub const LOAD_START_MAX: Duration = Duration::from_secs(600);
/// The share of the samples in which every load copy must be alive for the load to count as present.
pub const PRESENT_SHARE: f64 = 0.8;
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

/// The arguments of one pass of the load: every test but the selection, with the workspace's `default` profile (its hang guard; no
/// JUnit file, so the stress run's report is the only one the results step finds).
pub fn load_args(p: &Plan) -> Vec<String> {
    let mut a: Vec<String> = ["nextest", "run", "--workspace"].map(String::from).to_vec();
    a.extend(p.flags.iter().cloned());
    a.extend(["--locked", "--retries", "0", "--no-fail-fast", "--no-tests=pass"].map(String::from));
    a.extend(["-E".to_string(), format!("not ({})", p.filter)]);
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
    /// The copies whose current pass has printed `Starting` (tests are running).
    running_tests: AtomicUsize,
    alive: AtomicUsize,
    failed: Mutex<BTreeSet<String>>,
    error: Mutex<Option<String>>,
}

/// One copy of the load: passes of the rest of the suite until `stop`.
fn load_loop(k: u8, p: &Plan, stop: &AtomicBool, st: &LoadState) {
    let log = p.out.join(format!("load-{k}.log"));
    let mut pass = 0u32;
    // The gate counts a copy once, at its first pass that ran tests.
    let mut copy_counted = false;
    while !stop.load(Ordering::Relaxed) {
        pass += 1;
        let file = match std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            Ok(f) => f,
            Err(e) => {
                *st.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(format!("{} cannot be opened: {e}", log.display()));
                return;
            }
        };
        let Ok(err) = file.try_clone() else { return };
        let mut cmd = paddock_proc::command(&p.program);
        cmd.args(load_args(p))
            .current_dir(&p.dir)
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(err);
        for name in crate::ci_run::JOB_ENV_DROPPED {
            cmd.env_remove(name);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                *st.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(format!("{} cannot start: {e}", p.program.display()));
                return;
            }
        };
        st.started.fetch_add(1, Ordering::Relaxed);
        st.alive.fetch_add(1, Ordering::Relaxed);
        let mut counted_running = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if stop.load(Ordering::Relaxed) {
                end_child(&mut child);
                break;
            }
            if !counted_running && std::fs::read_to_string(&log).is_ok_and(|t| t.contains("Starting ")) {
                counted_running = true;
                if !copy_counted {
                    copy_counted = true;
                    st.running_tests.fetch_add(1, Ordering::Relaxed);
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        st.alive.fetch_sub(1, Ordering::Relaxed);
        // A pass can end between two looks: its log still says whether it ran tests.
        if !counted_running && std::fs::read_to_string(&log).is_ok_and(|t| t.contains("Starting ")) {
            counted_running = true;
            if !copy_counted {
                copy_counted = true;
                st.running_tests.fetch_add(1, Ordering::Relaxed);
            }
        }
        if counted_running && !stop.load(Ordering::Relaxed) {
            // A pass that ran to its end: its failures are evidence (a pass cut by the stop is not read).
            st.completed.fetch_add(1, Ordering::Relaxed);
            if let Ok(text) = std::fs::read_to_string(&log)
                && let Some(seen) = crate::nextest_log::seen(&text)
            {
                let mut failed = st.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                failed.extend(seen.failed.into_iter().map(|t| format!("{t} (load copy {k}, pass {pass})")));
            }
        }
        if !counted_running && !stop.load(Ordering::Relaxed) {
            // The pass ended before any test started (a build or config error): say so and stop this copy, never spin.
            *st.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(format!("load copy {k} ended before it ran a test; read {}", log.display()));
            return;
        }
        // The next pass starts with an empty log, so what was read is not read twice.
        let _ = std::fs::OpenOptions::new().write(true).truncate(true).open(&log);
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

/// Ends a child this process started, and what it started below it, by identity (ADR 0033).
fn end_child(child: &mut Child) {
    match paddock_proc::ProcessId::of(child.id()) {
        Some(id) => {
            let _ = paddock_proc::kill_tree(id);
        }
        None => {
            let _ = child.kill();
        }
    }
    let _ = child.wait();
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

fn run_cargo(p: &Plan, args: &[String]) -> std::io::Result<i32> {
    let mut cmd = paddock_proc::command(&p.program);
    cmd.args(args).current_dir(&p.dir);
    for name in crate::ci_run::JOB_ENV_DROPPED {
        cmd.env_remove(name);
    }
    let mut child = cmd.spawn()?;
    Ok(child.wait()?.code().unwrap_or(1))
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
    let began = Instant::now();
    match run_cargo(p, &build_args(p)) {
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
    let state = Arc::new(LoadState::default());
    let stop = Arc::new(AtomicBool::new(false));
    let mut loops = Vec::new();
    if p.copies > 0 {
        if let Err(e) = std::fs::create_dir_all(&p.out) {
            say(out, &format!("::error::cannot make {}: {e}", p.out.display()));
            return fail(1);
        }
        for k in 1..=p.copies {
            let (plan, stop, st) = (p.clone(), stop.clone(), state.clone());
            loops.push(std::thread::spawn(move || load_loop(k, &plan, &stop, &st)));
        }
        let started = Instant::now();
        while state.running_tests.load(Ordering::Relaxed) < usize::from(p.copies) {
            let error = state.error.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if error.is_some() || started.elapsed() >= LOAD_START_MAX {
                let why = error.unwrap_or_else(|| format!("the load did not start in {} s", LOAD_START_MAX.as_secs()));
                say(
                    out,
                    &format!("::error::load not running: {why}. The stress run is not measured under load"),
                );
                say(out, "load running: no");
                stop.store(true, Ordering::Relaxed);
                for l in loops {
                    let _ = l.join();
                }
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
    // Sampling beside the stress step.
    let sampling = Arc::new(AtomicBool::new(true));
    let (sample_stop, sample_state, copies) = (sampling.clone(), state.clone(), usize::from(p.copies));
    let sampler = std::thread::spawn(move || {
        // A host that cannot be read gives no sample, and no sample is no proof of a load (fail closed).
        let Ok(mut sys) = sysinfo::System::new() else {
            return (Vec::new(), 0);
        };
        sys.refresh_cpu_usage();
        let (mut busy, mut alive_samples) = (Vec::new(), 0usize);
        let mut take = |sys: &mut sysinfo::System| {
            sys.refresh_cpu_usage();
            busy.push(f64::from(sys.global_cpu_usage()).clamp(0.0, 100.0));
            if sample_state.alive.load(Ordering::Relaxed) >= copies {
                alive_samples += 1;
            }
        };
        // The first read covers the CPU interval sysinfo needs; then one every SAMPLE_EVERY; one more when the stress ends, so a short run
        // still has samples. The sleeps are polls of the stop flag, never a verdict.
        let mut since = Instant::now();
        let mut first = true;
        while sample_stop.load(Ordering::Relaxed) {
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
    let alive_at_start = all_alive(&state, p.copies);
    let code = match run_cargo(p, &stress_args(p)) {
        Ok(c) => c,
        Err(e) => {
            say(out, &format!("::error::stress: {} cannot start: {e}", p.program.display()));
            1
        }
    };
    let alive_at_end = all_alive(&state, p.copies);
    sampling.store(false, Ordering::Relaxed);
    let (busy, alive_samples) = sampler.join().unwrap_or_default();
    stop.store(true, Ordering::Relaxed);
    for l in loops {
        let _ = l.join();
    }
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
        None => say(out, "cpu busy: no sample (the stress step ended within one interval)"),
    }
    // Present: every copy alive when the selection started and when it ended, and, when the host was sampled, in most samples.
    let present = p.copies == 0 || (alive_at_start && alive_at_end && (busy.is_empty() || present(alive_samples, busy.len())));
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
    say(
        out,
        &format!(
            "load running: {}",
            if present && p.copies > 0 {
                "yes"
            } else if p.copies == 0 {
                "none asked"
            } else {
                "no"
            }
        ),
    );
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
            words(load_args(&p)),
            "nextest run --workspace --all-features --locked --retries 0 --no-fail-fast --no-tests=pass -E not (test(=a::b))"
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
                "#!/bin/sh\ncase \" $* \" in\n*\" --no-run \"*) {build};;\n*\" --stress-count \"*) {stress};;\n*) {load};;\nesac\n"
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

        /// The load runs passes of the rest of the suite while the stress step waits for the third one to start; a test that failed in a
        /// pass that completed is listed with its copy and pass; the stress run's own exit code is the command's.
        #[test]
        fn a_load_that_runs_passes_beside_the_stress_run_names_what_failed_in_it() {
            let d = tempfile::tempdir().unwrap();
            let count = d.path().join("count");
            let load = format!(
                "echo x >> {c}; echo '     Starting 3 tests across 1 binary'; echo '        FAIL [   0.100s] (1/3) pkg::bin load_test'; \
                 if [ \"$(wc -l < {c})\" -ge 3 ]; then sleep 60; fi",
                c = count.display()
            );
            // Hang guard of the test's own wait: 600 looks of 100 ms, not a verdict on speed.
            let stress = format!(
                "echo 'STRESS OUTPUT'; i=0; while [ \"$(wc -l < {c} 2>/dev/null || echo 0)\" -lt 3 ] && [ $i -lt 600 ]; do i=$((i+1)); sleep 0.1; done; exit 0",
                c = count.display()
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
