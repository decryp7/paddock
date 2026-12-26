//! `dev ci dyno-linux-units`: Dyno's release step 2c in CI (user decision 2026-11-26: no VM or container on the developer's Mac, so
//! the OrbStack machine this check used to drive is gone). The benchmark-unit tests (ADR 0030 D5) run on the Linux runner in the
//! `linux-units` job of `dyno-release.yml`. They need a systemd user manager and are `#[ignore]`d in a plain `cargo test`. Where the
//! job's container has none (always, by design: user decision 159, 2026-11-29), the check is NOT MEASURED, never a pass (ER-33): the
//! job is skipped (user decision 293, 2026-12-07; it was a notice with exit 0 under decision 159), and the installers verdict and the release do not count it. Ported behaviour for behaviour from the shell script of the branch chore/dyno-linux-units-on-ci (f36010990), which never landed:
//!
//! 1. `XDG_RUNTIME_DIR` is the caller's, or `/run/user/<uid>` when it is unset or empty.
//! 2. `systemctl --user is-system-running` gives the manager's state (a machine without `systemctl`, a non-zero exit and any stderr are not
//!    an error here: a state that is then empty is said as `none`). The line `linux-units: user manager: <state>` is printed first. A
//!    `systemctl` that could not be started, was ended or whose answer came cut leaves the state `not known`, with the reason.
//! 3. `running` and `degraded` are a manager. Any other state ends with the line [`NOT_MEASURED_LINE`] and exit 6 (the state is in the
//!    first line and the report's JSON; the tests do not run).
//! 4. In `apps/dyno`, `cargo test -p dyno-agent --test bench_units -- --ignored --test-threads=1`, its output streamed. Passing prints
//!    `linux-units: passed` and exits 0. Failing tests are a finding and cargo that cannot start is a broken check; [`MODE`]`.exit` (rule
//!    113, user decision 288) turns them into an exit code: report-only, a finding is one `::warning::` line and exit
//!    0, a check that could not run is `::error::` and exit 7. The job has no `continue-on-error` (it hid the broken case as well).
//!    Step 3, no manager, is "measured nothing": exit 6 ([`MODE`]`.exit`). In CI it never gets there: the workflow's plan job runs
//!    `dev ci dyno-linux-units --probe` first (`manager=true|false` to `$GITHUB_OUTPUT`) and `linux-units` runs only when its `if:` reads
//!    `true`, so with no manager the job shows as skipped, never green or red (user decision 293, which replaces decision 159's notice).
//!
//! New against the script: the cargo run has a time limit (ER-32), a hang detector with a wide margin and no measurement yet:
//! the job has never run on the runner (UNVERIFIED), so its first run is the measurement.

use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use crate::locks_guard::{Mode, Seen};
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The hang detector of the cargo run: one hour. Not a speed limit and not measured (the job has no green run on the runner yet,
/// ER-12): the tests of `bench_units.rs` each wait for a few seconds, so a run that takes an hour is a hang.
const CARGO_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Arguments of `dev ci dyno-linux-units`.
#[derive(Args, Debug)]
pub struct DynoLinuxUnitsArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Only say whether a user manager exists: `manager=true|false` to `$GITHUB_OUTPUT`, exit 0. The workflow's `linux-units` job reads it
    /// in its `if:` (user decision 293), so the job is skipped where there is none. When it is not known, the job is let run: it asks again
    /// and is red (`not measured`) if it still can't tell, where a skipped job would look like a machine without a manager.
    #[arg(long)]
    pub probe: bool,
}

/// The mode of the check: report-only (its job is optional and the release does not count it, rule 54). It cannot be shown to work now:
/// the job's container has no systemd user manager (decision 159), so it always ends NOT MEASURED, and no `dyno-release.yml` run exists
/// among the newest 500 runs of 2026-12-23. Dyno leaves Tauri and its old UI (decisions 934 and 935), so by the end date below the job
/// is either measured and set to [`Mode::Gate`] or deleted with the Dyno release path. Report-only never means green when it could not run.
// report-only: since 2026-12-23 until 2027-01-06 -- no run can measure it (no systemd user manager in the job's container)
pub const MODE: Mode = Mode::ReportOnly;

/// What the step needs from the machine.
pub trait Machine {
    /// The caller's user id (`id -u`), or why it is not known.
    fn uid(&self) -> Result<String, String>;
    /// What `systemctl --user is-system-running` says, trimmed; empty when there is no systemd or it printed nothing; else why it is not known.
    fn manager_state(&self, runtime_dir: &str) -> Result<String, String>;
    /// Runs the benchmark-unit tests in `dir`, their output streamed; `Ok(passed)`, `Err` when cargo could not start.
    fn bench_tests(&self, dir: &Path, runtime_dir: &str) -> Result<bool, String>;
}

/// `XDG_RUNTIME_DIR` as the caller has it, else `/run/user/<uid>` (the shell's `${XDG_RUNTIME_DIR:-/run/user/$(id -u)}`).
pub fn runtime_dir(env: &HashMap<String, String>, uid: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    match env.get("XDG_RUNTIME_DIR") {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => uid().map(|uid| format!("/run/user/{uid}")),
    }
}

/// The runtime folder and the state of the user manager in it, or why the state is not known.
fn look(machine: &dyn Machine, env: &HashMap<String, String>) -> Result<(String, String), String> {
    let dir = runtime_dir(env, || machine.uid())?;
    let state = machine.manager_state(&dir)?;
    Ok((dir, state))
}

/// The state in a run of `systemctl --user is-system-running`. Its exit code says nothing more (`degraded` ends with 1); a machine without
/// `systemctl` has no manager.
fn state_of(ran: Result<paddock_proc::Output, paddock_proc::RunError>) -> Result<String, String> {
    match ran {
        Ok(out) => Ok(out.stdout().text()?.trim().to_string()),
        Err(paddock_proc::RunError::NotFound(_)) => Ok(String::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether `is-system-running` names a usable user manager.
pub fn has_manager(state: &str) -> bool {
    matches!(state, "running" | "degraded")
}

/// The line that ends a run without a manager: not measured, exit 6. In CI the job is skipped before it gets here (user decision 293).
pub const NOT_MEASURED_LINE: &str = "::error::linux-units: not measured: no systemd user manager on this machine. Next step: run it on a Linux machine with a user session (apps/dyno/docs/releasing.md, step 2c); CI skips the job where there is none (decision 293).";

/// The line that ends a run whose tests failed.
pub const FAILED_LINE: &str = "::warning::linux-units: the benchmark unit tests failed: read the output above; the Linux runner must not ship units until they pass (docs/linux.md)";

/// The step against `machine`: progress lines to `out` as they happen; the exit code and the last line in the report.
pub fn run(machine: &dyn Machine, env: &HashMap<String, String>, root: &Path, out: &mut dyn Write) -> Report {
    let not_measured = Seen {
        nothing_measured: true,
        ..Seen::default()
    };
    let (dir, state) = match look(machine, env) {
        Ok(seen) => seen,
        Err(why) => {
            let _ = writeln!(out, "linux-units: user manager: not known");
            let text = format!(
                "::error::linux-units: not measured: whether a systemd user manager is on this machine is not known: {why}. Next step: run this again; if it says the same, run `systemctl --user is-system-running` there."
            );
            return Report::new(json!({"outcome": "not measured", "manager": null}), text).with_exit(MODE.exit(not_measured));
        }
    };
    let _ = writeln!(out, "linux-units: user manager: {}", if state.is_empty() { "none" } else { &state });
    let report = |exit: Exit, outcome: &str, text: String| Report::new(json!({"outcome": outcome, "manager": state}), text).with_exit(exit);
    if !has_manager(&state) {
        return report(MODE.exit(not_measured), "not measured", NOT_MEASURED_LINE.to_string());
    }
    match machine.bench_tests(&root.join("apps/dyno"), &dir) {
        Ok(true) => report(Exit::Ok, "passed", "linux-units: passed".to_string()),
        Ok(false) => report(
            MODE.exit(Seen {
                findings: true,
                ..Seen::default()
            }),
            "failed",
            FAILED_LINE.to_string(),
        ),
        Err(why) => report(
            MODE.exit(Seen {
                broken: true,
                ..Seen::default()
            }),
            "broken",
            format!(
                "::error::linux-units: cargo could not run: {why} Next step: install cargo on this runner; the check is red, never green, when it cannot run (rule 113)."
            ),
        ),
    }
}

/// `--probe`: whether a user manager exists. The report says it; the second value is what the workflow's `if:` reads: whether the job runs.
pub fn probe(machine: &dyn Machine, env: &HashMap<String, String>) -> (Report, bool) {
    let (_, state) = match look(machine, env) {
        Ok(seen) => seen,
        Err(why) => {
            let text = format!("::warning::linux-units: user manager: not known ({why}). The job runs and asks again");
            return (Report::new(json!({"manager": null, "state": null, "why": why}), text), true);
        }
    };
    let has = has_manager(&state);
    let text = format!(
        "linux-units: user manager: {} ({})",
        if state.is_empty() { "none" } else { &state },
        if has { "the job runs" } else { "the job is skipped" }
    );
    (Report::new(json!({"manager": has, "state": state}), text), has)
}

/// The real machine.
struct Real {
    env: HashMap<String, String>,
}

impl Real {
    fn tool(&self, program: &str) -> ToolCall {
        ToolCall::new(program)
            .pass(NETWORK_ENV.iter().copied())
            .pass(["DBUS_SESSION_BUS_ADDRESS"])
    }
}

impl Machine for Real {
    fn uid(&self) -> Result<String, String> {
        let ran = self
            .tool("id")
            .args(["-u"])
            .timeout(Duration::from_secs(30))
            .run(&self.env, &mut std::io::sink())?;
        if ran.success {
            Ok(ran.stdout?.trim().to_string())
        } else {
            Err(format!("`id -u` gave no user id ({}): {}", ran.how, ran.stderr.trim()))
        }
    }

    fn manager_state(&self, runtime_dir: &str) -> Result<String, String> {
        let asked = self
            .tool("systemctl")
            .args(["--user", "is-system-running"])
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .command(&self.env);
        state_of(paddock_proc::run_bounded(asked, paddock_proc::Limits::new(Duration::from_secs(60))))
    }

    fn bench_tests(&self, dir: &Path, runtime_dir: &str) -> Result<bool, String> {
        let call = self
            .tool("cargo")
            .args([
                "test",
                "-p",
                "dyno-agent",
                "--test",
                "bench_units",
                "--",
                "--ignored",
                "--test-threads=1",
            ])
            .pass(crate::child_env::PASS.iter().copied())
            .pass(["RUST_*", "LD_LIBRARY_PATH"])
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .cwd(dir)
            .timeout(CARGO_TIMEOUT)
            .output(Output::Stream);
        call.run(&self.env, &mut std::io::stdout()).map(|r| r.success)
    }
}

/// `dev ci dyno-linux-units`, against the real machine.
pub fn command(a: &DynoLinuxUnitsArgs) -> Result<Report, CliError> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let root = match &a.root {
        Some(r) => r.clone(),
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("current folder: {e}")))?;
            crate::worktree::git::git_at(&cwd)
                .text(&["rev-parse", "--show-toplevel"])
                .map(|t| PathBuf::from(t.trim()))
                .map_err(|e| CliError::failure(format!("dyno-linux-units: {e}")))?
        }
    };
    if a.probe {
        let (report, has) = probe(&Real { env: env.clone() }, &env);
        if let Some(path) = env.get("GITHUB_OUTPUT").filter(|p| !p.is_empty()) {
            use std::io::Write as _;
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
                .and_then(|mut f| writeln!(f, "manager={has}"))
                .map_err(|e| CliError::failure(format!("linux-units --probe: {path} cannot be written: {e}")))?;
        }
        return Ok(report);
    }
    Ok(run(&Real { env: env.clone() }, &env, &root, &mut std::io::stdout()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Fake {
        uid: Result<&'static str, &'static str>,
        state: Result<&'static str, &'static str>,
        passes: Result<bool, &'static str>,
        cargo_calls: Cell<u32>,
        seen: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(state: &'static str, passes: Result<bool, &'static str>) -> Fake {
            Fake {
                uid: Ok("1234"),
                state: Ok(state),
                passes,
                cargo_calls: Cell::new(0),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl Machine for Fake {
        fn uid(&self) -> Result<String, String> {
            self.uid.map(str::to_string).map_err(str::to_string)
        }
        fn manager_state(&self, runtime_dir: &str) -> Result<String, String> {
            self.seen.borrow_mut().push(runtime_dir.to_string());
            self.state.map(str::to_string).map_err(str::to_string)
        }
        fn bench_tests(&self, dir: &Path, runtime_dir: &str) -> Result<bool, String> {
            self.cargo_calls.set(self.cargo_calls.get() + 1);
            self.seen.borrow_mut().push(format!("{} {runtime_dir}", dir.display()));
            self.passes.map_err(str::to_string)
        }
    }

    fn go(f: &Fake, env: &[(&str, &str)]) -> (Report, String) {
        let env: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut out = Vec::new();
        let r = run(f, &env, Path::new("repo"), &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn a_running_or_degraded_manager_runs_the_tests_in_apps_dyno_and_a_pass_exits_0() {
        for state in ["running", "degraded"] {
            let f = Fake::new(state, Ok(true));
            let (r, out) = go(&f, &[("XDG_RUNTIME_DIR", "/run/user/7")]);
            assert_eq!(r.exit, Exit::Ok);
            assert_eq!(out, format!("linux-units: user manager: {state}\n"));
            assert_eq!(r.text, "linux-units: passed");
            assert_eq!(
                f.seen.borrow().last().unwrap(),
                &format!("{} /run/user/7", Path::new("repo").join("apps/dyno").display())
            );
        }
    }

    /// Positive control (ER-33): hide the manager and the step is not measured (exit 6, never a pass) and cargo never ran. CI skips the job
    /// before this (decision 293), so a run here is by hand.
    #[test]
    fn no_manager_is_not_measured_exit_6_and_the_tests_do_not_run() {
        for state in ["", "offline", "stopping", "starting", "maintenance", "initializing", "unknown"] {
            let f = Fake::new(state, Ok(true));
            let (r, out) = go(&f, &[]);
            assert_eq!(r.exit, Exit::NotMeasured, "{state:?}");
            assert_eq!(r.text, NOT_MEASURED_LINE, "{state:?}");
            assert_eq!(f.cargo_calls.get(), 0, "{state:?}");
            assert!(
                out.contains(&format!("user manager: {}", if state.is_empty() { "none" } else { state })),
                "{out}"
            );
        }
    }

    /// Decision 293: `--probe` says `manager=true` only for running or degraded, and never runs cargo.
    #[test]
    fn the_probe_says_whether_a_manager_exists_and_runs_no_tests() {
        for (state, want) in [
            ("running", true),
            ("degraded", true),
            ("", false),
            ("offline", false),
            ("starting", false),
        ] {
            let f = Fake::new(state, Ok(true));
            let (r, has) = probe(&f, &HashMap::new());
            assert_eq!((has, r.exit, f.cargo_calls.get()), (want, Exit::Ok, 0), "{state:?}");
            assert_eq!(r.data["manager"], want);
        }
    }

    /// What a run of `systemctl` says: its words whatever its exit code; no `systemctl` is no manager; anything it could not say is not known.
    #[test]
    fn a_state_is_known_only_from_a_whole_answer_or_from_a_machine_without_systemctl() {
        use paddock_proc::{Outcome, Output, RunError};
        let ran = |code: u8, text: &str| Output::fake(Outcome::fake_exit(code), text, "Failed to connect to bus");
        let ended = || Output::fake(Outcome::TimedOut, "", "").cut_stdout();
        for (what, ran, want) in [
            ("a manager", Ok(ran(0, "running\n")), Some("running")),
            ("a manager with a failed unit", Ok(ran(1, "degraded\n")), Some("degraded")),
            ("no bus", Ok(ran(1, "")), Some("")),
            ("offline", Ok(ran(1, "offline\n")), Some("offline")),
            ("no systemd", Err(RunError::NotFound("systemctl".into())), Some("")),
            ("a time-out", Ok(ended()), None),
            ("a cut answer", Ok(ran(0, "runn").cut_stdout()), None),
            ("a cut answer after exit 1", Ok(ran(1, "").cut_stdout()), None),
            ("not allowed", Err(RunError::PermissionDenied("systemctl".into())), None),
            (
                "not started",
                Err(RunError::Spawn("systemctl".into(), std::io::Error::other("no memory"))),
                None,
            ),
        ] {
            assert_eq!(state_of(ran).ok().as_deref(), want, "{what}");
        }
    }

    /// An unknown state is never "none": the probe says why and lets the job run, and the job is red and starts no test.
    #[test]
    fn a_state_that_is_not_known_is_said_with_its_reason_and_the_job_is_not_skipped() {
        let mut no_state = Fake::new("", Ok(true));
        no_state.state = Err("systemctl was ended");
        let mut no_uid = Fake::new("running", Ok(true));
        no_uid.uid = Err("id was ended");
        for (f, why) in [(no_state, "systemctl was ended"), (no_uid, "id was ended")] {
            let (r, runs) = probe(&f, &HashMap::new());
            assert!(runs, "a skipped job would say that there is no manager");
            assert!(
                r.text.starts_with("::warning::") && r.text.contains("not known") && r.text.contains(why),
                "{}",
                r.text
            );
            assert!(!r.text.contains("none"), "{}", r.text);
            let (r, out) = go(&f, &[]);
            assert_eq!(r.exit, Exit::NotMeasured);
            assert!(r.text.starts_with("::error::") && r.text.contains(why), "{}", r.text);
            assert_eq!(out, "linux-units: user manager: not known\n");
            assert_eq!(f.cargo_calls.get(), 0);
        }
    }

    /// Rule 113: failing tests are a finding (a warning, exit 0 while report-only); cargo that cannot start is a
    /// broken check, exit 7, never the finding's green.
    #[test]
    fn failing_tests_are_a_warning_and_a_cargo_that_cannot_start_is_check_broken() {
        let f = Fake::new("running", Ok(false));
        let (r, _) = go(&f, &[]);
        assert_eq!(r.exit, Exit::Ok);
        assert_eq!(r.text, FAILED_LINE);
        assert!(r.text.starts_with("::warning::"), "{}", r.text);
        let f = Fake::new("running", Err("cargo is not installed on this runner (or not on PATH)."));
        let (r, _) = go(&f, &[]);
        assert_eq!(r.exit, Exit::CheckBroken);
        assert!(
            r.text.contains("cargo could not run") && r.text.contains("Next step:"),
            "{}",
            r.text
        );
        assert_eq!(MODE, Mode::ReportOnly);
    }

    #[test]
    fn the_runtime_dir_is_the_callers_else_run_user_uid_and_an_empty_value_counts_as_unset() {
        let env = |v: Option<&str>| -> HashMap<String, String> {
            v.map(|v| ("XDG_RUNTIME_DIR".to_string(), v.to_string())).into_iter().collect()
        };
        assert_eq!(runtime_dir(&env(Some("/x")), || unreachable!()).unwrap(), "/x");
        assert_eq!(runtime_dir(&env(Some("")), || Ok("42".into())).unwrap(), "/run/user/42");
        assert_eq!(runtime_dir(&env(None), || Ok("42".into())).unwrap(), "/run/user/42");
    }
}
