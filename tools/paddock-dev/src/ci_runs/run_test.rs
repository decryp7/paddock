// ci-runs-reader: `ci run-test`, one test run N times on a chosen OS's runner, and the read of its stress log
//! `ci run-test` (user decision 753): an on-demand run of one test (a nextest filterset) N times on one OS's CI runner, the way to
//! measure a suspected flake or a platform failure without a whole `ci.yml` run.
//!
//! It dispatches [`WORKFLOW`] (workflow_dispatch only) on a pushed branch with the inputs [`INPUTS`]; the workflow checks out lean,
//! builds only that workspace's test binaries and runs `cargo nextest run --workspace <flags> --profile ci --retries 0 --stress-count N
//! -E <filter>`, the flags (features, nextest config) from `ci nextest-args`, the workspace contract's that CI's leg reads too (ER-62),
//! through the same setup actions as `ci.yml`'s test jobs (job isolation, kept clone, build folder, setup-rust, host-tools) and the
//! same hang guard (the workspace's nextest `ci` profile with its slow-timeouts), and uploads the results as [`ARTIFACT`].
//!
//! The pieces are reused, never copied (ER-22): the dispatch is [`crate::queue::real::dispatch_held`] (the runner-busy guard of
//! `ci dispatch`, the `dispatch_id` token and the run found by that token: the handle held, ER-51), the wait is
//! [`crate::wait::CiRunProbe`] under the one `--max`, the jobs and logs are read through [`super::client::Client`], and a failed step's
//! first error is [`super::step_log::first_error`]. The server and the repository are the `ci` commands' `--server` and `--repo`
//! (their defaults are [`crate::ci_server`]'s); the workflow file is read from the checkout's `.gitea/workflows`, as `ci dispatch`
//! reads it.
//!
//! The report: each selected test's passes and failures over the iterations, each failure's iteration and first error (the panic
//! message the log prints under it), the iterations' totals from nextest's own summary, the job's page and whether the artifact is
//! there. Green only when every planned iteration ran and passed; any failed iteration is red; anything else (no stress summary, fewer
//! iterations, the job failing outside the tests, no job at all) is not measured, never a pass (ER-33). Exit 0, 5 red, 6 not measured.
//!
//! With `--app`, `--spec` and `--project` it repeats one browser test of an app instead ([`browser`]): the same workflow, dispatch, reader and
//! verdict; the kit's repeat reporter prints each repeat in nextest's form.
//!
//! Never on `main` or a train: those runs are what a landing reads, and this one tests a branch's question, not a landing.

pub mod browser;
pub mod new;
#[cfg(test)]
mod tests;

use crate::ci_runs::client::{Client, TimedJob};
use crate::job_outcome::JobOutcome;
use crate::log_text::plain;
use paddock_cli::Exit;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

/// The workflow file in `.gitea/workflows`.
pub const WORKFLOW: &str = "run-test.yml";

/// The inputs the command sends, besides the `dispatch_id` the dispatch adds: the workflow declares exactly these (a tree test holds
/// the two equal, `tests/it/run_test_workflow.rs`).
pub const INPUTS: [&str; 8] = ["os", "workspace", "filter", "stress", "load", "app", "spec", "project"];

/// The artifact the workflow uploads: the nextest log and the JUnit report of the run; for a browser test its log and the failed repeats' traces.
pub const ARTIFACT: &str = "run-test-results";

/// How long a run under load is waited on before the landings are asked again (a poll interval, not a limit).
pub const YIELD_LOOK: Duration = Duration::from_secs(30);

/// What watching a run ended with (decision 851).
#[derive(Debug)]
pub(super) enum Judged {
    /// The run finished and was read; a green read without its load is already `not measured` ([`RunReport::require_load`]).
    Read(Box<RunReport>),
    /// A landing holds the runner: the run was ended through its own cancel URL (`cancelled` says how) and is not measured.
    Yielded {
        /// The landing, in words.
        who: String,
        /// How the run's own cancel went.
        cancelled: String,
    },
    /// The run did not finish within the time left.
    TimedOut(String),
    /// The wait could not be made, or the run could not be read.
    Broken(String),
}

/// What [`watch`] needs to know of the run.
pub(super) struct Watching<'a> {
    /// The server, repository and token.
    pub target: super::dispatch::Target<'a>,
    /// The run.
    pub run: u64,
    /// The `os` input it was sent with (its runner).
    pub os: &'a str,
    /// The copies of the suite it runs beside; a run with none is not preempted.
    pub load: u8,
    /// The time left of `--max`.
    pub within: Duration,
    /// How long the run is waited on before the landings are asked again.
    pub look: Duration,
}

/// Waits for the run in pieces of `w.look`, asking the landings between them while a load runs beside the stress selection: a landing that
/// holds its runner ends this run through its own cancel URL (decision 851). Then reads the run with `reader` and applies
/// [`RunReport::require_load`], so a green stress run without its load is never green.
pub(super) fn watch(
    http: &mut dyn crate::http::Http,
    w: &Watching<'_>,
    clock: &mut dyn crate::wait::Clock,
    read_workflow: super::dispatch::ReadWorkflow<'_>,
    local: &super::dispatch::LocalLanding,
    reader: &mut dyn FnMut(&mut dyn crate::http::Http) -> Result<RunReport, String>,
) -> Judged {
    let t = &w.target;
    let mut spent = Duration::ZERO;
    loop {
        let piece = if w.load > 0 {
            w.look.min(w.within.saturating_sub(spent))
        } else {
            w.within
        };
        let mut probe = crate::wait::CiRunProbe::new(http, t.server, t.repo, w.run, t.token.to_string());
        match crate::wait::wait_for(&mut probe, clock, piece, POLL, &mut std::io::stderr()) {
            crate::wait::Outcome::Done { .. } | crate::wait::Outcome::Failed { .. } => break,
            crate::wait::Outcome::TimedOut { last, .. } => {
                spent += piece;
                if w.load == 0 || spent >= w.within {
                    return Judged::TimedOut(last);
                }
                match super::dispatch::landing_holds(http, t, WORKFLOW, w.os, read_workflow, local) {
                    Ok(None) => {}
                    Ok(Some(who)) => {
                        let cancelled = match super::cancel::cancel_run(http, t.server, t.repo, t.token, w.run) {
                            Ok(c) => format!("{c:?}"),
                            Err(e) => format!("its cancel failed ({e}); cancel it by hand: ./dev ci cancel {}", w.run),
                        };
                        return Judged::Yielded { who, cancelled };
                    }
                    // A look that failed is not a landing; the next piece asks again.
                    Err(e) => eprintln!("::warning::run-test: the landings could not be read ({e}); asking again"),
                }
            }
            crate::wait::Outcome::Broken { error, .. } => return Judged::Broken(format!("could not be watched: {error}")),
        }
    }
    match reader(http) {
        Ok(mut report) => {
            report.require_load(w.load);
            Judged::Read(Box::new(report))
        }
        Err(e) => Judged::Broken(format!("could not be read: {e}")),
    }
}

/// How often the run is looked at while it runs: a poll interval, not a time limit (the one limit is --max).
pub const POLL: Duration = Duration::from_secs(15);

/// The most iterations one run takes: a bound on a typed number, not a speed limit (the job's own timeout is the backstop).
pub const MAX_STRESS: u32 = 1000;
/// How often `--new` repeats each new or changed test on each system when `--stress` is not given (decision 848).
pub const NEW_STRESS_DEFAULT: u32 = 20;

/// The copies of the rest of the suite that run beside a stress selection unless `--load` says otherwise (decision 851).
pub const DEFAULT_LOAD: u8 = 1;

/// The longest filterset accepted: a bound on input that goes into a workflow input.
pub const MAX_FILTER: usize = 2000;

/// The OS whose runner runs the test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Os {
    /// The Linux runner (the CI image).
    Linux,
    /// The Mac runner.
    Macos,
    /// The Windows runner.
    Windows,
}

impl Os {
    /// The workflow's `os` input value.
    pub fn input(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "macos",
            Os::Windows => "windows",
        }
    }
}

/// The command line.
#[derive(Debug, Clone, clap::Args)]
pub struct RunTestArgs {
    /// The OS whose CI runner runs the test.
    #[arg(long, value_enum, required_unless_present = "new")]
    pub os: Option<Os>,
    /// The Cargo workspace folder, relative to the repository root: `crates`, `tools/paddock-dev`, `apps/<app>` (it must have a
    /// `Cargo.toml` with `[workspace]` and a `.config/nextest.toml` with a `ci` profile at the ref).
    #[arg(long, required_unless_present_any = ["app", "new"], requires = "filter")]
    pub workspace: Option<String>,
    /// The nextest filterset of the test(s), for example `test(=wait::tests::a_run_that_never_ends_times_out)`.
    #[arg(long, requires = "workspace")]
    pub filter: Option<String>,
    /// A browser test instead: the app (its folder under `apps/`) whose `playwright.config.ts` has it. Linux only (the CI image holds
    /// Playwright's browsers).
    #[arg(long, requires_all = ["spec", "project"], conflicts_with_all = ["workspace", "filter"])]
    pub app: Option<String>,
    /// The browser test: its spec file relative to the folder of the app's Playwright config, and its line, for example
    /// `e2e/flows.spec.ts:743`.
    #[arg(long, value_name = "FILE:LINE", requires = "app")]
    pub spec: Option<String>,
    /// The Playwright project (the browser) it runs in, for example `webkit`.
    #[arg(long, requires = "app")]
    pub project: Option<String>,
    /// How many times the selection runs, 1 to 1000 (nextest's `--stress-count`); a browser test 1 to 200 (Playwright's `--repeat-each`).
    /// Required, except with `--new`: default 20 with --new (decision 848).
    #[arg(long, visible_alias = "repeat", required_unless_present = "new")]
    pub stress: Option<u32>,
    /// Instead of one named test: the Rust tests this branch adds or renamed since `--base`, run on Linux and on Windows from the
    /// pushed branch head, each repeated `--stress` times (default 20 with `--new`), one run per workspace and system (`run_test::new`). Nothing found exits 0; too many or unreadable is not measured.
    #[arg(long, conflicts_with_all = ["app", "workspace", "filter", "os"])]
    pub new: bool,
    /// With `--new`: the revision the branch is compared with (default `origin/main`).
    #[arg(long, requires = "new", value_name = "REV")]
    pub base: Option<String>,
    /// How many copies of the rest of the workspace's suite run beside the stress selection, 0 to 2 (default 1, decision 851): a test that
    /// fails only on a busy runner runs on one. 0 runs the selection alone, as before. Rust tests only.
    #[arg(long, value_name = "COPIES", default_value_t = DEFAULT_LOAD)]
    pub load: u8,
    /// The pushed branch to run on (never `main` or `train/*`).
    #[arg(long = "ref", value_name = "BRANCH")]
    pub git_ref: String,
    /// The longest the whole command takes (a busy runner, then the run), for example 2h. The wait always ends.
    #[arg(long, value_name = "DURATION")]
    pub max: String,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    pub repo: String,
    /// The Gitea server.
    #[arg(long, default_value = super::SERVER)]
    pub server: String,
    /// The checkout whose `.gitea/workflows` and `origin/<ref>` are read (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<std::path::PathBuf>,
}

/// A checked request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The OS.
    pub os: Os,
    /// The workspace folder, without a trailing `/`; empty for a browser test.
    pub workspace: String,
    /// The filterset; empty for a browser test.
    pub filter: String,
    /// The browser test, when the request is for one.
    pub browser: Option<browser::BrowserTest>,
    /// The iterations.
    pub stress: u32,
    /// The copies of the rest of the suite that run beside it (0 for none; always 0 for a browser test).
    pub load: u8,
    /// The branch, without `refs/heads/`.
    pub git_ref: String,
    /// The longest the command takes.
    pub max: Duration,
}

impl Request {
    /// The workflow inputs, in [`INPUTS`]' order.
    pub fn inputs(&self) -> Vec<(String, String)> {
        let b = self.browser.clone().unwrap_or_default();
        let values = [
            self.os.input().to_string(),
            self.workspace.clone(),
            self.filter.clone(),
            self.stress.to_string(),
            self.load.to_string(),
            b.app,
            b.spec,
            b.project,
        ];
        INPUTS.iter().map(|k| k.to_string()).zip(values).collect()
    }

    /// What runs, for the log lines.
    fn what(&self) -> String {
        match &self.browser {
            Some(b) => format!("{} {} in {}", b.app, b.spec, b.project),
            None => format!("{} {}", self.workspace, self.filter),
        }
    }
}

/// The branch `r` names, or why it is refused: `main` and `train/*` are what a landing reads.
pub fn branch(r: &str) -> Result<String, String> {
    let b = r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim());
    if b == "main" {
        return Err("--ref main is refused: a run on main is what a landing reads; push a branch and run it there".into());
    }
    if b.starts_with("train/") {
        return Err(format!(
            "--ref {b} is refused: a train's runs are its landing's; run it on the member's own branch"
        ));
    }
    if !super::trial::valid_branch(b) {
        return Err(format!("--ref {b:?} is not a branch name (letters, digits, . _ - and /, no `..`)"));
    }
    Ok(b.to_string())
}

/// The workspace folder `w` names, or why it is refused: a relative path of plain folder names.
pub fn workspace(w: &str) -> Result<String, String> {
    let w = w.trim().trim_end_matches('/');
    let plain_part = |p: &str| !p.is_empty() && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if w.is_empty() || w.starts_with('/') || !w.split('/').all(plain_part) {
        return Err(format!(
            "--workspace {w:?} is not a folder of the repository (a relative path of plain folder names, like crates or apps/dyno)"
        ));
    }
    Ok(w.to_string())
}

/// The filterset, or why it is refused: one line, not empty, at most [`MAX_FILTER`] bytes.
pub fn filter(f: &str) -> Result<String, String> {
    let f = f.trim();
    if f.is_empty() {
        return Err("--filter is empty: name the test, for example test(=module::tests::name)".into());
    }
    if f.chars().any(char::is_control) {
        return Err("--filter holds a line break or a control character: give one filterset on one line".into());
    }
    if f.len() > MAX_FILTER {
        return Err(format!("--filter is {} bytes; the most is {MAX_FILTER}", f.len()));
    }
    Ok(f.to_string())
}

/// `--stress` is 1 to `most` (the one range check of `run-test` and `run-test --new`).
pub fn check_stress(stress: u32, most: u32) -> Result<u32, String> {
    if stress == 0 || stress > most {
        return Err(format!("--stress {stress} is out of range: use 1 to {most}"));
    }
    Ok(stress)
}

/// `--load` is 0 to [`super::stress_load::MAX_COPIES`].
pub fn check_load(load: u8) -> Result<u8, String> {
    if load > super::stress_load::MAX_COPIES {
        return Err(format!(
            "--load {load} is out of range: use 0 to {}",
            super::stress_load::MAX_COPIES
        ));
    }
    Ok(load)
}

/// How often `run-test --new` repeats each test: `--stress` when given, else [`NEW_STRESS_DEFAULT`]; checked the same way as `parse`.
pub fn new_stress(a: &RunTestArgs) -> Result<u32, String> {
    check_stress(a.stress.unwrap_or(NEW_STRESS_DEFAULT), MAX_STRESS)
}

/// Checks the command line (nothing is read or sent).
pub fn parse(a: &RunTestArgs) -> Result<Request, String> {
    let given = |v: &Option<String>| v.clone().unwrap_or_default();
    let browser = match &a.app {
        Some(app) => Some(browser::parse(app, &given(&a.spec), &given(&a.project))?),
        None => None,
    };
    let most = if browser.is_some() { browser::MAX_REPEATS } else { MAX_STRESS };
    let (os, stress) = (a.os.ok_or("--os is required")?, a.stress.ok_or("--stress is required")?);
    check_stress(stress, most)?;
    if browser.is_some() && os != Os::Linux {
        return Err(format!(
            "--os {} has no Playwright browsers: a browser test runs with --os linux (the CI image holds them)",
            os.input()
        ));
    }
    let max = crate::wait::parse_duration(&a.max)?;
    if max.is_zero() || max > crate::wait::MAX_LIMIT {
        return Err(format!("--max {} is out of range: use 1s to 24h", crate::wait::fmt_duration(max)));
    }
    Ok(Request {
        os,
        workspace: if browser.is_some() {
            String::new()
        } else {
            workspace(&given(&a.workspace))?
        },
        filter: if browser.is_some() {
            String::new()
        } else {
            filter(&given(&a.filter))?
        },
        load: if browser.is_some() { 0 } else { check_load(a.load)? },
        browser,
        stress,
        git_ref: branch(&a.git_ref)?,
        max,
    })
}

/// Reads a file of the ref's tree: `Ok(None)` when the tree has no such file.
pub type ReadAtRef<'a> = &'a dyn Fn(&str) -> Result<Option<String>, String>;

/// Whether the ref's tree can run the request: it has the workflow, the workspace is a Cargo workspace, and the workspace's nextest
/// configuration has the `ci` profile (the hang guard the workflow runs under); for a browser test, the app's Playwright config, the kit's
/// repeat reporter and the spec's line. `Err` names what is missing and the next step.
pub fn check_tree(read: ReadAtRef<'_>, req: &Request) -> Result<(), String> {
    let wf = format!(".gitea/workflows/{WORKFLOW}");
    if read(&wf)?.is_none() {
        return Err(format!(
            "{wf} is not on {}: merge origin/main into the branch (the workflow landed there) and push it",
            req.git_ref
        ));
    }
    if let Some(b) = &req.browser {
        return browser::check_tree(read, b, &req.git_ref);
    }
    let manifest = format!("{}/Cargo.toml", req.workspace);
    let text = read(&manifest)?.ok_or_else(|| format!("{manifest} is not on {}: --workspace names no Cargo workspace", req.git_ref))?;
    let t: toml::Table = text.parse().map_err(|e| format!("{manifest} is not TOML: {e}"))?;
    if !t.contains_key("workspace") {
        return Err(format!(
            "{manifest} has no [workspace]: --workspace names the workspace's root folder (crates, tools/paddock-dev, apps/<app>)"
        ));
    }
    let config = format!("{}/.config/nextest.toml", req.workspace);
    let has_ci = read(&config)?
        .and_then(|c| c.parse::<toml::Table>().ok())
        .is_some_and(|c| c.get("profile").and_then(|p| p.get("ci")).is_some_and(toml::Value::is_table));
    if !has_ci {
        return Err(format!(
            "{config} has no [profile.ci]: the run would have no hang guard (its slow-timeouts); add the profile to the workspace first"
        ));
    }
    Ok(())
}

// ---- the stress log ----

/// A test as nextest names it: the binary id and the test name.
pub type TestId = (String, String);

/// One failed iteration of a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The iteration (1-based).
    pub iteration: u32,
    /// How it ended (`FAIL`, `TIMEOUT`, `SIGSEGV`...).
    pub status: String,
    /// The first error its output shows (the panic and its message), `None` when the log holds none.
    pub error: Option<String>,
}

/// One test over the iterations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestRuns {
    /// Iterations it passed.
    pub passed: u32,
    /// Its failed iterations, in the log's order.
    pub failures: Vec<Failure>,
    /// Failed iterations the results file counts that the log does not list (no iteration, no error text to show).
    pub unlisted_failures: u32,
}

impl TestRuns {
    /// The iterations that failed.
    pub fn failed(&self) -> u32 {
        u32::try_from(self.failures.len())
            .unwrap_or(u32::MAX)
            .saturating_add(self.unlisted_failures)
    }

    /// The iterations of `asked` that gave no result of this test.
    pub fn not_run(&self, asked: u32) -> u32 {
        asked.saturating_sub(self.passed.saturating_add(self.failed()))
    }
}

/// nextest's own count of the iterations (`Summary [..] 3/3 stress run iterations: 3 passed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Iterations that ran.
    pub done: u32,
    /// Iterations asked.
    pub total: u32,
    /// Iterations in which every test passed.
    pub passed: u32,
    /// Iterations in which a test failed.
    pub failed: u32,
}

/// What a stress run's log shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StressLog {
    /// Each test that ran, by name.
    pub tests: BTreeMap<TestId, TestRuns>,
    /// nextest's summary, `None` when the log has none (the run did not end, or it was no stress run).
    pub summary: Option<Summary>,
}

fn re(p: &str) -> Regex {
    // The patterns are literals of this file, checked by the tests.
    #[allow(clippy::expect_used)]
    Regex::new(p).expect("a valid pattern")
}

/// A test's end in a stress run: status, `[iteration/total]`, `(n/m)`, binary id, test name. nextest pads both counters to the width of
/// the total (`( 1/16)`, `[ 1/10]`): run 11189 listed 7 of 16 tests because this pattern took `(\d+/\d+)` only, losing every test numbered below 10.
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    use crate::nextest_log::{ITERATION, POSITION};
    re(&format!(
        r"^\s*({})\s+\[[^\]]*\]\s+{ITERATION}\s+{POSITION}\s+(\S+)\s+(\S.*?)\s*$",
        *crate::nextest_log::STATUS_WORDS
    ))
});
/// Whether `line` is a test's end line of a stress run, the one question of the test over the recorded logs.
pub fn is_stress_status_line(line: &str) -> bool {
    STATUS.is_match(line)
}
/// nextest's last line of a stress run.
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*Summary \[[^\]]*\]\s+(\d+)/(\d+) stress run iterations?: (.*)$"));
/// The error of a failed repeat of a browser test (the kit's repeat-reporter.ts), whole on its line.
static REPEAT_ERROR: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*repeat error: (.+?)\s*$"));
/// Where a panic is reported; its message is the next line that is not empty.
static PANIC: LazyLock<Regex> = LazyLock::new(|| re(r"panicked at (.+?):?\s*$"));
/// A line that ends one test's output (the next status line, an iteration's summary, the run's summary).
static BOUNDARY: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(Stress test |Summary \[|(PASS|FAIL|SLOW|TIMEOUT|TMT|ABORT|LEAK|SIG[A-Z0-9]+)\s+\[)"));

/// The `<n> <word>` counts of a summary's tail (`2 passed, 4 failed`).
fn counts(tail: &str) -> BTreeMap<String, u32> {
    tail.split(',')
        .filter_map(|part| {
            let (n, word) = part.trim().split_once(' ')?;
            Some((word.trim().to_string(), n.parse().ok()?))
        })
        .collect()
}

/// Reads a stress run from a job log (a raw log or the recorder's trimmed one, [`super::record::trim_log`] keeps these lines).
/// `failure-output = "immediate-final"` prints each failure twice: an iteration's test counts once.
pub fn read_stress(log: &str) -> StressLog {
    let mut out = StressLog::default();
    let mut seen: std::collections::BTreeSet<(u32, TestId)> = std::collections::BTreeSet::new();
    // The failure whose output is being read, and whether its panic line was seen (the message is the next line).
    let mut open: Option<(TestId, usize)> = None;
    let mut panic_at: Option<String> = None;
    for raw in log.lines() {
        let line = plain(raw);
        if let Some(c) = STATUS.captures(&line) {
            panic_at = None;
            open = None;
            let status = c[1].to_string();
            let iteration: u32 = c[2].parse().unwrap_or(0);
            let id: TestId = (c[3].to_string(), c[4].to_string());
            if !seen.insert((iteration, id.clone())) {
                continue;
            }
            let t = out.tests.entry(id.clone()).or_default();
            if crate::nextest_log::passed(&status) {
                t.passed += 1;
            } else {
                t.failures.push(Failure {
                    iteration,
                    status,
                    error: None,
                });
                open = Some((id, t.failures.len() - 1));
            }
            continue;
        }
        if let Some(c) = SUMMARY.captures(&line) {
            let n = counts(&c[3]);
            out.summary = Some(Summary {
                done: c[1].parse().unwrap_or(0),
                total: c[2].parse().unwrap_or(0),
                passed: n.get("passed").copied().unwrap_or(0),
                failed: n.iter().filter(|(k, _)| k.as_str() != "passed").map(|(_, v)| *v).sum(),
            });
            open = None;
            continue;
        }
        if BOUNDARY.is_match(&line) {
            open = None;
            panic_at = None;
            continue;
        }
        let Some((id, i)) = &open else { continue };
        let text = line.trim();
        if let Some(at) = &panic_at {
            if text.is_empty() {
                continue;
            }
            if let Some(f) = out.tests.get_mut(id).and_then(|t| t.failures.get_mut(*i)) {
                f.error = Some(format!("panicked at {at}: {text}"));
            }
            open = None;
            panic_at = None;
        } else if let Some(c) = REPEAT_ERROR.captures(&line) {
            if let Some(f) = out.tests.get_mut(id).and_then(|t| t.failures.get_mut(*i)) {
                f.error = Some(c[1].to_string());
            }
            open = None;
        } else if let Some(c) = PANIC.captures(text) {
            panic_at = Some(c[1].to_string());
        }
    }
    out
}

/// The first failure of a stress run (the earliest iteration), with its error when the log holds one.
fn first_failure(stress: &StressLog) -> Option<String> {
    let all = stress.tests.iter().flat_map(|(id, t)| t.failures.iter().map(move |f| (id, f)));
    let ((bin, test), f) = all.min_by_key(|(_, f)| (f.iteration, f.error.is_none()))?;
    let error = f.error.as_ref().map(|e| format!(": {e}")).unwrap_or_default();
    Some(format!(
        "{bin} {test} {} in iteration {}/{}{error}",
        f.status,
        f.iteration,
        stress.summary.map_or(f.iteration, |s| s.total)
    ))
}

/// `log` without what passing tests printed: nextest indents a test's output by four spaces below its status line.
fn without_passing_output(log: &str) -> String {
    let mut passed = false;
    let mut out = String::new();
    for raw in log.lines() {
        let line = plain(raw);
        if let Some(c) = STATUS.captures(&line) {
            passed = crate::nextest_log::passed(&c[1]);
        } else if BOUNDARY.is_match(&line) {
            passed = false;
        } else if passed && line.starts_with("    ") {
            continue;
        }
        out.push_str(raw);
        out.push('\n');
    }
    out
}

// ---- the report ----

/// The verdict of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every planned iteration ran and every test passed in each.
    Green,
    /// A test failed in at least one iteration.
    Red,
    /// The run cannot say: why.
    NotMeasured(String),
}

impl Verdict {
    /// The exit code.
    pub fn exit(&self) -> Exit {
        match self {
            Verdict::Green => Exit::Ok,
            Verdict::Red => Exit::Findings,
            Verdict::NotMeasured(_) => Exit::NotMeasured,
        }
    }
}

/// What a finished run shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The run's id.
    pub run: u64,
    /// The job's name, `None` when the run has no job that ran.
    pub job: Option<String>,
    /// The job's page, where its log reads.
    pub job_url: Option<String>,
    /// The first error of the job's failed step, when it failed.
    pub job_error: Option<String>,
    /// The stress log.
    pub stress: StressLog,
    /// Whether [`ARTIFACT`] is listed on the run (`None`: the list could not be read).
    pub artifact: Option<bool>,
    /// The iterations asked.
    pub asked: u32,
    /// The commit the run tested (`ci run-test --new` compares it with the one it checked).
    pub head: String,
    /// Where the per-test counts of `stress` come from.
    pub counts: Counts,
    /// Each test whose count in the job log differs from the results file's (the file wins), in words.
    pub differences: Vec<String>,
    /// The tests the results file of the run (nextest's JUnit in [`ARTIFACT`], never the log text) shows ran, as `<binary id> <test>`;
    /// the reason when the file could not be read.
    pub ran: Result<Vec<String>, String>,
    /// What the `stress-load:` lines of the job log say about the load that ran beside the stress selection.
    pub load: LoadRead,
    /// The verdict.
    pub verdict: Verdict,
}

/// The lines of `ci stress-load` in a job log ([`super::stress_load::PREFIX`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadRead {
    /// `load running: yes|no|none asked`: `Some(true)` only for `yes`; `None` when the log has no such line.
    pub running: Option<bool>,
    /// The CPU line (`cpu busy: mean .. p90 .. over .. samples ..`), as written.
    pub cpu: Option<String>,
    /// The passes line (`load passes: started .., completed .., failing tests ..`), as written.
    pub passes: Option<String>,
    /// `load copy k finished N tests ...` for each copy, in the order written: N. A load that finished no test is no load (ER-33).
    pub finished: Vec<u64>,
    /// The lines `load copy k finished ... during the stress step` and `load copy k finished tests in X of Y ...`, as written.
    pub copy_lines: Vec<String>,
    /// Each test that failed in the load: `<binary> <test> (load copy k, pass n)`. Evidence of a flake (ER-12).
    pub failures: Vec<String>,
}

/// Reads the `stress-load:` lines of a job log.
pub fn read_load(log: &str) -> LoadRead {
    let mut out = LoadRead::default();
    for raw in log.lines() {
        // A runner's log lines start with a timestamp: the marker is looked for inside the line.
        let Some((_, rest)) = raw.split_once(super::stress_load::PREFIX) else {
            continue;
        };
        let rest = rest.trim();
        if let Some(v) = rest.strip_prefix("load running:") {
            out.running = Some(v.trim() == "yes");
        } else if rest.starts_with("cpu busy:") {
            out.cpu = Some(rest.to_string());
        } else if rest.starts_with("load passes:") {
            out.passes = Some(rest.to_string());
        } else if let Some(c) = rest.strip_prefix("load copy ") {
            // `load copy 1 finished 2897 tests and used ...` and `load copy 1 finished tests in 8 of 9 sample intervals`.
            out.copy_lines.push(rest.to_string());
            let mut w = c.split_whitespace().skip(1);
            if w.next() == Some("finished") {
                if let Some(n) = w.next().and_then(|n| n.parse::<u64>().ok()) {
                    out.finished.push(n);
                }
            }
        } else if let Some(f) = rest.strip_prefix("load failure:") {
            out.failures.push(f.trim().to_string());
        }
    }
    out
}

/// Where a run's per-test counts come from. The results file (nextest's JUnit) holds one case per test and iteration, written by nextest
/// itself; a log is text the runner streamed and a reader parsed (runs 11234 and 11249 read 4 of 13 tests from a log that held all 13), so
/// the log is the fallback only, and the report names which one it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Counts {
    /// The results file of the artifact.
    Results,
    /// The job log, because the results file could not be read: why.
    Log(String),
}

/// What [`reconcile`] found besides the counts it took from the results file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// Per test, where the job log's count differed from the file's (the file wins), in words.
    pub differences: Vec<String>,
    /// The tests the log shows and the file lacks: their count stays the log's, and the file cannot vouch for them.
    pub missing_from_file: Vec<TestId>,
}

/// Puts the counts of the results file into `stress` and says where the job log differed. A test the log shows and the file lacks keeps
/// the log's count and is named in `missing_from_file`.
pub fn reconcile(stress: &mut StressLog, results: &[(String, super::results::Outcome)]) -> Reconciled {
    use super::results::Outcome as O;
    let mut file: BTreeMap<TestId, (u32, u32)> = BTreeMap::new();
    for (id, outcome) in results {
        let Some((bin, test)) = id.split_once(' ') else { continue };
        let c = file.entry((bin.to_string(), test.to_string())).or_default();
        match outcome {
            O::Passed | O::Flaky => c.0 += 1,
            O::Failed => c.1 += 1,
            O::Skipped => {}
        }
    }
    let mut out = Reconciled::default();
    let notes = &mut out.differences;
    for ((bin, test), (passed, failed)) in &file {
        let t = stress.tests.entry((bin.clone(), test.clone())).or_default();
        if t.passed != *passed || t.failed() != *failed {
            notes.push(format!(
                "{bin} {test}: the log shows {} passed, {} failed; the results file shows {passed} passed, {failed} failed",
                t.passed,
                t.failed()
            ));
        }
        t.passed = *passed;
        t.unlisted_failures = failed.saturating_sub(u32::try_from(t.failures.len()).unwrap_or(u32::MAX));
    }
    for ((bin, test), t) in &stress.tests {
        if !file.contains_key(&(bin.clone(), test.clone())) {
            notes.push(format!(
                "{bin} {test}: in the log ({} passed, {} failed) and not in the results file; the log's count stays",
                t.passed,
                t.failed()
            ));
            out.missing_from_file.push((bin.clone(), test.clone()));
        }
    }
    out
}

/// Why a green read cannot stand when the counts come from the results file (ER-33): a test with fewer results than asked iterations, or
/// one the log shows and the file lacks, was not measured as asked.
pub fn counts_gap(stress: &StressLog, asked: u32, missing_from_file: &[TestId], source: &str) -> Option<String> {
    if let Some((bin, test)) = missing_from_file.first() {
        return Some(format!(
            "{bin} {test} is in the log and not in the results file ({} such tests)",
            missing_from_file.len()
        ));
    }
    let short: Vec<String> = stress
        .tests
        .iter()
        .filter(|(_, t)| t.not_run(asked) > 0)
        .map(|((bin, test), t)| format!("{bin} {test}: {} of {asked} results", t.passed + t.failed()))
        .collect();
    (!short.is_empty()).then(|| format!("fewer results than asked in {source}: {}", short.join("; ")))
}

/// The verdict of a stress log, for `asked` iterations, from a job that ended `job_failed` (or not).
pub fn judge(stress: &StressLog, asked: u32, job_failed: bool, job_error: Option<&str>) -> Verdict {
    if stress.tests.values().any(|t| t.failed() > 0) || stress.summary.is_some_and(|s| s.failed > 0) {
        return Verdict::Red;
    }
    let why = match stress.summary {
        None => "the log has no stress run summary (the run did not reach or finish the tests)".to_string(),
        Some(_) if stress.tests.is_empty() => "the filter selected no test".to_string(),
        Some(s) if s.total != asked || s.done != asked => format!("{} of {asked} iterations ran (the run planned {})", s.done, s.total),
        Some(_) if job_failed => format!(
            "every iteration passed but the job failed outside the tests: {}",
            job_error.unwrap_or("first error not found")
        ),
        Some(_) => return Verdict::Green,
    };
    Verdict::NotMeasured(match (job_failed, job_error) {
        (true, Some(e)) if !why.contains(e) => format!("{why}; the job failed: {e}"),
        _ => why,
    })
}

/// The run's one test job: the job that ran (a matrix of one OS has exactly one).
fn test_job(jobs: &[TimedJob]) -> Option<&TimedJob> {
    jobs.iter().find(|j| !matches!(j.outcome, JobOutcome::Skipped) && !j.is_caller())
}

/// Reads finished run `run`, asked for `asked` iterations.
pub fn read(client: &mut Client, run: u64, asked: u32) -> Result<RunReport, String> {
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    if !info.finished() {
        return Ok(RunReport {
            run,
            job: None,
            job_url: None,
            job_error: None,
            stress: StressLog::default(),
            artifact: None,
            asked,
            head: info.head_sha.clone(),
            counts: Counts::Log("the run has not finished".to_string()),
            differences: Vec::new(),
            ran: Err("the run has not finished".to_string()),
            load: LoadRead::default(),
            verdict: Verdict::NotMeasured(format!("run {run} has not finished ({})", info.status)),
        });
    }
    let jobs = client
        .timed_jobs(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let artifact = client
        .run_artifacts(run, ARTIFACT)
        .ok()
        .flatten()
        .map(|a| a.iter().any(|x| x.name == ARTIFACT));
    let Some(job) = test_job(&jobs) else {
        return Ok(RunReport {
            run,
            job: None,
            job_url: None,
            job_error: None,
            stress: StressLog::default(),
            artifact,
            asked,
            head: info.head_sha.clone(),
            counts: Counts::Log("the run has no job that ran".to_string()),
            differences: Vec::new(),
            ran: Err("the run has no job that ran".to_string()),
            load: LoadRead::default(),
            verdict: Verdict::NotMeasured(format!("run {run} has no job that ran (conclusion {:?})", info.conclusion)),
        });
    };
    let log = client.log(job.id)?;
    let job_failed = job.outcome == JobOutcome::Failed;
    let mut stress = log.as_deref().map(read_stress).unwrap_or_default();
    // The counts come from the results file when it is there, the log only as the fallback that names itself.
    let results = read_results(client, run);
    let (counts, differences, gap) = match &results {
        Ok(r) => {
            let found = reconcile(&mut stress, r);
            let gap = counts_gap(&stress, asked, &found.missing_from_file, "the results file");
            (Counts::Results, found.differences, gap)
        }
        // The log alone (a browser run has no results file): a test with fewer results than asked is not measured either.
        Err(why) => (Counts::Log(why.clone()), Vec::new(), counts_gap(&stress, asked, &[], "the job log")),
    };
    let ran = results.map(|r| ran_names(&r));
    // A test's failure is the error; a step that failed for another reason is read without what passing tests printed.
    let job_error = job_failed.then(|| {
        first_failure(&stress).unwrap_or_else(|| {
            let log = log.as_deref().map(without_passing_output);
            super::step_log::first_error(log.as_deref(), job.failed_spans.first())
        })
    });
    let verdict = match (&log, &job.outcome) {
        (None, _) => Verdict::NotMeasured(format!("the log of job {} could not be read", job.id)),
        (_, JobOutcome::Cancelled) => Verdict::NotMeasured(format!("job {:?} was cancelled", job.name)),
        _ => match (judge(&stress, asked, job_failed, job_error.as_deref()), gap) {
            (Verdict::Green, Some(why)) => Verdict::NotMeasured(why),
            (v, _) => v,
        },
    };
    Ok(RunReport {
        run,
        job: Some(job.name.clone()),
        job_url: Some(job.html_url.clone()).filter(|u| !u.is_empty()),
        job_error,
        stress,
        artifact,
        asked,
        head: info.head_sha.clone(),
        counts,
        differences,
        ran,
        load: log.as_deref().map(read_load).unwrap_or_default(),
        verdict,
    })
}

impl RunReport {
    /// A green stress run that was asked to run beside `copies` copies of the suite and does not show the load running is not measured:
    /// the pass it would give is the one the load exists to question (ER-33, decision 851).
    pub fn require_load(&mut self, copies: u8) {
        if copies > 0 && self.verdict == Verdict::Green && self.load.running != Some(true) {
            self.verdict = Verdict::NotMeasured(format!(
                "the run was to repeat the test beside {copies} copy/copies of the suite and its log does not say the load ran (`stress-load: load running: yes`)"
            ));
        }
        // The tool's own verdict is not taken alone: every copy must also show tests it finished during the step (the same rule, read again here).
        let quiet = self.load.finished.len() < usize::from(copies) || self.load.finished.iter().any(|n| *n == 0);
        if copies > 0 && self.verdict == Verdict::Green && quiet {
            self.verdict = Verdict::NotMeasured(format!(
                "the run was to repeat the test beside {copies} copy/copies of the suite and its log does not show each copy finishing tests during the step (`stress-load: load copy k finished N tests`, N > 0)"
            ));
        }
    }
}

/// `<binary id>@stress-<n> <test>` as a `--stress-count` run may write the class of a test: the name without the stress suffix, which is
/// the name the filter and `--new` use. (The one real run of the tool shows whether nextest writes the suffix; a name without it is kept.)
fn without_stress_suffix(id: &str) -> String {
    match id.split_once(' ') {
        Some((class, test)) => format!("{} {test}", class.split_once("@stress-").map_or(class, |(c, _)| c)),
        None => id.to_string(),
    }
}

/// The results of run `run`, by name: every test case of the JUnit in [`ARTIFACT`] with how it ended. Names are `<binary id> <test>`, the one
/// name the log and the results share (`results_adapt`), without a stress suffix; a stress run lists a test once per iteration.
pub fn read_results(client: &mut Client, run: u64) -> Result<Vec<(String, super::results::Outcome)>, String> {
    use super::results::{Line, MAX_FILE_BYTES, Tool};
    let list = client
        .run_artifacts(run, ARTIFACT)?
        .ok_or_else(|| format!("the server has no artifact list for run {run}"))?;
    let a = list
        .iter()
        .find(|a| a.name == ARTIFACT && !a.expired)
        .ok_or_else(|| format!("run {run} has no artifact {ARTIFACT}"))?;
    let zip = client
        .artifact_zip(a.id, MAX_FILE_BYTES)?
        .ok_or_else(|| format!("the download of artifact {ARTIFACT} is gone (expired)"))?;
    let xml = super::artifact::unzip_one(&zip, "junit.xml", MAX_FILE_BYTES).map_err(|e| format!("artifact {ARTIFACT}: {e}"))?;
    let mut out = Vec::new();
    for line in super::results_adapt::adapt(Tool::Nextest, &String::from_utf8_lossy(&xml)) {
        match line {
            Line::Test { id, outcome, .. } => out.push((without_stress_suffix(&id), outcome)),
            Line::Problem { why, .. } => return Err(format!("junit.xml of run {run}: {why}")),
            _ => {}
        }
    }
    Ok(out)
}

/// The names of the tests that ran: every case that was not skipped.
fn ran_names(results: &[(String, super::results::Outcome)]) -> Vec<String> {
    results
        .iter()
        .filter(|(_, o)| *o != super::results::Outcome::Skipped)
        .map(|(n, _)| n.clone())
        .collect()
}

/// The tests that ran, by name, from the results file of run `run` (see [`read_results`]).
pub fn read_ran(client: &mut Client, run: u64) -> Result<Vec<String>, String> {
    read_results(client, run).map(|r| ran_names(&r))
}

impl RunReport {
    /// The text lines.
    pub fn text(&self) -> String {
        let mut t = format!(
            "run {}: {}\n",
            self.run,
            match (&self.job, &self.job_url) {
                (Some(j), Some(u)) => format!("job {j:?}, log {u}"),
                (Some(j), None) => format!("job {j:?}"),
                _ => "no job ran".to_string(),
            }
        );
        for ((bin, test), r) in &self.stress.tests {
            t.push_str(&format!(
                "{bin} {test}: {} passed, {} failed, {} not run of {}\n",
                r.passed,
                r.failed(),
                r.not_run(self.asked),
                self.asked
            ));
            for f in &r.failures {
                t.push_str(&format!(
                    "  {} in iteration {}/{}: {}\n",
                    f.status,
                    f.iteration,
                    self.asked,
                    f.error.as_deref().unwrap_or("first error not in the log; read the job log")
                ));
            }
        }
        t.push_str(&match &self.counts {
            Counts::Results => format!("counts: the results file of artifact {ARTIFACT} (junit.xml)\n"),
            Counts::Log(why) => format!("counts: the job log (no results file: {why})\n"),
        });
        for d in &self.differences {
            t.push_str(&format!("counts differ: {d}\n"));
        }
        match self.stress.summary {
            Some(s) => t.push_str(&format!(
                "iterations: {}/{} ran, {} passed, {} failed\n",
                s.done, self.asked, s.passed, s.failed
            )),
            None => t.push_str(&format!("iterations: no summary in the log (asked {})\n", self.asked)),
        }
        if let Some(c) = &self.load.cpu {
            t.push_str(&format!("load: {c}\n"));
        }
        for c in &self.load.copy_lines {
            t.push_str(&format!("load: {c}\n"));
        }
        if let Some(p) = &self.load.passes {
            t.push_str(&format!("load: {p}\n"));
        }
        for f in &self.load.failures {
            t.push_str(&format!("load: a test failed in the load (a flake, not the selection): {f}\n"));
        }
        if let Some(e) = &self.job_error {
            t.push_str(&format!("job failed: {e}\n"));
        }
        t.push_str(&match self.artifact {
            Some(true) => format!("results: artifact {ARTIFACT} of run {}\n", self.run),
            Some(false) => format!("results: artifact {ARTIFACT} is missing from run {}\n", self.run),
            None => format!("results: the artifact list of run {} could not be read\n", self.run),
        });
        t.push_str(&match &self.verdict {
            Verdict::Green => "verdict: green".to_string(),
            Verdict::Red => "verdict: red".to_string(),
            Verdict::NotMeasured(why) => format!("verdict: not measured: {why}"),
        });
        t
    }

    /// The JSON data.
    pub fn data(&self) -> Value {
        let tests: Vec<Value> = self
            .stress
            .tests
            .iter()
            .map(|((bin, test), r)| {
                json!({
                    "binary": bin,
                    "test": test,
                    "passed": r.passed,
                    "failed": r.failed(),
                    "not_run": r.not_run(self.asked),
                    "failures": r.failures.iter().map(|f| json!({"iteration": f.iteration, "status": f.status, "error": f.error})).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "run": self.run,
            "job": self.job,
            "job_url": self.job_url,
            "job_error": self.job_error,
            "asked": self.asked,
            "head": self.head,
            "tests": tests,
            "counts": match &self.counts { Counts::Results => json!("results"), Counts::Log(why) => json!({"log": why}) },
            "count_differences": self.differences,
            "ran": match &self.ran { Ok(n) => json!(n), Err(e) => json!({"unreadable": e}) },
            "iterations": self.stress.summary.map(|s| json!({"done": s.done, "total": s.total, "passed": s.passed, "failed": s.failed})),
            "artifact": self.artifact.map(|a| if a { ARTIFACT } else { "" }),
            "load": json!({"running": self.load.running, "cpu": self.load.cpu, "passes": self.load.passes, "finished": self.load.finished, "failures": self.load.failures}),
            "verdict": match &self.verdict {
                Verdict::Green => json!("green"),
                Verdict::Red => json!("red"),
                Verdict::NotMeasured(why) => json!({"not_measured": why}),
            },
        })
    }
}

// ---- the command ----

/// The time now in UTC, for the start and end lines (ER-62).
fn utc_now() -> String {
    jiff::Timestamp::from_second(super::time::now_secs()).map_or_else(|_| "unknown time".to_string(), |t| t.to_string())
}

/// `ci run-test`: checks, dispatches through the held dispatch, prints `run <id>`, waits once within `--max` and reports.
pub fn command(a: &RunTestArgs) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    use paddock_cli::{CliError, Report};
    if a.new {
        return new::command(a);
    }
    let hint = "Run `./dev ci run-test --help`.";
    let started = std::time::Instant::now();
    let req = parse(a).map_err(|e| CliError::usage(e).with_hint(hint))?;
    let token = super::token_from(std::env::var("GITEA_TOKEN").ok())
        .map_err(|e| e.with_hint("The dispatch needs a token that can write Actions."))?;
    let root = a
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| super::find_root(&d)))
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let git = crate::git::Git::new(&root);
    let at = format!("refs/remotes/origin/{}", req.git_ref);
    git.text(&["rev-parse", "--verify", "--quiet", &format!("{at}^{{commit}}")])
        .map_err(|_| {
            CliError::usage(format!("origin/{} is not in this checkout.", req.git_ref))
                .with_hint("Push the branch, then `git fetch origin`; the run tests the pushed commit.")
        })?;
    check_tree(&|p| git.text_at(&at, p), &req).map_err(|e| CliError::usage(e).with_hint(hint))?;
    // ER-27: one start and one end line, sharing the request as their key.
    let key = format!("{} {} on {} x{}", req.os.input(), req.what(), req.git_ref, req.stress);
    eprintln!("run-test: start {key} (max {}, {})", crate::wait::fmt_duration(req.max), utc_now());
    let end = |outcome: &str| {
        eprintln!(
            "run-test: end {key}: {outcome} after {} ({})",
            crate::wait::fmt_duration(started.elapsed()),
            utc_now()
        );
    };
    let left = |what: &str| {
        req.max.checked_sub(started.elapsed()).filter(|d| !d.is_zero()).ok_or_else(|| {
            end("not measured");
            CliError::failure(format!("--max {} passed before {what}.", crate::wait::fmt_duration(req.max)))
                .with_hint("Run it again with a longer --max.")
        })
    };
    // The train always goes first (as `ci dispatch`): a train's CI sequence holds the runners while its reservation is held.
    match super::reservation::wait_real(left("the train reservation was free")?, &mut std::io::stderr()) {
        Ok(super::reservation::Free::Yes { .. }) => {}
        Ok(super::reservation::Free::StillHeld { holder }) => {
            end("not dispatched");
            return Err(
                CliError::failure(format!("not dispatched: a train's CI sequence holds the runners ({holder})."))
                    .with_hint("Wait for the train's sequence to end, then run it again; the train always goes first."),
            );
        }
        Err(e) => {
            end("not dispatched");
            return Err(CliError::failure(e).with_hint("Set PADDOCK_TRAIN_CI_LOCK_ROOT, or check `./dev places`."));
        }
    }
    let mut http = crate::wait::CurlHttp;
    let d = crate::queue::real::HeldDispatch {
        quiet: None,
        target: super::dispatch::Target {
            server: &a.server,
            repo: &a.repo,
            token: &token,
        },
        root: &root,
        git_ref: &req.git_ref,
        max_wait: left("the dispatch")?,
        find_max: super::dispatch::FIND_MAX,
        find_interval: super::dispatch::FIND_INTERVAL,
    };
    let mut reach = crate::health::CurlReach;
    let mut health = crate::health::Health::new(crate::health::real_services(&a.server, "run-test", false), &mut reach);
    let sent = crate::queue::real::dispatch_held(
        &mut http,
        &d,
        WORKFLOW,
        &req.inputs(),
        &mut super::dispatch::system_clock(),
        Some(&mut health),
        &mut std::io::stderr(),
    );
    let run = match sent {
        Ok(crate::queue::ports::Sent::Yes { run }) => run,
        Ok(crate::queue::ports::Sent::Busy(why)) => {
            end("not dispatched");
            return Err(CliError::failure(format!("not dispatched: {why}."))
                .with_hint("The runner stayed busy for --max; run it again later or with a longer --max."));
        }
        Ok(crate::queue::ports::Sent::Refused { why, .. }) => {
            end("not dispatched");
            return Err(CliError::refused(format!("not dispatched: {why}")).with_hint(hint));
        }
        Ok(crate::queue::ports::Sent::Lost(why)) => {
            end("not measured");
            return Err(CliError::failure(format!("dispatched, but its run was not found: {why}."))
                .with_hint("Do not dispatch again: find the run with the dispatch id in its title on the server's Actions page."));
        }
        Err(e) => {
            end("not dispatched");
            eprintln!("::error::run-test: {e}");
            return Err(CliError::failure(e).with_hint("Check GITEA_TOKEN's scope and the network."));
        }
    };
    // The handle first, so a caller that is stopped during the wait still has it (ER-51).
    println!("run {run}");
    let within = left("the run was started")?;
    // A run beside the suite fills the runner, so it yields to a landing: the wait is made in `YIELD_LOOK` pieces, and between them the
    // landing holders are asked again; one that appears ends this run (its own cancel URL) as `not measured`, never green (decision 851).
    let read_workflow = {
        let root = root.clone();
        move |name: &str| std::fs::read_to_string(root.join(".gitea/workflows").join(name)).ok()
    };
    let local = super::dispatch::LocalLanding::of_repo(root.clone());
    let target = super::dispatch::Target {
        server: &a.server,
        repo: &a.repo,
        token: &token,
    };
    let mut clock = super::dispatch::system_clock();
    let watching = Watching {
        target,
        run,
        os: req.os.input(),
        load: req.load,
        within,
        look: YIELD_LOOK,
    };
    let judged = {
        let (server, repo, token) = (&a.server, &a.repo, &token);
        let mut reader = |h: &mut dyn crate::http::Http| read(&mut Client::new(h, server, repo, token), run, req.stress);
        watch(&mut http, &watching, &mut clock, &read_workflow, &local, &mut reader)
    };
    let report = match judged {
        Judged::Read(r) => *r,
        Judged::Yielded { who, cancelled } => {
            eprintln!("::notice::run-test: run {run} yields to {who}; cancelled: {cancelled}");
            end("not measured");
            let why = format!("yielded to a landing: {who}; run {run} was cancelled so the landing keeps its runner");
            return Ok(Report::new(
                json!({"run": run, "verdict": {"not_measured": why}, "yielded_to": who}),
                format!("run {run}: not measured: {why}\nverdict: not measured: {why}"),
            )
            .with_exit(Verdict::NotMeasured(why).exit()));
        }
        Judged::TimedOut(last) => {
            end("not measured");
            return Err(
                CliError::failure(format!("run {run} did not finish within --max: {last}.")).with_hint(format!(
                    "Wait on it with `./dev wait --ci-run {run} --max <duration>`, then read it on the server."
                )),
            );
        }
        Judged::Broken(why) => {
            end("not measured");
            return Err(CliError::failure(format!("run {run} {why}.")).with_hint(format!(
                "Wait on it with `./dev wait --ci-run {run} --max <duration>`, or read it on the server."
            )));
        }
    };
    end(match report.verdict {
        Verdict::Green => "green",
        Verdict::Red => "red",
        Verdict::NotMeasured(_) => "not measured",
    });
    if let Verdict::NotMeasured(why) = &report.verdict {
        eprintln!("::error::run-test: run {run} is not measured: {why}. Next: read the job log it names");
    }
    let mut data = report.data();
    data["request"] = json!({
        "os": req.os.input(), "workspace": req.workspace, "filter": req.filter, "stress": req.stress, "load": req.load, "ref": req.git_ref,
        "browser": req.browser.as_ref().map(|b| json!({"app": b.app, "spec": b.spec, "project": b.project})),
    });
    Ok(Report::new(data, report.text()).with_exit(report.verdict.exit()))
}
