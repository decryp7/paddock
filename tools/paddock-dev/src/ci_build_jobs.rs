//! `dev ci build-jobs`: CARGO_BUILD_JOBS (and NEXTEST_TEST_THREADS, PADDOCK_E2E_WORKERS and VITEST_MAX_WORKERS) for a CI job, the port of `conformance/ci/build-jobs.sh`
//! (docs/plans/ci-in-rust.md, WP-1). The one place CI sets them (ER-22): the `build-jobs` action and setup-rust run it as an
//! early step, and a conformance test fails when a workflow, action or CI script sets CARGO_BUILD_JOBS itself.
//!
//! ```text
//! dev ci build-jobs [<split>]
//! ```
//!
//! `<split>` is how many builds the job runs at once (`cargo mutants --jobs N`): each gets 1/`<split>` of the share. The command
//! writes `CARGO_BUILD_JOBS=<n>` and `NEXTEST_TEST_THREADS=<n>` to `$GITHUB_ENV` (or prints the assignments when `GITHUB_ENV`
//! is unset), or leaves them unset where the runner class keeps cargo's own default, and says why on standard error
//! (`build-jobs: ...`).
//!
//! The behaviour is the shell's (which reads the same layout through `dev ci fleet`), case for case (`tests/it/build_jobs.rs` runs both on the same inputs and compares the exit
//! code, `$GITHUB_ENV`, standard output and standard error). The rules, from the script:
//!
//! 1. `PADDOCK_CI_BUILD_JOBS` (a runner's `runner.envs`), a whole number >= 1: used as it is, divided by the split.
//! 2. Otherwise the smaller of the cores share, `(cores - PADDOCK_CI_RESERVED_CORES) / PADDOCK_CI_JOBS_PER_HOST`, and the memory
//!    share, `(RAM - PADDOCK_CI_RESERVED_RAM_MB) / (PADDOCK_CI_JOBS_PER_HOST x PADDOCK_CI_RUSTC_MB)`, divided by the split, at
//!    least 1. Without the `runner.envs` the runner class's declared layout decides (`docs/ci-fleet.toml`, read through
//!    [`crate::ci_fleet`]: user decision 175, 2026-11-30); Linux is d-gtr9's layout (6 jobs on 30 cores; a different core count is a
//!    warning, ER-48). A layout that cannot be read is not held (ER-33): on a CI runner (`GITHUB_ACTIONS=true`) the step fails with an `::error::` naming the path it tried,
//!    because a job left on every core oversubscribes the host (ER-48); elsewhere `CARGO_BUILD_JOBS` stays unset, with a warning.
//! 3. NEXTEST_TEST_THREADS: the runner's `PADDOCK_CI_TEST_THREADS`, else the job's core share (no class has a fixed number).
//! 4. PADDOCK_E2E_WORKERS (Playwright's workers, read by `e2eWorkers` of `@decryp7/paddock-e2e`) and VITEST_MAX_WORKERS (Vitest reads
//!    it itself): the runner's `PADDOCK_CI_TEST_WORKERS`, else the job's core share. Both are browsers or test processes that each
//!    use a core, so lanes x workers must stay within the host's cores (ER-48); with the runner's number a host where that does not
//!    hold gets a `::warning::` naming both numbers.
//!
//! The host's cores come from `nproc`, then `sysctl -n hw.ncpu`, then `NUMBER_OF_PROCESSORS`, then `getconf` (as the script
//! did, so a container's cpuset is honoured the same way); its RAM from the cgroup's `memory.max` when it is a number, else
//! `/proc/meminfo`, else `sysctl -n hw.memsize`. `PADDOCK_CI_CORES` and `PADDOCK_CI_RAM_MB` replace the probes (tests). The probes
//! are programs, so they run through [`ToolCall`] (a bounded run, a cleared environment: no token of the job reaches them).
//!
//! A failure is one `::error::` line with the cause then `Next step:`, exit 1; a warning stays a warning and exit 0.

use crate::ci_fleet::{Fleet, Layout};
use crate::ci_isolation::home;
use crate::ci_tool::ToolCall;
use crate::log_text::error_line;
use clap::Args;
use paddock_ci_config::settings::{
    PADDOCK_CI_ASSUME_WINDOWS, PADDOCK_CI_BUILD_JOBS, PADDOCK_CI_CORES, PADDOCK_CI_JOBS_PER_HOST, PADDOCK_CI_RAM_MB,
    PADDOCK_CI_RESERVED_CORES, PADDOCK_CI_RESERVED_RAM_MB, PADDOCK_CI_RUSTC_MB, PADDOCK_CI_TEST_THREADS, PADDOCK_CI_TEST_WORKERS,
    PADDOCK_E2E_WORKERS,
};
use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

/// How long a probe (`nproc`, `sysctl`, `getconf`) may run.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// `dev ci build-jobs`.
#[derive(Args, Debug)]
pub struct BuildJobsArgs {
    /// How many builds this job runs at once; each gets 1/<split> of the share.
    #[arg(default_value = "1", allow_hyphen_values = true)]
    pub split: String,
}

/// The host's numbers, as the probes (or the test variables) give them: text, because the script compared them as text.
pub trait Host {
    /// The cores as text (`nproc`, `sysctl`, `NUMBER_OF_PROCESSORS`, `getconf`), empty when nothing answered.
    fn cores(&self, env: &HashMap<String, String>) -> String;
    /// The RAM in MB as text, empty when nothing answered.
    fn ram_mb(&self, env: &HashMap<String, String>) -> String;
}

/// The machine this process runs on.
pub struct Probes;

/// `$(program args)` with stderr dropped: its trimmed output, `None` when it is missing or fails.
fn probe(env: &HashMap<String, String>, program: &str, args: &[&str]) -> Option<String> {
    let call = ToolCall::new(program).args(args.iter().copied()).timeout(PROBE_TIMEOUT);
    let ran = call.run(env, &mut std::io::sink()).ok()?;
    ran.success.then(|| ran.stdout.trim_end_matches('\n').to_string())
}

impl Host for Probes {
    fn cores(&self, env: &HashMap<String, String>) -> String {
        if let Some(v) = env.get(PADDOCK_CI_CORES.name).filter(|v| !v.is_empty()) {
            return v.clone();
        }
        let mut n = probe(env, "nproc", &[]).unwrap_or_default();
        if !is_count(&n) {
            n = probe(env, "sysctl", &["-n", "hw.ncpu"]).unwrap_or_default();
        }
        if !is_count(&n) {
            n = env.get("NUMBER_OF_PROCESSORS").cloned().unwrap_or_default();
        }
        if !is_count(&n) {
            n = probe(env, "getconf", &["_NPROCESSORS_ONLN"]).unwrap_or_default();
        }
        n
    }

    fn ram_mb(&self, env: &HashMap<String, String>) -> String {
        if let Some(v) = env.get(PADDOCK_CI_RAM_MB.name).filter(|v| !v.is_empty()) {
            return v.clone();
        }
        // Native Windows has none of the files below (the script ran under Git bash, which emulates /proc): ask the system.
        if let Some(mb) = windows_ram_mb() {
            return mb.to_string();
        }
        if let Ok(max) = std::fs::read_to_string("/sys/fs/cgroup/memory.max") {
            let max = max.trim_end_matches('\n');
            if is_count(max)
                && let Ok(bytes) = max.parse::<u128>()
            {
                return (bytes / 1_048_576).to_string();
            }
        }
        if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
            let kb = info
                .lines()
                .find_map(|l| l.strip_prefix("MemTotal:"))
                .and_then(|r| r.split_whitespace().next())
                .and_then(|n| n.parse::<u64>().ok());
            if let Some(kb) = kb {
                let mb = (kb / 1024).to_string();
                if is_count(&mb) {
                    return mb;
                }
            }
        }
        if let Some(bytes) = probe(env, "sysctl", &["-n", "hw.memsize"])
            && is_count(&bytes)
            && let Ok(b) = bytes.parse::<u128>()
        {
            return (b / 1_048_576).to_string();
        }
        String::new()
    }
}

/// The physical memory in MB from `GlobalMemoryStatusEx`; `None` where the call fails (and on every other OS).
#[cfg(windows)]
#[allow(unsafe_code)] // one FFI call with a struct of the documented size
pub fn windows_ram_mb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: an all-zero MEMORYSTATUSEX is valid; dwLength is set to its size as the API requires.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is a live, correctly sized MEMORYSTATUSEX.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys / 1_048_576)
}

/// Not Windows: nothing to ask.
#[cfg(not(windows))]
pub fn windows_ram_mb() -> Option<u64> {
    None
}

/// A whole number >= 1, written without leading zeros (`010` and `08` are refused: the shell read them as octal).
pub fn is_count(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0')
}

/// A whole number >= 0 written without leading zeros.
pub fn is_amount(s: &str) -> bool {
    s == "0" || is_count(s)
}

/// The variable when it is set and not empty, else the default.
fn setting(env: &HashMap<String, String>, name: &str, default: &str) -> String {
    env.get(name)
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

fn var<'a>(env: &'a HashMap<String, String>, name: &str) -> Option<&'a str> {
    env.get(name).map(String::as_str).filter(|v| !v.is_empty())
}

/// Where the command writes: standard output (values, `::` lines), standard error (`build-jobs: ...`), the job's `$GITHUB_ENV`.
struct Step<'a> {
    env: &'a HashMap<String, String>,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    windows: bool,
}

impl Step<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.err, "build-jobs: {text}");
    }

    fn print(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }

    /// One `::error::` line and exit 1.
    fn fail(&mut self, cause: &str, next: &str) -> i32 {
        self.print(&error_line(cause, next));
        1
    }

    fn put(&mut self, name: &str, value: &str, why: &str) -> Result<(), i32> {
        self.say(&format!("{name}={value} ({why})"));
        match var(self.env, "GITHUB_ENV") {
            Some(file) => {
                let file = paddock_env::winpath::from_git_bash(file, home::os_of(self.windows));
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&file)
                    .and_then(|mut f| writeln!(f, "{name}={value}"))
                    .map_err(|e| {
                        self.fail(
                            &format!("cannot append to GITHUB_ENV ({file}): {e}"),
                            "check the runner's job folder, then re-run the job.",
                        )
                    })
            }
            None => {
                self.print(&format!("{name}={value}"));
                Ok(())
            }
        }
    }

    /// NEXTEST_TEST_THREADS: the runner's `PADDOCK_CI_TEST_THREADS`, else the class's measured number, else the given share;
    /// divided by the split.
    fn put_threads(&mut self, threads: i64, why: &str, split: i64, class: Option<i64>) -> Result<(), i32> {
        let os = var(self.env, "RUNNER_OS").unwrap_or("").to_string();
        let (mut t, mut why) = (threads, why.to_string());
        if let Some(runner) = var(self.env, PADDOCK_CI_TEST_THREADS.name) {
            t = number(runner) / split;
            why = format!("the runner's PADDOCK_CI_TEST_THREADS / {split} test runs at once");
        } else if let Some(class) = class {
            t = class / split;
            why = format!("the {os} class's measured test threads / {split} test runs at once");
        }
        if t < 1 {
            t = 1;
        }
        self.put("NEXTEST_TEST_THREADS", &t.to_string(), &why)
    }
}

impl Step<'_> {
    /// PADDOCK_E2E_WORKERS and VITEST_MAX_WORKERS: the runner's `PADDOCK_CI_TEST_WORKERS`, else the given core share. `lanes` is
    /// `(host cores, jobs the host runs at once)` when known: the runner's number is then checked against them (ER-48).
    fn put_workers(&mut self, share: i64, why: &str, lanes: Option<(i64, i64)>) -> Result<(), i32> {
        let (mut w, mut why) = (share, why.to_string());
        if let Some(runner) = var(self.env, PADDOCK_CI_TEST_WORKERS.name) {
            w = number(runner);
            why = "the runner's PADDOCK_CI_TEST_WORKERS".to_string();
            if let Some((cores, jobs)) = lanes
                && w.saturating_mul(jobs) > cores
            {
                self.print(&format!(
                    "::warning::build-jobs: PADDOCK_CI_TEST_WORKERS is {w} and the host runs {jobs} jobs at once: {} workers on {cores} cores, more than the host has (ER-48); lower it to {} or fewer",
                    w.saturating_mul(jobs),
                    (cores / jobs).max(1)
                ));
            }
        }
        let w = w.max(1).to_string();
        self.put(PADDOCK_E2E_WORKERS.name, &w, &why)?;
        self.put("VITEST_MAX_WORKERS", &w, &why)
    }
}

/// A value already checked by [`is_count`] or [`is_amount`], as a number (too large for 63 bits: the largest).
fn number(s: &str) -> i64 {
    s.parse::<i64>().unwrap_or(i64::MAX)
}

/// The command over this process's environment.
pub fn run(args: &BuildJobsArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let windows = cfg!(windows) || var(&env, PADDOCK_CI_ASSUME_WINDOWS.name) == Some("1");
    run_with(&env, &Fleet::load_here(), &Probes, windows, args, out, err)
}

/// The command over an explicit environment and host (tests).
pub fn run_with(
    env: &HashMap<String, String>,
    fleet: &Result<Fleet, String>,
    host: &dyn Host,
    windows: bool,
    args: &BuildJobsArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut step = Step { env, out, err, windows };
    match decide(&mut step, fleet, host, &args.split) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

fn decide(step: &mut Step<'_>, fleet: &Result<Fleet, String>, host: &dyn Host, split_text: &str) -> Result<(), i32> {
    let env = step.env;
    if !is_count(split_text) {
        return Err(step.fail(
            &format!("the split (builds at once in this job) must be a whole number >= 1, not '{split_text}'"),
            "fix the split input of the build-jobs action.",
        ));
    }
    let split = number(split_text);
    if let Some(t) = var(env, PADDOCK_CI_TEST_THREADS.name)
        && !is_count(t)
    {
        return Err(step.fail(
            &format!("PADDOCK_CI_TEST_THREADS must be a whole number >= 1, not '{t}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }
    if let Some(t) = var(env, PADDOCK_CI_TEST_WORKERS.name)
        && !is_count(t)
    {
        return Err(step.fail(
            &format!("PADDOCK_CI_TEST_WORKERS must be a whole number >= 1, not '{t}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }
    let os = var(env, "RUNNER_OS").unwrap_or("").to_string();
    let n = host.cores(env);
    let mem = host.ram_mb(env);
    step.say(&format!(
        "this host: {} cores, {} MB of RAM, runner class {}",
        or_unknown(&n, "unknown"),
        or_unknown(&mem, "unknown"),
        or_unknown(&os, "unknown")
    ));

    if let Some(bj) = var(env, PADDOCK_CI_BUILD_JOBS.name) {
        if !is_count(bj) {
            return Err(step.fail(
                &format!("PADDOCK_CI_BUILD_JOBS must be a whole number >= 1, not '{bj}'"),
                "fix the variable in the runner's runner.envs.",
            ));
        }
        let jobs = (number(bj) / split).max(1);
        step.put(
            "CARGO_BUILD_JOBS",
            &jobs.to_string(),
            &format!("the runner's PADDOCK_CI_BUILD_JOBS / {split} builds at once"),
        )?;
        step.put_threads(
            jobs,
            &format!("the runner's PADDOCK_CI_BUILD_JOBS / {split} test runs at once"),
            split,
            fleet.as_ref().ok().and_then(|f| f.layout(&os).test_threads),
        )?;
        return step.put_workers(
            jobs,
            &format!("the runner's PADDOCK_CI_BUILD_JOBS / {split} test runs at once"),
            None,
        );
    }

    // The class's declared layout (docs/ci-fleet.toml). One that cannot be read is not held (ER-33): nothing is guessed. On a CI runner
    // that is a failed step: a job left on every core oversubscribes the host (ER-48; runs 9530 to 9533, the second time after runs
    // 8335 and 8359). Off CI (a developer's shell) it is one warning and cargo keeps its own default.
    let layout: Layout = match fleet {
        Ok(f) => f.layout(&os),
        Err(why) if var(env, "GITHUB_ACTIONS") == Some("true") => {
            return Err(step.fail(
                &format!("build-jobs: the fleet layout is not held ({why}); the job would run on every core of the host (ER-48)."),
                "make the checkout this step runs in hold docs/ci-fleet.toml (the host bootstrap list in conformance/ci/checkout-profiles.txt), or set the runner's PADDOCK_CI_BUILD_JOBS.",
            ));
        }
        Err(why) => {
            step.print(&format!(
                "::warning::build-jobs: the fleet layout is not held ({why}); CARGO_BUILD_JOBS stays unset (cargo uses every core it sees). Next step: fix docs/ci-fleet.toml, then run the job again."
            ));
            return Ok(());
        }
    };
    let share = setting(env, PADDOCK_CI_JOBS_PER_HOST.name, &layout.jobs_per_host.to_string());
    let share_src = if var(env, PADDOCK_CI_JOBS_PER_HOST.name).is_some() {
        "the runner's PADDOCK_CI_JOBS_PER_HOST".to_string()
    } else {
        let shown = if os.is_empty() { "unknown" } else { &os };
        if os == "Windows" {
            step.print(&format!(
                "::notice::build-jobs assumes the Windows runner's capacity is {share} (the class default); set PADDOCK_CI_JOBS_PER_HOST or fix its class in docs/ci-fleet.toml if it differs"
            ));
        }
        format!("the {shown} class default of {share} jobs per host")
    };
    if !is_count(&share) {
        return Err(step.fail(
            &format!("PADDOCK_CI_JOBS_PER_HOST must be a whole number >= 1, not '{share}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }
    let reserved = setting(env, PADDOCK_CI_RESERVED_CORES.name, &layout.reserved_cores.to_string());
    if !is_amount(&reserved) {
        return Err(step.fail(
            &format!("PADDOCK_CI_RESERVED_CORES must be a whole number >= 0 without leading zeros, not '{reserved}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }
    let ram_kept = setting(env, PADDOCK_CI_RESERVED_RAM_MB.name, &layout.reserved_ram_mb.to_string());
    if !is_amount(&ram_kept) {
        return Err(step.fail(
            &format!("PADDOCK_CI_RESERVED_RAM_MB must be a whole number >= 0 without leading zeros, not '{ram_kept}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }
    let per_rustc = setting(env, PADDOCK_CI_RUSTC_MB.name, &layout.rustc_mb.to_string());
    if !is_count(&per_rustc) {
        return Err(step.fail(
            &format!("PADDOCK_CI_RUSTC_MB must be a whole number >= 1, not '{per_rustc}'"),
            "fix the variable in the runner's runner.envs.",
        ));
    }

    if !is_count(&n) {
        // Unknown cores: leave cargo's own default and say so; never fail a build over this.
        step.print("::warning::could not count this host's cores; CARGO_BUILD_JOBS stays unset (cargo uses every core it sees)");
        return Ok(());
    }
    let (cores, reserved_n, share_n) = (number(&n), number(&reserved), number(&share));
    if var(env, PADDOCK_CI_JOBS_PER_HOST.name).is_none()
        && let Some(documented) = layout.cores
        && documented != cores
    {
        step.print(&format!(
            "::warning::build-jobs: the {os} layout documents {documented} cores, this host has {cores}; the share follows the real cores, but update the {os} class in docs/ci-fleet.toml to the runner's new capacity"
        ));
    }
    if reserved_n >= cores {
        step.print(&format!(
            "::warning::PADDOCK_CI_RESERVED_CORES ({reserved}) keeps all of this host's {n} cores; the job gets 1 build job"
        ));
    }
    let mut jobs = (cores - reserved_n) / share_n;
    let mut why = format!("({n} cores - {reserved} kept) / {share} jobs per host; {share_src}");
    // The tests' share is the cores alone: the memory ceiling below is per rustc, not per test.
    let threads = jobs / split;
    let threads_why = format!("({n} cores - {reserved} kept) / {share} jobs per host / {split} test runs at once");
    if is_count(&mem) {
        let by_ram = (number(&mem) - number(&ram_kept)) / share_n.saturating_mul(number(&per_rustc));
        if by_ram < jobs {
            jobs = by_ram;
            why = format!("({mem} MB - {ram_kept} MB kept) / ({share} jobs per host x {per_rustc} MB per rustc); {share_src}");
        }
    } else {
        step.say("RAM unknown: no memory ceiling");
    }
    jobs = (jobs / split).max(1);
    step.put("CARGO_BUILD_JOBS", &jobs.to_string(), &format!("{why} / {split} builds at once"))?;
    step.put_threads(threads, &threads_why, split, layout.test_threads)?;
    step.put_workers(threads.max(1), &threads_why, Some((cores, share_n)))
}

fn or_unknown<'a>(text: &'a str, unknown: &'a str) -> &'a str {
    if text.is_empty() { unknown } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_reports_its_physical_memory() {
        let mb = windows_ram_mb().expect("GlobalMemoryStatusEx answers");
        assert!(mb >= 512, "{mb} MB");
        assert_eq!(
            Probes.ram_mb(&HashMap::new()),
            mb.to_string(),
            "the probe uses it, not the Unix files"
        );
    }

    struct Fixed(&'static str, &'static str);
    impl Host for Fixed {
        fn cores(&self, _: &HashMap<String, String>) -> String {
            self.0.to_string()
        }
        fn ram_mb(&self, _: &HashMap<String, String>) -> String {
            self.1.to_string()
        }
    }

    /// The checkout's own docs/ci-fleet.toml, as the command reads it.
    fn declared() -> Result<Fleet, String> {
        Fleet::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
    }

    fn go(split: &str, host: &Fixed, vars: &[(&str, &str)]) -> (i32, String, String) {
        let env: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args = BuildJobsArgs { split: split.to_string() };
        let code = run_with(&env, &declared(), host, false, &args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn counts_refuse_zero_and_leading_zeros() {
        for good in ["1", "9", "12", "100"] {
            assert!(is_count(good), "{good}");
        }
        for bad in ["", "0", "010", "08", "-1", "1x", " 1", "+1"] {
            assert!(!is_count(bad), "{bad:?}");
        }
        assert!(is_amount("0") && is_amount("5") && !is_amount("00") && !is_amount(""));
    }

    #[test]
    fn the_shared_mac_gets_a_quarter_of_its_usable_cores_for_builds_and_for_test_threads() {
        // ADR 0120 D8: four jobs at once on the one Mac runner, d7-mac-mini (capacity 4, user decision 2026-11-25).
        let (code, out, err) = go("1", &Fixed("14", "65536"), &[("RUNNER_OS", "macOS")]);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "CARGO_BUILD_JOBS=3\nNEXTEST_TEST_THREADS=3\nPADDOCK_E2E_WORKERS=3\nVITEST_MAX_WORKERS=3\n"
        );
        assert!(err.contains("(14 cores - 2 kept) / 4 jobs per host"), "{err}");
        assert!(
            err.contains("build-jobs: this host: 14 cores, 65536 MB of RAM, runner class macOS"),
            "{err}"
        );
    }

    #[test]
    fn linux_gets_a_sixth_of_d_gtr9s_thirty_cores() {
        // 2026-11-20: 30 CPUs, 64 GiB, runner capacity 6 (docs/benchmarks.md, "CI job cost, step by step").
        let (code, out, err) = go("1", &Fixed("30", "65536"), &[("RUNNER_OS", "Linux")]);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "CARGO_BUILD_JOBS=5\nNEXTEST_TEST_THREADS=5\nPADDOCK_E2E_WORKERS=5\nVITEST_MAX_WORKERS=5\n"
        );
        assert!(err.contains("(30 cores - 0 kept) / 6 jobs per host"), "{err}");
        assert!(!out.contains("::warning::"), "the layout's cores matched: {out}");
        // A split job divides the share between its builds.
        let (_, out, _) = go("2", &Fixed("30", "65536"), &[("RUNNER_OS", "Linux")]);
        assert_eq!(
            out,
            "CARGO_BUILD_JOBS=2\nNEXTEST_TEST_THREADS=2\nPADDOCK_E2E_WORKERS=2\nVITEST_MAX_WORKERS=2\n"
        );
    }

    #[test]
    fn linux_memory_bounds_the_share() {
        // 8 GiB: (8192 - 2048) / (6 x 1536) = 0 by RAM, so 1 build job; the tests keep the core share of 5.
        let (_, out, err) = go("1", &Fixed("30", "8192"), &[("RUNNER_OS", "Linux")]);
        assert_eq!(
            out,
            "CARGO_BUILD_JOBS=1\nNEXTEST_TEST_THREADS=5\nPADDOCK_E2E_WORKERS=5\nVITEST_MAX_WORKERS=5\n"
        );
        assert!(err.contains("MB per rustc"), "{err}");
    }

    #[test]
    fn linux_names_a_core_count_that_differs_from_the_layout() {
        let (code, out, _) = go("1", &Fixed("16", "65536"), &[("RUNNER_OS", "Linux")]);
        assert_eq!(code, 0);
        assert!(
            out.starts_with("::warning::build-jobs: the Linux layout documents 30 cores, this host has 16")
                && out.contains("update the Linux class in docs/ci-fleet.toml to the runner's new capacity"),
            "{out}"
        );
        assert!(
            out.contains("CARGO_BUILD_JOBS=2\n"),
            "the share still follows the real cores: {out}"
        );
        // Positive control: a runner that states its own layout is not second-guessed, and other classes have no documented cores.
        let (_, out, _) = go(
            "1",
            &Fixed("16", "65536"),
            &[("RUNNER_OS", "Linux"), ("PADDOCK_CI_JOBS_PER_HOST", "4")],
        );
        assert!(!out.contains("::warning::"), "{out}");
        // One positive control per class: Windows documents 16, macOS 14.
        let (_, out, _) = go("1", &Fixed("8", "16316"), &[("RUNNER_OS", "Windows")]);
        assert!(
            out.contains("::warning::build-jobs: the Windows layout documents 16 cores, this host has 8;"),
            "{out}"
        );
        let (_, out, _) = go("1", &Fixed("8", "16316"), &[("RUNNER_OS", "macOS")]);
        assert!(
            out.contains("::warning::build-jobs: the macOS layout documents 14 cores, this host has 8;"),
            "{out}"
        );
        let (_, out, _) = go("1", &Fixed("16", "32768"), &[("RUNNER_OS", "Windows")]);
        assert!(!out.contains("layout documents"), "{out}");
        let (_, out, _) = go("1", &Fixed("9", "8192"), &[("RUNNER_OS", "FreeBSD")]);
        assert!(
            !out.contains("layout documents"),
            "a class with no layout is not second-guessed: {out}"
        );
    }

    /// ER-48: the jobs a host runs at once, each with its build jobs and test threads, must fit the cores they share.
    fn oversubscribed(share: i64, per_job: i64, usable_cores: i64) -> bool {
        share * per_job > usable_cores
    }

    fn value(out: &str, name: &str) -> i64 {
        out.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("{name} missing in {out}"))
            .parse()
            .unwrap()
    }

    #[test]
    fn no_class_layout_oversubscribes_its_cores() {
        // (class, cores, RAM MB) of the runner hosts: d-gtr9, decryp7ology-dev, the shared Mac (docs/benchmarks.md).
        for (os, cores, ram) in [("Linux", "30", "65536"), ("Windows", "16", "32768"), ("macOS", "14", "65536")] {
            let layout = declared().unwrap().layout(os);
            let (share, kept) = (layout.jobs_per_host, layout.reserved_cores);
            let cores_n: i64 = cores.parse().unwrap();
            let (_, out, _) = go("1", &Fixed(cores, ram), &[("RUNNER_OS", os)]);
            let (jobs, threads) = (value(&out, "CARGO_BUILD_JOBS"), value(&out, "NEXTEST_TEST_THREADS"));
            assert!(
                !oversubscribed(share, jobs, cores_n - kept),
                "{os}: {share} jobs x {jobs} build jobs on {cores} cores"
            );
            // ER-48 for the browsers and test processes of the e2e and unit steps: no exception, every class fits.
            let workers = value(&out, "PADDOCK_E2E_WORKERS");
            assert_eq!(workers, value(&out, "VITEST_MAX_WORKERS"), "{os}: the two counts are one budget");
            assert!(
                !oversubscribed(share, workers, cores_n - kept),
                "{os}: {share} jobs x {workers} e2e and vitest workers on {cores} cores"
            );
            // No exception: macOS's former 8 threads (3 x 8 on 12 usable cores) were removed on 2026-11-24.
            assert!(
                !oversubscribed(share, threads, cores_n - kept),
                "{os}: {share} jobs x {threads} test threads on {cores} cores"
            );
        }
    }

    #[test]
    fn the_invariant_catches_the_layout_that_slowed_windows() {
        // Positive control: Windows before 2026-11-20 ran 3 jobs x 8 threads on 16 cores (runs 8335 against 8359).
        assert!(oversubscribed(3, 8, 16));
        assert!(!oversubscribed(3, 5, 16));
        // The same for the shared Mac before 2026-11-24: 3 jobs x 8 threads on the 12 cores left after the 2 kept for agents.
        assert!(oversubscribed(3, 8, 14 - 2));
        assert!(!oversubscribed(3, 4, 14 - 2));
    }

    /// The layout data, not a copy of it: every class's lanes x build jobs and lanes x test threads fit its usable cores, and a
    /// class table that gave a class a fixed thread count above its share would fail here (positive control below).
    #[test]
    fn the_class_table_has_no_fixed_test_threads_that_break_the_core_share() {
        for (os, cores) in [("Linux", 30), ("Windows", 16), ("macOS", 14)] {
            let layout = declared().unwrap().layout(os);
            if let Some(t) = layout.test_threads {
                let (share, kept) = (layout.jobs_per_host, layout.reserved_cores);
                assert!(
                    !oversubscribed(share, t, cores - kept),
                    "{os}: fixed {t} test threads x {share} jobs on {cores} cores"
                );
            }
            assert_eq!(layout.cores, Some(cores), "{os}: the cores this test assumes are the layout's");
        }
    }

    #[test]
    fn the_runners_worker_count_wins_and_a_host_it_oversubscribes_is_warned_with_both_numbers() {
        let linux = [("RUNNER_OS", "Linux"), ("PADDOCK_CI_TEST_WORKERS", "3")];
        let (code, out, err) = go("1", &Fixed("30", "65536"), &linux);
        assert_eq!(code, 0);
        assert!(out.contains("PADDOCK_E2E_WORKERS=3\nVITEST_MAX_WORKERS=3\n"), "{out}");
        assert!(
            err.contains("PADDOCK_E2E_WORKERS=3 (the runner's PADDOCK_CI_TEST_WORKERS)"),
            "{err}"
        );
        assert!(!out.contains("::warning::"), "6 jobs x 3 workers fit 30 cores: {out}");
        // Positive control: 6 jobs x 8 workers on 30 cores is the oversubscription ER-48 names.
        let (_, out, _) = go(
            "1",
            &Fixed("30", "65536"),
            &[("RUNNER_OS", "Linux"), ("PADDOCK_CI_TEST_WORKERS", "8")],
        );
        assert!(
            out.contains("::warning::build-jobs: PADDOCK_CI_TEST_WORKERS is 8 and the host runs 6 jobs at once: 48 workers on 30 cores")
                && out.contains("lower it to 5 or fewer"),
            "{out}"
        );
        // It still writes the number (the warning does not decide for the runner).
        assert!(out.contains("PADDOCK_E2E_WORKERS=8\n"), "{out}");
    }

    #[test]
    fn a_bad_worker_count_is_an_error_line() {
        for bad in ["0", "08", "x"] {
            let (code, out, _) = go(
                "1",
                &Fixed("30", "65536"),
                &[("RUNNER_OS", "Linux"), ("PADDOCK_CI_TEST_WORKERS", bad)],
            );
            assert_eq!(code, 1, "{bad}");
            assert!(
                out.starts_with("::error::PADDOCK_CI_TEST_WORKERS must be a whole number >= 1"),
                "{out}"
            );
        }
    }

    #[test]
    fn a_failure_is_one_error_line_with_a_next_step() {
        let (code, out, _) = go("0", &Fixed("4", "8192"), &[]);
        assert_eq!(code, 1);
        assert_eq!(out.lines().count(), 1);
        assert!(out.starts_with("::error::the split") && out.contains(" Next step: "), "{out}");
    }

    #[test]
    fn a_negative_share_still_gives_one_job() {
        let (_, out, _) = go("1", &Fixed("2", "8192"), &[("RUNNER_OS", "macOS")]);
        assert!(
            out.contains("CARGO_BUILD_JOBS=1\n") && out.contains("NEXTEST_TEST_THREADS=1"),
            "{out}"
        );
    }
    /// User decision 175: the numbers come from the declared file, not from the code. A fleet with other numbers gives other jobs.
    #[test]
    fn the_declared_layout_decides_and_an_unreadable_one_is_not_held() {
        let fleet = Fleet::parse(
            "[default]\njobs_per_host = 1\nreserved_cores = 0\nreserved_ram_mb = 0\nrustc_mb = 1\n[class.Lab]\njobs_per_host = 2\nreserved_cores = 4\ncores = 20\n",
        );
        let env: HashMap<String, String> = [("RUNNER_OS".to_string(), "Lab".to_string())].into();
        let args = BuildJobsArgs { split: "1".into() };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run_with(&env, &fleet, &Fixed("20", "65536"), false, &args, &mut out, &mut err), 0);
        let out = String::from_utf8(out).unwrap();
        // (20 cores - 4 kept) / 2 jobs per host; the same host with the class's own core count warns nothing.
        assert!(out.starts_with("CARGO_BUILD_JOBS=8\nNEXTEST_TEST_THREADS=8\n"), "{out}");
        assert!(!out.contains("::warning::"), "{out}");
        // ER-48: another core count than the class declares is named.
        let (mut out, mut err) = (Vec::new(), Vec::new());
        run_with(&env, &fleet, &Fixed("24", "65536"), false, &args, &mut out, &mut err);
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("the Lab layout documents 20 cores, this host has 24")
        );
        // Positive control for the check below: with a readable file the same host sets the variable.
        // A layout that cannot be read: nothing is guessed, cargo keeps its default, one warning with the next step.
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(
            &env,
            &Err("docs/ci-fleet.toml cannot be read (gone)".into()),
            &Fixed("20", "65536"),
            false,
            &args,
            &mut out,
            &mut err,
        );
        let out = String::from_utf8(out).unwrap();
        assert_eq!(code, 0);
        assert!(
            out.starts_with("::warning::build-jobs: the fleet layout is not held (docs/ci-fleet.toml cannot be read (gone))"),
            "{out}"
        );
        assert!(!out.contains("CARGO_BUILD_JOBS="), "{out}");
        // On a CI runner the same unreadable layout fails the step (positive control of the warning above, ER-33, ER-48).
        let mut ci = env.clone();
        ci.insert("GITHUB_ACTIONS".into(), "true".into());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(
            &ci,
            &Err("docs/ci-fleet.toml cannot be read (gone)".into()),
            &Fixed("20", "65536"),
            false,
            &args,
            &mut out,
            &mut err,
        );
        let out = String::from_utf8(out).unwrap();
        assert_eq!(code, 1, "{out}");
        assert!(
            out.starts_with("::error::build-jobs: the fleet layout is not held (docs/ci-fleet.toml cannot be read (gone))"),
            "{out}"
        );
        assert!(!out.contains("CARGO_BUILD_JOBS="), "{out}");
        // The runner's own PADDOCK_CI_BUILD_JOBS needs no layout.
        let mut with = env.clone();
        with.insert("PADDOCK_CI_BUILD_JOBS".into(), "4".into());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        run_with(&with, &Err("gone".into()), &Fixed("20", "65536"), false, &args, &mut out, &mut err);
        assert!(String::from_utf8(out).unwrap().starts_with("CARGO_BUILD_JOBS=4\n"));
    }
}
