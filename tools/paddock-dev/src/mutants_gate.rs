//! `mutants gate`: mutation-testing of the diff, mutants.yml, after a landing (user decision 127, 2026-11-27; decision 143, 2026-11-28 moved it out of ci.yml).
//!
//! The class it catches: a test or a guard that never reaches the production code it claims to check (a landing test that rebuilt the
//! planner's wiring itself; `config::removed`, a guard nothing called; a producer test that looked at an action `ci.yml` does not use).
//! `cargo mutants --in-diff` changes each function in the changed lines of `tools/paddock-dev` and `crates/` in turn (a return value
//! replaced, an operator swapped) and runs the package's tests: a mutant no test fails on is MISSED, and the function it names is a
//! finding. Timeouts and unviable mutants are counted apart and never read as caught (ER-33).
//!
//! It is a hint by design: [`MODE`] makes every finding a `::warning::` and the exit 0, because a missed mutant names a test to look at, never a defect that stops a landing (decision 932 of 2026-12-23; there is no first green run to wait for). Whatever the mode, a thing that could not be measured (the pinned tool is
//! not installed, the unmutated tree fails its tests, the run was cut short) is printed as `not measured` and counted, never as a
//! clean run. The exit is [`crate::locks_guard::Mode::exit`]'s (rule 113): a failed positive control exits
//! `CheckBroken` and a run that measured nothing `NotMeasured` in either mode; as a gate a part not measured is `NotMeasured` too.
//!
//! The positive control runs first, on every run ([`CONTROL_LIB`]): a one-function crate whose test does not reach the second
//! function must show that function as MISSED and the first as caught, else the row says `check broken` and looks at nothing.
//!
//! Everything that starts a program goes through [`Tool`], so the parsing, the cap and the control are tested on canned output and the
//! real cargo-mutants only in the row. The mutants run in place in a checkout of the committed head (a local `git clone` with its whole history) under the run's own scratch folder `<dev-targets>/mutants/run-<pid>-<time>`: cargo-mutants' default copy
//! of one workspace folder cannot run these tests (they read the repository around the workspace, and the `../../crates` path
//! dependencies of dev-dependencies are not rewritten), and mutating the member's own worktree would break the rows that run beside
//! this one. The folder has an owner record and is removed through [`crate::safe_remove`] when the run ends, whatever its outcome.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod record;

use crate::locks_guard::Mode;
use paddock_cli::{CliError, Report};
use paddock_proc::{Limits, command, run_bounded};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether a finding fails the run: report-only by design (decision 932 of 2026-12-23). A MISSED mutant is a hint at a test that never
/// reaches the code it claims to check; it stays a warning, while a run that measured nothing or a broken control still ends red.
// report-only: by design -- a missed mutant is a hint at a test, never a defect that stops a landing
pub const MODE: Mode = Mode::ReportOnly;

/// The one cargo-mutants version the row runs (ER-26: an upgrade is one deliberate change plus a full run). It is not installed from
/// here (ER-45: a probe installs nothing): a different version is `not measured`, with the install command in the message.
pub const PIN: &str = "27.1.0";

/// The Cargo workspaces whose changed functions are mutated, with the folder cargo-mutants runs in.
pub const WORKSPACES: &[&str] = &["tools/paddock-dev", "crates"];

/// The nextest profile the mutants' test runs use: CI's own `ci` profile (both workspaces define it), so a mutant is judged by the
/// tests CI runs, with their bounds.
pub const NEXTEST_PROFILE: &str = "ci";

/// What the mutants' nextest runs add to [`NEXTEST_PROFILE`]: stop at the first failing test and end the running ones at once, and no
/// retry. A mutant needs one failing test to be caught; the `ci` profile turns fail-fast off and retries each failure once, so a caught
/// mutant ran the whole suite (measured: the failure at test 732 of 2990, then 248 s for all of them). cargo-mutants' book: "By default,
/// nextest will fail fast, which is highly preferable when testing mutants. If your nextest configuration turns fail-fast off, it's
/// recommended that you turn it back" (<https://mutants.rs/nextest.html>); `:immediate` also ends the straggling tests the book names
/// (<https://nexte.st/docs/running/#failing-fast>). No retry changes no verdict: the profile's `flaky-result = "fail"` already fails a test
/// that passes only on its retry. Measured: docs/benchmarks.md, "Mutation testing: the per-mutant cost".
pub const NEXTEST_EXTRA: &[&str] = &["--max-fail=1:immediate", "--retries=0"];

/// The environment cargo-mutants' builds get on top of the caller's. CI's setup-rust sets `CARGO_INCREMENTAL=0` for sccache (it cannot
/// cache an incremental compile), which makes every mutant rebuild the whole 154,000-line `paddock-dev` crate (lib, its test harness, the
/// binary and `tests/it`) instead of the incremental rebuild cargo-mutants is built around: "for each mutant in its shard, it does an
/// incremental build and runs all the tests" (<https://mutants.rs/shards.html>; `--in-place` keeps the build products,
/// <https://mutants.rs/in-place.html>). Incremental compiles are only the workspace's own crates; the dependencies stay sccache's.
/// Measured on the Mac, docs/benchmarks.md "Mutation testing: the per-mutant cost".
/// `SCCACHE_ALLOW_INCREMENTAL=1` is what keeps the dependencies sccache's: sccache 0.20 (CI's `setup-rust` pin) refuses an incremental
/// compile outright unless it is set, and with it caches the non-incremental parts and passes the incremental crates to rustc (sccache's
/// own message in trial run 9830: "incremental compilation is prohibited: Unset CARGO_INCREMENTAL to continue, or set
/// SCCACHE_ALLOW_INCREMENTAL=1 to keep caching the non-incremental parts of the build"). Without it every baseline failed in CI.
pub const MUTANTS_ENV: &[(&str, &str)] = &[
    ("CARGO_INCREMENTAL", "1"),
    ("SCCACHE_ALLOW_INCREMENTAL", "1"),
    ("RUSTUP_AUTO_INSTALL", "0"),
];

/// The hang detector of one mutant's build or test run, in seconds (cargo-mutants `--timeout`, `--build-timeout`): never a speed limit
/// (ER-12). It is the bound of a mutant no test catches, which runs the whole suite: 227 s on the Mac at a 1-minute load of 13 to 46
/// (2026-11-28) and about 6 minutes in a Linux shard (trial 9349); a caught mutant now ends at its first failure (5.5 to 12.2 s). An
/// incremental build took 5 to 11 s, a non-incremental one 22 to 28 s. 900 s is four times the Mac's suite and 2.5 times the Linux one, and nextest's
/// own per-test stops (300 s for most tests) end a single hung test first (docs/benchmarks.md, "Mutation testing: the per-mutant cost").
pub const MUTANT_TIMEOUT_SECS: u64 = 900;

/// The most mutants one run tests, over all workspaces. A diff with more runs one slice of consecutive mutants in source order
/// (cargo-mutants `--shard 0/k`, `k = ceil(n / cap)`) and the rest is reported as not measured. Measured (docs/benchmarks.md, "Mutation
/// testing of the diff in the member gate"): in `tools/paddock-dev` the unmutated build and tests take 4 minutes and each mutant 2.5 to
/// 4 minutes (8 s of build, the package's tests the rest), so 12 mutants took 3162 s on a busy machine (train y's `fix/gate-row-stall`);
/// in `crates` a mutant took 13 s. 12 fits the run limit and the 60-minute row cap of a push step.
pub const MAX_MUTANTS: usize = 12;

/// The most mutants one planned shard (`--shard k/n`, a leg of mutants.yml's matrix) tests; a slice over it is NOT MEASURED. The plan
/// never hands a shard more ([`shard_count`]). At the expected 2.3 minutes a mutant in a Linux shard (docs/benchmarks.md, "Mutation
/// testing: the per-mutant cost": half of the mutants caught in seconds, a third missed at a whole suite each) and about 12 minutes of
/// setup and unmutated build and tests, 14 is about 44 minutes, well under the job's 75; a shard of only missed mutants is cut by
/// [`RUN_LIMIT`] and says what it did not measure.
pub const MAX_PER_SHARD: usize = 14;

/// The most mutants one planned shard tests when the plan has its way (user decision 143, 2026-11-28): a shard is one job that holds one Linux
/// slot, so it is kept short enough that a train dispatched meanwhile waits for it only briefly. Ten mutants are about 35 minutes at the
/// expected per-mutant cost of [`MAX_PER_SHARD`]'s note (six took 72.8 minutes before: each ran the whole suite, run 9400).
pub const SHARD_TARGET: usize = 10;

/// The most shards a run starts. Shards run one at a time (mutants.yml), so this bounds the run; a diff with more mutants than
/// `MAX_SHARDS * MAX_PER_SHARD` (168) is split in more slices and the ones the run does not start are NOT MEASURED in the plan and the
/// record, never silently.
pub const MAX_SHARDS: usize = 12;

/// The most mutants one landing tests (user decision, 2026-11-28, in chat): chosen evenly over the changed functions
/// ([`select_round_robin`]), the rest NOT MEASURED in the plan and the record with the base. At the expected 2.3 minutes a mutant on
/// Linux (docs/benchmarks.md, "Mutation testing: the per-mutant cost") 60 are six shards of 10, about 1.75 hours two at a time.
pub const MAX_PER_LANDING: usize = 60;

/// One mutant of a listing: its name (cargo-mutants' `name`, with line and column) and the function it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// `src/a.rs:6:5: replace f -> u32 with 0`.
    pub name: String,
    /// The workspace, file and function it belongs to.
    pub group: String,
}

/// The indexes of at most `cap` mutants of `all`, one of each function in turn (round-robin over the functions in the order they first
/// appear, each function's mutants in listing order), returned in listing order. Deterministic: the same listing gives the same choice,
/// so every shard, which lists for itself, agrees with the plan.
pub fn select_indexes(all: &[Listed], cap: usize) -> Vec<usize> {
    let mut picked: Vec<usize> = turn_order(all).into_iter().take(cap).collect();
    picked.sort_unstable();
    picked
}

/// Every index of `all` in round-robin turn order: round by round, function by function.
fn turn_order(all: &[Listed]) -> Vec<usize> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, m) in all.iter().enumerate() {
        match groups.iter_mut().find(|(g, _)| *g == m.group) {
            Some((_, v)) => v.push(i),
            None => groups.push((&m.group, vec![i])),
        }
    }
    let deepest = groups.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
    (0..deepest)
        .flat_map(|round| groups.iter().filter_map(move |(_, v)| v.get(round).copied()))
        .collect()
}

/// The names of the first `cap` mutants in round-robin turn order ([`select_indexes`] is the same choice in listing order).
pub fn select_round_robin(all: &[Listed], cap: usize) -> Vec<String> {
    turn_order(all).into_iter().take(cap).map(|i| all[i].name.clone()).collect()
}

/// The mutants of a `--list --json` answer of workspace `ws`, parsed once (ER-42).
fn parse_listing(ws: &str, text: &str) -> Result<Vec<Listed>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("`--list --json` is not JSON: {e}"))?;
    let list = v.as_array().ok_or("`--list --json` is not a list")?;
    list.iter()
        .map(|m| {
            let name = m["name"].as_str().ok_or("a listed mutant has no `name`")?.to_string();
            let file = m["file"].as_str().unwrap_or("");
            let function = m["function"]["function_name"].as_str().unwrap_or("(no function)");
            Ok(Listed {
                name,
                group: format!("{ws}\u{0}{file}\u{0}{function}"),
            })
        })
        .collect()
}

/// cargo-mutants' name filters (`-F`, one exact name each) for the chosen names.
fn name_filters(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .flat_map(|n| ["-F".to_string(), format!("^{}$", regex::escape(n))])
        .collect()
}

/// The whole run's hang limit: the baseline, the control and [`MAX_MUTANTS`] mutants.
pub const RUN_LIMIT: Duration = Duration::from_secs(3300);

/// The positive control's crate: `reached` has a test, `unreached` has none. Written to the run's scratch folder; path-only, no
/// dependency, so it needs no registry and no network.
pub const CONTROL_MANIFEST: &str =
    "[package]\nname = \"mutants-control\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[workspace]\n";

/// The control's source. The function the control expects to be missed is [`CONTROL_MISSED`].
/// (Written in two pieces so that the check that reads test regions by their attribute does not take this constant for a test module.)
pub const CONTROL_LIB: &str = concat!(
    "pub fn reached(n: u32) -> u32 {\n    n + 1\n}\n\npub fn unreached(n: u32) -> u32 {\n    n * 2\n}\n\n#[cfg(",
    "test)]\nmod tests {\n    #[test]\n    fn reached_adds_one() {\n        assert_eq!(super::reached(1), 2);\n    }\n}\n"
);

/// The function of [`CONTROL_LIB`] no test reaches.
pub const CONTROL_MISSED: &str = "unreached";

/// What cargo-mutants said about one mutant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// A test failed with the mutation applied: the tests reach the code and check it.
    Caught,
    /// Every test passed with the mutation applied: a finding.
    Missed,
    /// The tests did not end within [`MUTANT_TIMEOUT_SECS`]: nothing is proven.
    Timeout,
    /// The mutated code did not compile: nothing is proven.
    Unviable,
}

/// One mutant and its verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tested {
    /// The file, relative to the workspace folder.
    pub file: String,
    /// The line of the mutation.
    pub line: u64,
    /// The enclosing function.
    pub function: String,
    /// The mutation in words (`replace unreached -> u32 with 0`).
    pub mutation: String,
    /// How the tests judged it.
    pub verdict: Verdict,
}

/// How the unmutated tree did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Baseline {
    /// Its tests passed: the mutants' verdicts mean something.
    Passed,
    /// Its tests failed: no verdict means anything.
    Failed,
    /// The run did not record one.
    Absent,
}

/// `outcomes.json` of a cargo-mutants run, parsed once (ER-42: through the JSON parser, never by text matching).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcomes {
    /// The unmutated tree's result.
    pub baseline: Baseline,
    /// Every mutant that has a verdict.
    pub mutants: Vec<Tested>,
}

impl Outcomes {
    /// How many mutants have `v`.
    pub fn count(&self, v: Verdict) -> usize {
        self.mutants.iter().filter(|m| m.verdict == v).count()
    }
}

/// Parses `outcomes.json`. A summary this parser does not know is an error, never skipped: a new cargo-mutants state must be read on
/// purpose (ER-33).
///
/// # Errors
/// The text is not the JSON shape cargo-mutants writes, or a mutant has a summary this version does not know.
pub fn parse_outcomes(text: &str) -> Result<Outcomes, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("outcomes.json is not JSON: {e}"))?;
    let list = v["outcomes"].as_array().ok_or("outcomes.json has no `outcomes` list")?;
    let mut baseline = Baseline::Absent;
    let mut mutants = Vec::new();
    for o in list {
        let summary = o["summary"].as_str().ok_or("an outcome has no `summary`")?;
        if o["scenario"].as_str() == Some("Baseline") {
            baseline = match summary {
                "Success" => Baseline::Passed,
                _ => Baseline::Failed,
            };
            continue;
        }
        let m = &o["scenario"]["Mutant"];
        let verdict = match summary {
            "CaughtMutant" => Verdict::Caught,
            "MissedMutant" => Verdict::Missed,
            "Timeout" => Verdict::Timeout,
            "Unviable" => Verdict::Unviable,
            other => return Err(format!("a mutant has the summary `{other}`, which this tool version does not know")),
        };
        let name = m["name"].as_str().ok_or("a mutant has no `name`")?;
        mutants.push(Tested {
            file: m["file"].as_str().ok_or("a mutant has no `file`")?.to_string(),
            line: m["span"]["start"]["line"].as_u64().ok_or("a mutant has no line")?,
            function: m["function"]["function_name"].as_str().unwrap_or("(no function)").to_string(),
            mutation: mutation_of(name),
            verdict,
        });
    }
    Ok(Outcomes { baseline, mutants })
}

/// The mutation of a mutant's name: `src/a.rs:6:5: replace f -> u32 with 0` is `replace f -> u32 with 0`.
fn mutation_of(name: &str) -> String {
    let mut parts = name.splitn(4, ':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(l), Some(c), Some(rest)) if l.trim().parse::<u64>().is_ok() && c.trim().parse::<u64>().is_ok() => {
            rest.trim().to_string()
        }
        _ => name.to_string(),
    }
}

/// The annotation of a finding in `mode`: the function, the mutation and what it means.
pub fn annotation(ws: &str, m: &Tested, mode: Mode) -> String {
    let level = if mode == Mode::Gate { "error" } else { "warning" };
    format!(
        "::{level} file={ws}/{},line={}::mutants: MISSED in `{}`: {}. Every test passed with that change, so no test reaches this code or checks its result. Next step: add a test that fails on it, or delete the code.",
        m.file, m.line, m.function, m.mutation
    )
}

/// One program run's result.
#[derive(Clone, Debug, Default)]
pub struct Ran {
    /// The exit code; `None` when it did not end by itself.
    pub code: Option<i32>,
    /// Standard output: all of it after exit 0, else what there is, to show. Whoever decides on it takes [`Ran::answer`].
    pub stdout: String,
    /// The tail of standard error, for a message.
    pub stderr: String,
}

impl Ran {
    /// What a run of cargo-mutants left. One that was ended (the run limit) is no error: the mutants it finished are in its `outcomes.json`.
    fn of(out: &paddock_proc::Output) -> Result<Ran, String> {
        Ok(Ran {
            code: exit_code(out),
            stdout: out.printed()?,
            stderr: tail(&out.stderr().last_words()),
        })
    }

    /// Standard output as an answer (a list, a version): only a run that ended with exit 0 gave one.
    fn answer(&self) -> Result<&str, String> {
        match self.code {
            Some(0) => Ok(&self.stdout),
            Some(code) => Err(format!("cargo-mutants ended with exit {code}: {}", self.stderr)),
            None => Err(format!("cargo-mutants was ended before it was done: {}", self.stderr)),
        }
    }
}

/// What the row starts: cargo-mutants and git. Fake in the tests.
pub trait Tool {
    /// `cargo mutants <args>` in `cwd`, scratch files under `tmp`, bounded by [`RUN_LIMIT`].
    fn mutants(&self, cwd: &Path, args: &[String], tmp: &Path) -> Result<Ran, String>;
    /// The unified diff of the Rust sources under `ws` between `base` and the committed `HEAD`, paths relative to `ws`.
    fn diff(&self, root: &Path, ws: &str, base: &str) -> Result<String, String>;
    /// A self-contained copy of the commit `head` of the repository at `root` in the new folder `tree`, with a git repository of its own
    /// (the tests read the repository they run in), where mutants may be applied in place.
    fn checkout(&self, root: &Path, head: &str, tree: &Path) -> Result<(), String>;
}

/// The real programs.
pub struct Real;

impl Tool for Real {
    fn mutants(&self, cwd: &Path, args: &[String], tmp: &Path) -> Result<Ran, String> {
        // clock: matter — the job's share; what it did not reach is named as not measured
        let out = run_bounded(mutants_command(cwd, args, tmp), Limits::new(RUN_LIMIT).max_output(1 << 26))
            .map_err(|e| format!("cargo mutants could not run: {e}"))?;
        Ran::of(&out)
    }

    fn diff(&self, root: &Path, ws: &str, base: &str) -> Result<String, String> {
        // Committed `HEAD`, not the working tree: the tree the mutants run in is a checkout of `HEAD` ([`Tool::checkout`]).
        let mut cmd = crate::git_env::git();
        cmd.args([
            "diff",
            "--relative",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            base,
            "HEAD",
            "--",
            "*.rs",
        ])
        .current_dir(root.join(ws));
        let out = run_bounded(cmd, Limits::hang_guarded().max_output(1 << 26)).map_err(|e| format!("git diff could not run: {e}"))?;
        if !out.success() {
            return Err(format!("git diff {base} HEAD failed: {}", tail(&out.stderr().shown())));
        }
        Ok(out.stdout().text()?)
    }

    fn checkout(&self, root: &Path, head: &str, tree: &Path) -> Result<(), String> {
        // A shared clone (it borrows the repository's objects, so it is quick and crosses devices: CI's temp folder is not on the checkout's disk), with the whole history: tests replay trains from `git log`. Its `origin` is
        // the repository at `root`, whose branches it holds as remote branches, which is what the safe-remove proof reads. Then `head`.
        let step = Limits::hang_guarded().max_output(1 << 22);
        let mut clone = crate::git_env::git();
        clone.args(["clone", "--quiet", "--shared", "--no-checkout"]).arg(root).arg(tree);
        let out = run_bounded(clone, step).map_err(|e| format!("git clone could not run: {e}"))?;
        if !out.success() {
            return Err(format!("git clone failed: {}", tail(&out.stderr().shown())));
        }
        let mut checkout = crate::git_env::git();
        checkout.current_dir(tree).args(["checkout", "--quiet", "--detach", head]);
        let out = run_bounded(checkout, step).map_err(|e| format!("git checkout could not run: {e}"))?;
        if !out.success() {
            return Err(format!("git checkout {head} failed in the clone: {}", tail(&out.stderr().shown())));
        }
        Ok(())
    }
}

/// `cargo mutants <args>` in `cwd` with [`MUTANTS_ENV`] and the scratch temporary folder of `tmp` ([`scratch_tmp`]).
fn mutants_command(cwd: &Path, args: &[String], tmp: &Path) -> std::process::Command {
    let mut cmd = command("cargo");
    cmd.arg("mutants")
        .args(args)
        .current_dir(cwd)
        .env("TMPDIR", scratch_tmp(tmp))
        .envs(MUTANTS_ENV.iter().copied());
    cmd
}

/// The exit code of a bounded run; `None` when it was ended (timeout, output cap) or was killed by a signal.
fn exit_code(out: &paddock_proc::Output) -> Option<i32> {
    match out.outcome {
        paddock_proc::Outcome::Exited(s) => s.code(),
        _ => None,
    }
}

fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(8)..].join(" | ")
}

/// What a whole run found.
#[derive(Debug, Default)]
pub struct Summary {
    /// The `::warning::` or `::error::` lines of the MISSED mutants.
    pub findings: Vec<String>,
    /// Mutants tested, caught, missed, timed out, unviable, over all workspaces.
    pub tested: usize,
    /// Caught mutants.
    pub caught: usize,
    /// Missed mutants.
    pub missed: usize,
    /// Mutants that timed out: not a pass.
    pub timeouts: usize,
    /// Mutants that did not compile: not a pass.
    pub unviable: usize,
    /// Mutants the cap left out: not measured.
    pub over_cap: usize,
    /// Why the row could not look (at least in part), one line each: the run is not a clean pass.
    pub not_measured: Vec<String>,
    /// Why the check itself cannot be trusted.
    pub broken: Option<String>,
    /// One line per workspace for the table.
    pub lines: Vec<String>,
    /// The planned shard this run measured (`k/n`), when it is one: its result line is then printed ([`record::result_line`]).
    pub shard: Option<String>,
}

/// The mutants `--list --json` says an `--in-diff` run would test: how many.
fn listed(text: &str) -> Result<usize, String> {
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("`--list --json` is not JSON: {e}"))?
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| "`--list --json` is not a list".to_string())
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The installed cargo-mutants version from `--version` (`cargo-mutants 27.1.0`).
fn version_of(text: &str) -> Option<&str> {
    text.split_whitespace().nth(1)
}

/// [`baseline_failures`] of the run that wrote to `out`.
fn first_failures(out: &Path) -> String {
    let log = out.join("mutants.out/log/baseline.log");
    std::fs::read_to_string(&log).map_or_else(
        |e| format!("not known, {} cannot be read: {e}", log.display()),
        |text| baseline_failures(&text),
    )
}

/// What a person needs to see why the unmutated tree did not pass, from the baseline's log (the scratch folder is gone by then): the
/// first ten failing lines (`FAIL`, `TIMEOUT`, `SIG...` of nextest, and `error` lines), the `Summary` line, and the last five lines
/// of the log, each at most 200 characters, with terminal colours removed.
pub fn baseline_failures(log: &str) -> String {
    let plain: Vec<String> = log
        .lines()
        .map(strip_colours)
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let failing = |l: &&String| {
        ["FAIL ", "FAIL[", "TIMEOUT", "SIG", "error", "Summary"]
            .iter()
            .any(|p| l.starts_with(p))
            || l.contains("FAIL [")
    };
    let mut picked: Vec<&String> = plain.iter().filter(failing).take(10).collect();
    for l in plain.iter().rev().take(5).rev() {
        if !picked.contains(&l) {
            picked.push(l);
        }
    }
    if picked.is_empty() {
        return "(the baseline log is empty)".to_string();
    }
    picked
        .iter()
        .map(|l| l.chars().take(200).collect::<String>())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// `text` without ANSI escape sequences (`ESC [ ... letter`).
fn strip_colours(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The positive control: [`CONTROL_LIB`] must show [`CONTROL_MISSED`] as MISSED and a caught mutant, else the check cannot see
/// what it is for. `Err` is the cause.
fn control(tool: &dyn Tool, scratch: &Path) -> Result<(), String> {
    let dir = scratch.join("control");
    std::fs::create_dir_all(dir.join("src")).map_err(|e| format!("the control folder cannot be made: {e}"))?;
    std::fs::write(dir.join("Cargo.toml"), CONTROL_MANIFEST).map_err(|e| format!("the control cannot be written: {e}"))?;
    std::fs::write(dir.join("src/lib.rs"), CONTROL_LIB).map_err(|e| format!("the control cannot be written: {e}"))?;
    let out = dir.join("out");
    let a = args(&[
        "--no-shuffle",
        "--jobs",
        "1",
        "--timeout",
        "120",
        "--build-timeout",
        "120",
        "--output",
        &out.to_string_lossy(),
    ]);
    let ran = tool.mutants(&dir, &a, scratch)?;
    if ran.code.is_none() {
        return Err(format!("the control run did not end by itself: {}", ran.stderr));
    }
    let text = std::fs::read_to_string(out.join("mutants.out/outcomes.json")).map_err(|e| {
        format!(
            "the control wrote no outcomes.json ({e}; cargo-mutants exit {:?}: {})",
            ran.code, ran.stderr
        )
    })?;
    let o = parse_outcomes(&text)?;
    // The run's own words go into every refusal (ER-27): CI showed only "0 missed and 0 caught" for weeks, with no cause to act on.
    let said = format!(
        "cargo-mutants exit {:?}; its output ends: {}; its errors end: {}",
        ran.code,
        tail(&ran.stdout),
        ran.stderr
    );
    if o.baseline == Baseline::Failed {
        return Err(format!(
            "the control crate's unmutated tests did not pass (baseline {:?}; {said}). First failures: {}",
            o.baseline,
            first_failures(&out)
        ));
    }
    let missed = o
        .mutants
        .iter()
        .any(|m| m.verdict == Verdict::Missed && m.function == CONTROL_MISSED);
    if !missed || o.count(Verdict::Caught) == 0 {
        return Err(format!(
            "the control crate (`{CONTROL_MISSED}` has no test) showed {} missed and {} caught mutants: the probe cannot tell a tested function from an untested one (baseline {:?}; {said})",
            o.count(Verdict::Missed),
            o.count(Verdict::Caught),
            o.baseline
        ));
    }
    Ok(())
}

/// Whether the installed cargo-mutants is the pin. `Err` is the `not measured` line, with the install command.
fn check_version(tool: &dyn Tool, root: &Path, scratch: &Path) -> Result<(), String> {
    let said = tool
        .mutants(root, &args(&["--version"]), scratch)
        .and_then(|r| r.answer().map(str::to_string));
    match said {
        Ok(v) if version_of(&v) == Some(PIN) => Ok(()),
        Ok(v) => Err(format!(
            "cargo-mutants {} is installed and the pin is {PIN}: install it with `cargo install cargo-mutants --version {PIN} --locked` (an upgrade is one change of mutants_gate::PIN)",
            version_of(&v).unwrap_or("is not")
        )),
        Err(e) => Err(format!(
            "cargo-mutants {PIN} cannot be started ({e}): install it with `cargo install cargo-mutants --version {PIN} --locked`"
        )),
    }
}

/// The mutants `--in-diff` would test in `dir` (one workspace), optionally of one `--shard k/n`: how many.
fn count_listed(
    tool: &dyn Tool,
    dir: &Path,
    diff_arg: &str,
    filters: &[String],
    shard_arg: Option<&str>,
    scratch: &Path,
) -> Result<usize, String> {
    let mut list_args = args(&["--in-diff", diff_arg, "--list", "--json"]);
    list_args.extend(filters.iter().cloned());
    list_args.extend(shard_arg.iter().flat_map(|a| args(&["--shard", a])));
    tool.mutants(dir, &list_args, scratch).and_then(|r| listed(r.answer()?))
}

/// One workspace's part of the diff: where it is listed and run, its diff file, and every mutant `--in-diff` finds there.
struct Part {
    ws: &'static str,
    dir: PathBuf,
    diff_arg: String,
    mutants: Vec<Listed>,
}

/// Writes each workspace's diff to `scratch` and lists its mutants in the folder `dir_for` gives (the plan: the repository; the gate:
/// its checkout, made on the first call). A workspace that cannot be read is a `not_measured` line; `dir_for` failing ends the whole run
/// (`None`), as nothing can be listed.
fn collect_parts(
    tool: &dyn Tool,
    root: &Path,
    base: &str,
    scratch: &Path,
    lines: &mut Vec<String>,
    not_measured: &mut Vec<String>,
    dir_for: &mut dyn FnMut(&str) -> Result<PathBuf, String>,
) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    for ws in WORKSPACES {
        let diff = match tool.diff(root, ws, base) {
            Ok(d) => d,
            Err(e) => {
                not_measured.push(format!("{ws}: the diff against {base} cannot be read ({e})"));
                continue;
            }
        };
        if diff.trim().is_empty() {
            lines.push(format!("{ws}: no Rust source changed since {base}"));
            continue;
        }
        let diff_file = scratch.join(format!("{}.diff", ws.replace('/', "-")));
        if let Err(e) = std::fs::write(&diff_file, &diff) {
            not_measured.push(format!("{ws}: the diff cannot be written ({e})"));
            continue;
        }
        let dir = match dir_for(ws) {
            Ok(d) => d,
            Err(e) => {
                not_measured.push(e);
                return None;
            }
        };
        let diff_arg = diff_file.to_string_lossy().into_owned();
        let listing = tool
            .mutants(&dir, &args(&["--in-diff", &diff_arg, "--list", "--json"]), scratch)
            .and_then(|r| parse_listing(ws, r.answer()?));
        match listing {
            Ok(mutants) => parts.push(Part {
                ws,
                dir,
                diff_arg,
                mutants,
            }),
            Err(e) => not_measured.push(format!("{ws}: the mutants of the diff cannot be listed ({e})")),
        }
    }
    Some(parts)
}

/// Per part, the exact-name filters of the mutants [`select_indexes`] chose over all parts together.
fn chosen_filters(parts: &[Part]) -> Vec<Vec<String>> {
    let all: Vec<Listed> = parts.iter().flat_map(|p| p.mutants.iter().cloned()).collect();
    let chosen = select_indexes(&all, MAX_PER_LANDING);
    let mut start = 0;
    parts
        .iter()
        .map(|p| {
            let end = start + p.mutants.len();
            let names: Vec<&str> = chosen
                .iter()
                .filter(|&&i| i >= start && i < end)
                .map(|&i| all[i].name.as_str())
                .collect();
            start = end;
            name_filters(&names)
        })
        .collect()
}

/// Runs the control, then mutates the changed functions of every workspace in [`WORKSPACES`] between `base` and the commit `head` of
/// the repository at `root`, in a checkout of `head` under the scratch folder `scratch` (mutants are applied in place there, never in
/// `root`). The run's findings and what it could not measure are in the [`Summary`].
pub fn measure(tool: &dyn Tool, root: &Path, head: &str, base: &str, shard: Option<(u32, u32)>, scratch: &Path, mode: Mode) -> Summary {
    let mut s = Summary {
        shard: shard.map(|(k, n)| format!("{k}/{n}")),
        ..Summary::default()
    };
    if let Err(why) = check_version(tool, root, scratch) {
        s.not_measured.push(why);
        return s;
    }
    if let Err(why) = control(tool, scratch) {
        s.broken = Some(why);
        return s;
    }
    let tree = scratch.join("tree");
    let mut checked_out = false;
    let mut dir_for = |ws: &str| -> Result<PathBuf, String> {
        if !checked_out {
            tool.checkout(root, head, &tree)
                .map_err(|e| format!("the checkout of {head} for the mutants cannot be made ({e})"))?;
            checked_out = true;
        }
        Ok(tree.join(ws))
    };
    let Some(parts) = collect_parts(tool, root, base, scratch, &mut s.lines, &mut s.not_measured, &mut dir_for) else {
        return s;
    };
    let total: usize = parts.iter().map(|p| p.mutants.len()).sum();
    if total > MAX_PER_LANDING {
        s.lines.push(format!(
            "{} of the {total} mutants of the diff are over the per-landing cap of {MAX_PER_LANDING} and not run (the plan and the record name them)",
            total - MAX_PER_LANDING
        ));
    }
    let filters = chosen_filters(&parts);
    let mut budget = MAX_MUTANTS;
    for (part, filters) in parts.iter().zip(&filters) {
        let ws = part.ws;
        let slug = ws.replace('/', "-");
        let dir = &part.dir;
        let diff_arg = part.diff_arg.clone();
        let shard_arg = shard.map(|(k, n)| format!("{k}/{n}"));
        if part.mutants.is_empty() {
            s.lines.push(format!("{ws}: the changed lines hold no function to mutate"));
            continue;
        }
        if filters.is_empty() {
            s.lines.push(format!(
                "{ws}: none of its {} mutants is in the landing's choice",
                part.mutants.len()
            ));
            continue;
        }
        let n = match count_listed(tool, dir, &diff_arg, filters, shard_arg.as_deref(), scratch) {
            Ok(n) => n,
            Err(e) => {
                s.not_measured.push(format!("{ws}: the mutants of the diff cannot be listed ({e})"));
                continue;
            }
        };
        if n == 0 {
            s.lines.push(format!("{ws}: this shard's slice of the chosen mutants is empty"));
            continue;
        }
        // A planned shard is whole or not measured (the plan's shard count is what bounds it); an unsharded run takes the cap's slice.
        let take = if shard.is_some() {
            if n > MAX_PER_SHARD { 0 } else { n }
        } else {
            n.min(budget)
        };
        if take == 0 {
            s.over_cap += n;
            let why = if shard.is_some() {
                format!("{ws}: {n} mutants not measured (over the cap of {MAX_PER_SHARD} per shard: plan more shards)")
            } else {
                format!("{ws}: {n} mutants not measured (the cap of {MAX_MUTANTS} is used)")
            };
            // A whole slice refused is a part not measured, said as such, never only a plain line (run 9393).
            if shard.is_some() {
                s.not_measured.push(why.clone());
            }
            s.lines.push(why);
            continue;
        }
        let out = scratch.join(format!("{slug}-out"));
        let mut a = args(&["--in-diff", &diff_arg]);
        a.extend(filters.iter().cloned());
        a.extend(args(&[
            "--in-place",
            "--no-shuffle",
            "--timeout",
            &MUTANT_TIMEOUT_SECS.to_string(),
            "--build-timeout",
            &MUTANT_TIMEOUT_SECS.to_string(),
            "--test-tool",
            "nextest",
            "--output",
            &out.to_string_lossy(),
        ]));
        if let Some(sh) = &shard_arg {
            a.extend(args(&["--shard", sh]));
        } else if take < n {
            // The first `take` in source order: shard 0 of `ceil(n / take)` slices of consecutive mutants (the default method).
            a.extend(args(&["--shard", &format!("0/{}", n.div_ceil(take))]));
        }
        a.extend(args(&["--", "--profile", NEXTEST_PROFILE]));
        a.extend(args(NEXTEST_EXTRA));
        let ran = match tool.mutants(dir, &a, scratch) {
            Ok(r) => r,
            Err(e) => {
                s.not_measured.push(format!("{ws}: {e}"));
                continue;
            }
        };
        // Cut short (the run limit or a signal): the mutants that have a verdict are read, the rest is said not to be measured.
        let cut_short = ran.code.is_none();
        let parsed = std::fs::read_to_string(out.join("mutants.out/outcomes.json"))
            .map_err(|e| format!("no outcomes.json ({e}; cargo-mutants exit {:?}: {})", ran.code, ran.stderr))
            .and_then(|t| parse_outcomes(&t));
        let o = match parsed {
            Ok(o) => o,
            Err(e) => {
                s.not_measured.push(format!("{ws}: {e}"));
                continue;
            }
        };
        if o.baseline != Baseline::Passed {
            s.not_measured.push(format!(
                "{ws}: the tests of the unmutated tree did not pass (baseline {:?}), so no mutant's verdict means anything; fix the tests, then re-run `./dev mutants gate`. First failures: {}",
                o.baseline,
                first_failures(&out)
            ));
            continue;
        }
        if cut_short {
            s.not_measured.push(format!(
                "{ws}: cargo-mutants was cut short by the run limit of {} s or a signal after {} of {n} mutants; the rest is not measured: {}",
                RUN_LIMIT.as_secs(),
                o.mutants.len(),
                ran.stderr
            ));
        }
        let ran_n = o.mutants.len();
        budget = budget.saturating_sub(ran_n);
        let (c, m, t, u) = (
            o.count(Verdict::Caught),
            o.count(Verdict::Missed),
            o.count(Verdict::Timeout),
            o.count(Verdict::Unviable),
        );
        s.tested += ran_n;
        s.caught += c;
        s.missed += m;
        s.timeouts += t;
        s.unviable += u;
        s.over_cap += n.saturating_sub(ran_n);
        s.findings.extend(
            o.mutants
                .iter()
                .filter(|x| x.verdict == Verdict::Missed)
                .map(|x| annotation(ws, x, mode)),
        );
        s.lines.push(format!(
            "{ws}: {} mutants of {n}: {c} caught, {m} MISSED, {t} timed out (not a pass), {u} unviable (not a pass){}",
            ran_n,
            if ran_n < n {
                format!(", {} not measured (cap)", n - ran_n)
            } else {
                String::new()
            }
        ));
    }
    s
}

/// The exit and the text of a [`Summary`] in `mode`.
pub fn report(s: &Summary, mode: Mode, started: std::time::Instant) -> Report {
    let mut text = String::new();
    for f in &s.findings {
        text.push_str(f);
        text.push('\n');
    }
    for l in &s.lines {
        text.push_str(&format!("mutants gate: {l}\n"));
    }
    for why in &s.not_measured {
        text.push_str(&format!("::warning::mutants gate: NOT MEASURED: {why}\n"));
    }
    if let Some(why) = &s.broken {
        text.push_str(&format!("::warning::mutants gate: CHECK BROKEN: {why}. Next step: run `./dev mutants gate --base <rev>` and read the control's output.\n"));
    }
    text.push_str(&format!(
        "mutants gate: {} tested, {} caught, {} MISSED, {} timed out, {} unviable, {} not measured by the cap, {} part(s) not measured, {} ({} s)\n",
        s.tested,
        s.caught,
        s.missed,
        s.timeouts,
        s.unviable,
        s.over_cap,
        s.not_measured.len(),
        if mode == Mode::Gate { "blocking" } else { "report-only: not a failure yet (ER-41)" },
        started.elapsed().as_secs()
    ));
    if let Some(shard) = &s.shard {
        text.push_str(&record::result_line(shard, s, started.elapsed().as_secs()));
        text.push('\n');
    }
    let data = json!({
        "mode": if mode == Mode::Gate { "gate" } else { "report-only" },
        "tested": s.tested, "caught": s.caught, "missed": s.missed, "timeouts": s.timeouts, "unviable": s.unviable,
        "overCap": s.over_cap, "notMeasured": s.not_measured, "broken": s.broken, "findings": s.findings,
    });
    let report = Report::new(data, text);
    report.with_exit(mode.exit(seen(s)))
}

/// What a run saw, for [`Mode::exit`]: a shard that tested nothing while it had something it could not measure (a failed baseline, a slice
/// the cap refused) measured nothing.
fn seen(s: &Summary) -> crate::locks_guard::Seen {
    crate::locks_guard::Seen {
        broken: s.broken.is_some(),
        nothing_measured: s.tested == 0 && (!s.not_measured.is_empty() || s.over_cap > 0),
        part_not_measured: !s.not_measured.is_empty(),
        findings: s.missed > 0,
    }
}

/// How many slices (`--shard k/n`, the `n`) the diff's `n` mutants are split in: one more for each [`SHARD_TARGET`] up to [`MAX_SHARDS`], and
/// beyond that as many as keep every slice within [`MAX_PER_SHARD`], so no shard is handed more than it may test; none for none. The run
/// starts at most [`MAX_SHARDS`] of them ([`Plan::shards`]) and names the rest NOT MEASURED (run 9393: 237 mutants in twelve slices of 20,
/// over the cap, so ten shards refused theirs and nothing said so).
pub fn shard_count(n: usize) -> usize {
    n.div_ceil(SHARD_TARGET).min(MAX_SHARDS).max(n.div_ceil(MAX_PER_SHARD))
}

/// What `mutants plan` found.
#[derive(Debug, Default)]
pub struct Plan {
    /// The mutants of the diff over all workspaces.
    pub count: usize,
    /// The slices the mutants are split in ([`shard_count`]): every shard is `k/slices`.
    pub slices: usize,
    /// The shards the run starts: the first `min(slices, MAX_SHARDS)` slices.
    pub shards: usize,
    /// The mutants the landing tests: at most [`MAX_PER_LANDING`], chosen by [`select_round_robin`].
    pub selected: usize,
    /// Why part of the diff could not be counted: never read as "no mutants" (ER-33).
    pub not_measured: Vec<String>,
    /// One line per workspace.
    pub lines: Vec<String>,
}

/// Counts the mutants `--in-diff` finds in each workspace of [`WORKSPACES`] between `base` and `HEAD` of the repository at `root`, and plans the
/// shards. It only lists (`--list`): nothing is built, applied or checked out.
pub fn plan(tool: &dyn Tool, root: &Path, base: &str, scratch: &Path) -> Plan {
    let mut p = Plan::default();
    if let Err(why) = check_version(tool, root, scratch) {
        p.not_measured.push(why);
        return p;
    }
    let mut dir_for = |ws: &str| -> Result<PathBuf, String> { Ok(root.join(ws)) };
    let parts = collect_parts(tool, root, base, scratch, &mut p.lines, &mut p.not_measured, &mut dir_for).unwrap_or_default();
    for part in &parts {
        p.count += part.mutants.len();
        p.lines
            .push(format!("{}: {} mutants in the changed lines", part.ws, part.mutants.len()));
    }
    p.selected = p.count.min(MAX_PER_LANDING);
    if p.count > p.selected {
        let functions: std::collections::BTreeSet<&str> = parts.iter().flat_map(|x| x.mutants.iter().map(|m| m.group.as_str())).collect();
        p.not_measured.push(format!(
            "{} of the {} mutants are over the per-landing cap of {MAX_PER_LANDING} (user decision 2026-11-28; the {MAX_PER_LANDING} run are chosen round-robin over the {} changed functions); to measure more, dispatch mutants.yml with base set to a commit between {base} and the head (a member's merge): the same base chooses the same {MAX_PER_LANDING}",
            p.count - p.selected,
            p.count,
            functions.len()
        ));
    }
    p.slices = shard_count(p.selected);
    p.shards = p.slices.min(MAX_SHARDS);
    if p.slices > p.shards {
        let per = p.selected.div_ceil(p.slices);
        p.not_measured.push(format!(
            "about {} of the {} mutants (slices {}/{} to {}/{}) are over the run's limit of {MAX_SHARDS} shards of at most {MAX_PER_SHARD}; dispatch mutants.yml again for them after this run, or land the change in smaller parts",
            p.selected.saturating_sub(per * p.shards),
            p.selected,
            p.shards,
            p.slices,
            p.slices - 1,
            p.slices
        ));
    }
    p
}

/// The step outputs of a plan: `run` (whether shards follow), `count` and `shards` (a JSON list of `k/n`, the matrix of mutants.yml).
pub fn plan_outputs(p: &Plan) -> String {
    let list: Vec<String> = (0..p.shards).map(|k| format!("{k}/{}", p.slices)).collect();
    format!(
        "run={}\ncount={}\nselected={}\nslices={}\nshards={}\n",
        p.shards > 0,
        p.count,
        p.selected,
        p.slices,
        json!(list)
    )
}

/// The log text of a plan.
pub fn plan_text(p: &Plan) -> String {
    let mut text = String::new();
    for l in &p.lines {
        text.push_str(&format!("mutants plan: {l}\n"));
    }
    for why in &p.not_measured {
        text.push_str(&format!("::warning::mutants plan: NOT MEASURED: {why}\n"));
    }
    text.push_str(&format!(
        "mutants plan: {} mutants, {} chosen, in {} slice(s) of at most {}, {} shard(s) run\n",
        p.count,
        p.selected,
        p.slices,
        p.selected.div_ceil(p.slices.max(1)),
        p.shards
    ));
    text
}

/// `mutants plan --base <rev>`: the shards for the diff to `HEAD`, written to `GITHUB_OUTPUT` (standard output without it). Exit 0 whatever
/// it found (report-only, ER-41): a diff it could not count plans no shard and says `NOT MEASURED`.
pub fn command_plan(root: Option<PathBuf>, base: &str) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    // The run's own folder under the job's temp folder (or the system's), with an owner record, removed through `safe_remove` as the gate's is.
    let parent = scratch_parent(&root, &crate::process_env::var)?.join("plan");
    let scratch = parent.join(format!("run-{}-{}", std::process::id(), started_stamp()));
    std::fs::create_dir_all(&scratch)
        .map_err(|e| CliError::failure(format!("the scratch folder {} cannot be made: {e}", scratch.display())))?;
    crate::disk::record::write(
        &scratch,
        &crate::disk::record::Record::new(crate::disk::record::Kind::Scratch, "dev:mutants-plan"),
    )
    .map_err(|e| CliError::failure(format!("the scratch folder {} has no owner record: {e}", scratch.display())))?;
    let p = plan(&Real, &root, base, &scratch);
    remove_scratch(&parent, &scratch);
    let out = plan_outputs(&p);
    let mut text = plan_text(&p);
    match crate::process_env::var("GITHUB_OUTPUT").filter(|v| !v.is_empty()) {
        Some(path) => {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
                .and_then(|mut f| f.write_all(out.as_bytes()))
                .map_err(|e| CliError::failure(format!("{path} cannot be written: {e}")))?;
        }
        None => text.push_str(&out),
    }
    Ok(Report::new(
        json!({"count": p.count, "slices": p.slices, "shards": p.shards, "notMeasured": p.not_measured}),
        text,
    ))
}

/// `k/n` of `--shard` (`k` below `n`, as cargo-mutants reads it).
pub fn parse_shard(text: &str) -> Result<(u32, u32), String> {
    let bad = || format!("--shard `{text}` is not k/n with k below n (for example 0/4)");
    let (k, n) = text.split_once('/').ok_or_else(bad)?;
    let (k, n): (u32, u32) = (k.trim().parse().map_err(|_| bad())?, n.trim().parse().map_err(|_| bad())?);
    if n == 0 || k >= n { Err(bad()) } else { Ok((k, n)) }
}

/// The scratch parent: the dev-targets folder's `mutants` where there is one (a developer's machine), else the job's own temp folder (CI has
/// no worktree root: `RUNNER_TEMP`, which the runner makes for this job and removes after it).
fn scratch_parent(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, CliError> {
    match crate::places::dev_targets(crate::kept_names::For::Kept(crate::kept_names::Kept::MutantsScratch), root, env) {
        Ok(targets) => Ok(targets.join("mutants")),
        Err(e) => match env("RUNNER_TEMP").filter(|t| !t.is_empty()) {
            Some(t) => Ok(PathBuf::from(t).join("mutants")),
            None => Err(e),
        },
    }
}

/// `mutants gate --base <rev> [--shard k/n]`.
pub fn command_gate(root: Option<PathBuf>, base: &str, shard: Option<&str>) -> Result<Report, CliError> {
    let shard = shard.map(parse_shard).transpose().map_err(CliError::usage)?;
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let started = std::time::Instant::now();
    let head = crate::git::Git::new(&root)
        .known_commit("HEAD")
        .map_err(|why| CliError::failure(format!("{} has no HEAD commit: {why}", root.display())))?;
    let parent = scratch_parent(&root, &crate::process_env::var)?;
    let scratch = parent.join(format!("run-{}-{}", std::process::id(), started_stamp()));
    std::fs::create_dir_all(&scratch)
        .map_err(|e| CliError::failure(format!("the scratch folder {} cannot be made: {e}", scratch.display())))?;
    crate::disk::record::write(
        &scratch,
        &crate::disk::record::Record::new(crate::disk::record::Kind::Scratch, "dev:mutants-gate"),
    )
    .map_err(|e| CliError::failure(format!("the scratch folder {} has no owner record: {e}", scratch.display())))?;
    let summary = measure(&Real, &root, &head, base, shard, &scratch, MODE);
    remove_scratch(&parent, &scratch);
    Ok(report(&summary, MODE, started))
}

/// The temporary folder the tests of the mutants get: `tmp` below the run's scratch folder. Apart from the checkout, because the tests leave
/// repositories of their own there (no remote: [`crate::safe_remove`] refuses a folder that holds one), and it is removed first by
/// [`crate::safe_remove::remove_under`], which asks for no proof beyond "strictly under the run's folder".
fn scratch_tmp(scratch: &Path) -> PathBuf {
    let dir = scratch.join("tmp");
    let not_known = format!(
        "mutants gate: {} is not there, so tests that need a temporary folder fail",
        dir.display()
    );
    crate::log_text::or_warn(std::fs::create_dir_all(&dir), &not_known);
    dir
}

/// Removes the run's own scratch folder through [`crate::safe_remove`] (it has an owner record, its checkout is clean and has a
/// remote branch at its one commit). A refusal is a warning that names the folder, never silent.
fn remove_scratch(parent: &Path, scratch: &Path) {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Err(e) = crate::safe_remove::remove_under(scratch, &scratch.join("tmp"), home.as_deref()) {
        eprintln!(
            "::warning::mutants gate: the tests' temporary folder in {} was not removed ({e:?})",
            scratch.display()
        );
    }
    if let Err(e) = crate::safe_remove::remove(scratch, std::slice::from_ref(&parent.to_path_buf())) {
        eprintln!(
            "::warning::mutants gate: the scratch folder {} was not removed ({e}); remove it with `./dev` or by hand",
            scratch.display()
        );
    }
}

fn started_stamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::Exit;
    use std::sync::Mutex;

    /// An `outcomes.json` in the shape cargo-mutants 27 writes (checked against a real run of the control crate), with invented names.
    fn outcomes(baseline: &str, mutants: &[(&str, &str, u64, &str)]) -> String {
        let mut list = vec![json!({"scenario": "Baseline", "summary": baseline})];
        for (summary, function, line, what) in mutants {
            list.push(json!({
                "scenario": {"Mutant": {
                    "name": format!("src/a.rs:{line}:5: {what}"),
                    "package": "p",
                    "file": "src/a.rs",
                    "function": {"function_name": function, "return_type": "-> u32"},
                    "span": {"start": {"line": line, "column": 5}, "end": {"line": line, "column": 9}},
                    "replacement": "0",
                    "genre": "FnValue"
                }},
                "summary": summary,
            }));
        }
        json!({"outcomes": list}).to_string()
    }

    /// A scripted cargo-mutants and git: answers by the arguments, writes `outcomes.json` where `--output` says.
    struct Fake {
        version: String,
        control: String,
        /// The control run's exit code and standard error tail.
        control_code: Option<i32>,
        control_stderr: String,
        /// The control's `mutants.out/log/baseline.log`, when it writes one.
        control_baseline_log: Option<String>,
        listed: usize,
        /// The listing's exit code.
        list_code: Option<i32>,
        /// How many functions the listed mutants are spread over (mutant `i` is in function `f{i % groups}`).
        groups: usize,
        run: String,
        run_code: Option<i32>,
        diff: String,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                version: format!("cargo-mutants {PIN}\n"),
                control: outcomes(
                    "Success",
                    &[
                        ("CaughtMutant", "reached", 2, "replace reached -> u32 with 0"),
                        ("MissedMutant", CONTROL_MISSED, 6, "replace unreached -> u32 with 0"),
                    ],
                ),
                control_code: Some(2),
                control_stderr: String::new(),
                control_baseline_log: None,
                listed: 3,
                list_code: Some(0),
                groups: 1,
                run: outcomes("Success", &[("CaughtMutant", "f", 10, "replace f -> u32 with 0")]),
                run_code: Some(0),
                diff: "diff --git a/src/a.rs b/src/a.rs\n".into(),
                calls: Mutex::new(Vec::new()),
            }
        }
        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
        /// The `--list --json` answer as cargo-mutants 27 gives it: `-F` name filters applied, then the `--shard k/n` slice.
        fn listing(&self, a: &[String]) -> String {
            let filters: Vec<regex::Regex> = a
                .windows(2)
                .filter(|w| w[0] == "-F")
                .map(|w| regex::Regex::new(&w[1]).unwrap())
                .collect();
            let mut list: Vec<Value> = (0..self.listed)
                .map(|i| {
                    let f = format!("f{}", i % self.groups.max(1));
                    json!({"name": format!("src/a.rs:{}:5: replace {f} -> u32 with {i}", i + 1), "file": "src/a.rs",
                           "function": {"function_name": f}, "package": "p"})
                })
                .filter(|m| filters.is_empty() || filters.iter().any(|r| r.is_match(m["name"].as_str().unwrap())))
                .collect();
            if let Some(w) = a.windows(2).find(|w| w[0] == "--shard") {
                let (k, n) = parse_shard(&w[1]).unwrap();
                let chunk = list.len().div_ceil(n as usize);
                list = list.into_iter().skip(k as usize * chunk).take(chunk).collect();
            }
            json!(list).to_string()
        }
        /// The names the mutants run was limited to (its `-F` filters), in order.
        fn run_filters(&self) -> Vec<String> {
            let calls = self.calls();
            let run = calls
                .iter()
                .find(|a| a.iter().any(|x| x == "--test-tool"))
                .expect("the mutants run");
            run.windows(2).filter(|w| w[0] == "-F").map(|w| w[1].clone()).collect()
        }
    }

    impl Tool for Fake {
        fn mutants(&self, cwd: &Path, a: &[String], _tmp: &Path) -> Result<Ran, String> {
            self.calls.lock().unwrap().push(a.to_vec());
            // Through the conversion the real tool uses, so the fake gives no answer that `Real` can't give.
            let ran = |code: Option<i32>, stdout: &str, stderr: &str| {
                let end = code.map_or(paddock_proc::Outcome::TimedOut, |c| {
                    paddock_proc::Outcome::fake_exit(u8::try_from(c).unwrap())
                });
                let out = paddock_proc::Output::fake(end, stdout, stderr);
                Ran::of(&if code.is_none() { out.cut_stdout().cut_stderr() } else { out })
            };
            if a == ["--version"] {
                return ran(Some(0), &self.version, "");
            }
            if a.iter().any(|x| x == "--list") {
                return ran(self.list_code, &self.listing(a), "");
            }
            let control = cwd.ends_with("control");
            let text = if control { &self.control } else { &self.run };
            let out = a.iter().position(|x| x == "--output").map(|i| PathBuf::from(&a[i + 1])).unwrap();
            std::fs::create_dir_all(out.join("mutants.out/log")).unwrap();
            std::fs::write(out.join("mutants.out/outcomes.json"), text).unwrap();
            if !control {
                return ran(self.run_code, "", "");
            }
            if let Some(log) = &self.control_baseline_log {
                std::fs::write(out.join("mutants.out/log/baseline.log"), log).unwrap();
            }
            ran(self.control_code, "", &self.control_stderr)
        }
        fn diff(&self, _root: &Path, ws: &str, _base: &str) -> Result<String, String> {
            Ok(if ws == "crates" { self.diff.clone() } else { String::new() })
        }
        fn checkout(&self, _root: &Path, head: &str, tree: &Path) -> Result<(), String> {
            self.calls.lock().unwrap().push(vec!["checkout".into(), head.into()]);
            std::fs::create_dir_all(tree).map_err(|e| e.to_string())
        }
    }

    fn measure_with(f: &Fake) -> Summary {
        let scratch = tempfile::tempdir().unwrap();
        measure(f, scratch.path(), "headsha", "base", None, scratch.path(), Mode::ReportOnly)
    }

    #[test]
    fn the_outcomes_of_a_run_are_read_by_verdict() {
        let text = outcomes(
            "Success",
            &[
                ("CaughtMutant", "a", 1, "replace a -> u32 with 0"),
                ("MissedMutant", "b", 7, "replace * with + in b"),
                ("Timeout", "c", 9, "replace c -> u32 with 1"),
                ("Unviable", "d", 11, "replace d -> String with String::new()"),
            ],
        );
        let o = parse_outcomes(&text).unwrap();
        assert_eq!(o.baseline, Baseline::Passed);
        let counts = [Verdict::Caught, Verdict::Missed, Verdict::Timeout, Verdict::Unviable].map(|v| o.count(v));
        assert_eq!(counts, [1, 1, 1, 1]);
        let missed = o.mutants.iter().find(|m| m.verdict == Verdict::Missed).unwrap();
        assert_eq!(
            (missed.function.as_str(), missed.line, missed.mutation.as_str()),
            ("b", 7, "replace * with + in b")
        );
        assert_eq!(parse_outcomes(&outcomes("Failure", &[])).unwrap().baseline, Baseline::Failed);
    }

    #[test]
    fn a_summary_this_version_does_not_know_and_a_text_that_is_no_json_are_errors_not_skips() {
        assert!(
            parse_outcomes(&outcomes("Success", &[("Skipped", "a", 1, "x")]))
                .unwrap_err()
                .contains("Skipped")
        );
        assert!(parse_outcomes("not json").is_err());
        assert!(parse_outcomes("{}").is_err());
    }

    #[test]
    fn a_finding_names_the_function_and_the_mutation_and_is_a_warning_while_report_only() {
        let m = Tested {
            file: "src/a.rs".into(),
            line: 6,
            function: "unreached".into(),
            mutation: "replace unreached -> u32 with 0".into(),
            verdict: Verdict::Missed,
        };
        let w = annotation("crates", &m, Mode::ReportOnly);
        assert!(w.starts_with("::warning file=crates/src/a.rs,line=6::"), "{w}");
        assert!(w.contains("`unreached`") && w.contains("replace unreached -> u32 with 0"), "{w}");
        assert!(annotation("crates", &m, Mode::Gate).starts_with("::error "));
    }

    /// Positive control (ER-33): the run that shows a MISSED mutant, with the timeouts and unviable ones counted apart.
    #[test]
    fn a_missed_mutant_is_a_finding_and_timeouts_and_unviable_ones_are_counted_apart_never_as_caught() {
        let mut f = Fake::new();
        f.listed = 4;
        f.run = outcomes(
            "Success",
            &[
                ("CaughtMutant", "f", 10, "replace f -> u32 with 0"),
                ("MissedMutant", "g", 20, "replace g -> bool with true"),
                ("Timeout", "h", 30, "replace h -> u32 with 1"),
                ("Unviable", "i", 40, "replace i -> String with String::new()"),
            ],
        );
        let s = measure_with(&f);
        assert_eq!((s.tested, s.caught, s.missed, s.timeouts, s.unviable), (4, 1, 1, 1, 1));
        assert_eq!(s.findings.len(), 1);
        assert!(
            s.findings[0].contains("`g`") && s.findings[0].contains("replace g -> bool with true"),
            "{:?}",
            s.findings
        );
        assert!(s.not_measured.is_empty() && s.broken.is_none());
        let r = report(&s, Mode::ReportOnly, std::time::Instant::now());
        assert_eq!(r.exit, Exit::Ok, "report-only never fails (ER-41)");
        assert!(
            r.text.contains("1 timed out (not a pass)") && r.text.contains("1 unviable (not a pass)"),
            "{}",
            r.text
        );
        assert_eq!(report(&s, Mode::Gate, std::time::Instant::now()).exit, Exit::Findings);
    }

    /// A control that cannot see a missed mutant makes the whole row `check broken`, and nothing after it runs.
    #[test]
    fn a_control_that_shows_no_missed_mutant_is_check_broken_and_looks_at_nothing() {
        let mut f = Fake::new();
        f.control = outcomes("Success", &[("CaughtMutant", "reached", 2, "replace reached -> u32 with 0")]);
        let s = measure_with(&f);
        assert!(s.broken.as_deref().is_some_and(|b| b.contains("cannot tell")), "{:?}", s.broken);
        assert_eq!(s.tested, 0);
        assert!(
            f.calls().iter().all(|a| !a.iter().any(|x| x == "--in-diff")),
            "no diff mutated after a broken control"
        );
        let r = report(&s, Mode::Gate, std::time::Instant::now());
        assert_eq!(r.exit, Exit::CheckBroken);
        assert!(r.text.contains("CHECK BROKEN"), "{}", r.text);
        // Rule 113: report-only too, a broken control ends the shard red (runs 9521 to 9826 were green).
        assert_eq!(report(&s, Mode::ReportOnly, std::time::Instant::now()).exit, Exit::CheckBroken);
    }

    /// Rule 113: a report-only shard that measured nothing is not measured (exit 6), never green; one that measured
    /// some of its mutants, or found MISSED ones, stays a pass with warnings until the gate is flipped (ER-41).
    #[test]
    fn a_report_only_shard_that_measured_nothing_is_not_measured_and_findings_stay_warnings() {
        let now = std::time::Instant::now;
        let nothing = Summary {
            not_measured: vec!["crates: the tests of the unmutated tree did not pass".into()],
            ..Summary::default()
        };
        assert_eq!(report(&nothing, Mode::ReportOnly, now()).exit, Exit::NotMeasured);
        let capped = Summary {
            over_cap: 12,
            ..Summary::default()
        };
        assert_eq!(report(&capped, Mode::ReportOnly, now()).exit, Exit::NotMeasured);
        let part = Summary {
            tested: 3,
            caught: 2,
            missed: 1,
            not_measured: vec!["crates: cut short".into()],
            ..Summary::default()
        };
        assert_eq!(report(&part, Mode::ReportOnly, now()).exit, Exit::Ok);
        assert_eq!(report(&part, Mode::Gate, now()).exit, Exit::NotMeasured);
        assert_eq!(
            report(&Summary::default(), Mode::ReportOnly, now()).exit,
            Exit::Ok,
            "no Rust change: nothing to measure"
        );
    }

    /// A control whose run stopped before any mutant (CI's runs 9521 to 9826: 0 missed, 0 caught, no cause in the log) names why: the
    /// baseline, cargo-mutants' exit code and its standard error (ER-27), never only "cannot tell".
    #[test]
    fn a_control_that_stopped_before_its_mutants_names_the_exit_code_and_the_error() {
        let mut f = Fake::new();
        f.control = json!({"outcomes": []}).to_string();
        f.control_code = Some(1);
        f.control_stderr = "Error: invented cause of the control's stop".into();
        let s = measure_with(&f);
        let b = s.broken.expect("a control with no mutant is check broken");
        assert!(b.contains("exit Some(1);"), "{b}");
        assert!(b.contains("invented cause of the control's stop"), "{b}");
        assert!(b.contains("Absent"), "{b}");
    }

    /// A control whose unmutated crate did not pass is check broken with the baseline's first failures, as a workspace's run says.
    #[test]
    fn a_control_whose_baseline_failed_is_check_broken_with_the_baseline_failures() {
        let mut f = Fake::new();
        f.control = outcomes("Failure", &[]);
        f.control_code = Some(4);
        f.control_baseline_log = Some("error: invented linker failure\n".into());
        let s = measure_with(&f);
        let b = s.broken.expect("a control whose baseline failed is check broken");
        assert!(b.contains("baseline Failed"), "{b}");
        assert!(b.contains("invented linker failure"), "{b}");
        assert!(b.contains("exit Some(4);"), "{b}");
        // Without the baseline's log, what failed first is not known, which is not "the log is empty".
        f.control_baseline_log = None;
        let b = measure_with(&f).broken.unwrap();
        assert!(b.contains("not known") && b.contains("baseline.log cannot be read"), "{b}");
    }

    #[test]
    fn a_temporary_folder_that_cannot_be_made_is_said() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("tmp"), "a file").unwrap();
        let (_, said) = crate::log_text::heard(|| scratch_tmp(d.path()));
        assert!(
            said.contains("::warning::mutants gate: ") && said.contains("is not there"),
            "{said}"
        );
    }

    /// CI's sccache 0.20 refuses an incremental compile unless `SCCACHE_ALLOW_INCREMENTAL` lets it through ("sccache: incremental
    /// compilation is prohibited: Unset CARGO_INCREMENTAL to continue, or set SCCACHE_ALLOW_INCREMENTAL=1"; trial run 9830), so with
    /// `RUSTC_WRAPPER=sccache` every cargo-mutants baseline, the control's included, failed in 0.2 s (mutants runs 9521 to 9826).
    #[test]
    fn an_incremental_mutants_build_lets_sccache_pass_the_incremental_crates_through() {
        let cmd = mutants_command(Path::new("."), &[], Path::new("."));
        let env = |k: &str| {
            cmd.get_envs()
                .find(|(n, _)| *n == std::ffi::OsStr::new(k))
                .and_then(|(_, v)| v)
                .map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(env("CARGO_INCREMENTAL").as_deref(), Some("1"));
        assert_eq!(env("SCCACHE_ALLOW_INCREMENTAL").as_deref(), Some("1"));
    }

    #[test]
    fn another_cargo_mutants_version_is_not_measured_with_the_install_command() {
        let mut f = Fake::new();
        f.version = "cargo-mutants 26.0.0\n".into();
        let s = measure_with(&f);
        assert_eq!(s.not_measured.len(), 1);
        assert!(
            s.not_measured[0].contains(&format!("cargo install cargo-mutants --version {PIN} --locked")),
            "{:?}",
            s.not_measured
        );
        assert_eq!(f.calls().len(), 1, "only the version was asked");
        assert_eq!(report(&s, Mode::Gate, std::time::Instant::now()).exit, Exit::NotMeasured);
    }

    #[test]
    fn a_failing_baseline_or_a_cut_short_run_is_not_measured_never_clean() {
        let mut f = Fake::new();
        f.run = outcomes("Failure", &[]);
        let s = measure_with(&f);
        assert!(s.not_measured.iter().any(|w| w.contains("unmutated tree")), "{:?}", s.not_measured);
        // The baseline left no log: what failed first is not known, and the reason stands there.
        assert!(
            s.not_measured.iter().any(|w| w.contains("baseline.log cannot be read")),
            "{:?}",
            s.not_measured
        );
        let mut f = Fake::new();
        f.run_code = None;
        let s = measure_with(&f);
        assert!(s.not_measured.iter().any(|w| w.contains("cut short")), "{:?}", s.not_measured);
        assert_eq!(
            s.tested, 1,
            "the mutant that has a verdict is read, never lost, and never taken for the whole run"
        );
    }

    /// The mutants a shard finished before [`RUN_LIMIT`] are in its `outcomes.json`, so its end by the limit is a result, not an error.
    #[test]
    fn a_run_that_really_met_its_limit_is_read_as_cut_short_and_gives_no_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let slow = paddock_testkit::Actions::new()
            .stdout("1 mutant tested")
            .sleeps(Duration::from_secs(30));
        let cargo = paddock_testkit::StandIn::new(tmp.path(), "cargo-slow")
            .answers(slow)
            .install()
            .unwrap();
        let out = run_bounded(command(cargo.program()), Limits::new(Duration::from_millis(500))).unwrap();
        assert_eq!(out.outcome, paddock_proc::Outcome::TimedOut);
        let ran = Ran::of(&out).unwrap();
        assert_eq!(ran.code, None);
        assert!(ran.answer().unwrap_err().contains("ended before it was done"), "{ran:?}");
    }

    /// A list counts only after exit 0, whatever its text looks like.
    #[test]
    fn a_listing_with_another_end_than_exit_0_is_not_measured_and_no_mutant_runs() {
        for code in [None, Some(1), Some(70)] {
            let mut f = Fake::new();
            f.list_code = code;
            let s = measure_with(&f);
            assert!(
                s.not_measured.iter().any(|w| w.contains("cannot be listed")),
                "{code:?}: {:?}",
                s.not_measured
            );
            assert_eq!(s.tested, 0, "{code:?}");
        }
    }

    #[test]
    fn a_diff_with_more_mutants_than_the_cap_runs_a_slice_and_counts_the_rest_as_not_measured() {
        let mut f = Fake::new();
        f.listed = MAX_MUTANTS * 2 + 10;
        let s = measure_with(&f);
        let run = f
            .calls()
            .into_iter()
            .find(|a| a.iter().any(|x| x == "--shard"))
            .expect("a shard argument");
        let i = run.iter().position(|x| x == "--shard").unwrap();
        assert_eq!(run[i + 1], "0/3", "ceil({} / {MAX_MUTANTS}) slices", MAX_MUTANTS * 2 + 10);
        assert_eq!(
            s.over_cap,
            MAX_MUTANTS * 2 + 10 - 1,
            "the fake ran one mutant: the others are not measured"
        );
        let after = run.iter().position(|x| x == "--").unwrap();
        assert_eq!(
            &run[after + 1..after + 3],
            ["--profile", NEXTEST_PROFILE],
            "the mutants' tests run under CI's nextest profile"
        );
    }

    #[test]
    fn nothing_to_mutate_is_said_and_never_counted_as_tested() {
        let mut f = Fake::new();
        f.listed = 0;
        let s = measure_with(&f);
        assert_eq!(s.tested, 0);
        assert!(s.lines.iter().any(|l| l.contains("no function to mutate")), "{:?}", s.lines);
        assert!(
            s.lines.iter().any(|l| l.starts_with("tools/paddock-dev: no Rust source changed")),
            "{:?}",
            s.lines
        );
    }

    /// The control must stay a crate whose second function no test reaches: a "fix" that adds a test for it blinds the probe.
    #[test]
    fn the_control_crate_has_a_function_no_test_reaches() {
        let (code, tests) = CONTROL_LIB.split_once(concat!("#[cfg(", "test)]")).unwrap();
        assert!(code.contains(&format!("fn {CONTROL_MISSED}")));
        assert!(!tests.contains(CONTROL_MISSED), "a test reaches the control's untested function");
        assert!(tests.contains("super::reached"));
    }

    /// The mutants run in place in a checkout of the committed head, never in the repository: the run asks for one, and passes `--in-place`.
    #[test]
    fn the_mutants_run_in_place_in_a_checkout_of_the_head_never_in_the_repository() {
        let f = Fake::new();
        let _ = measure_with(&f);
        let calls = f.calls();
        assert!(calls.iter().any(|a| a == &["checkout", "headsha"]), "{calls:?}");
        let run = calls
            .iter()
            .find(|a| a.iter().any(|x| x == "--test-tool"))
            .expect("the mutants run");
        assert!(run.iter().any(|x| x == "--in-place"), "{run:?}");
    }

    /// A caught mutant needs one failing test: the mutants' nextest stops at the first and ends the running tests, and retries
    /// nothing (the `ci` profile turns fail-fast off and retries once; docs/benchmarks.md, "Mutation testing: the per-mutant cost").
    #[test]
    fn the_mutants_tests_stop_at_the_first_failure_and_retry_nothing() {
        let f = Fake::new();
        let _ = measure_with(&f);
        let calls = f.calls();
        let run = calls
            .iter()
            .find(|a| a.iter().any(|x| x == "--test-tool"))
            .expect("the mutants run");
        let after = run.iter().position(|x| x == "--").expect("nextest arguments");
        let nextest: Vec<&str> = run[after + 1..].iter().map(String::as_str).collect();
        assert!(nextest.contains(&"--max-fail=1:immediate"), "{nextest:?}");
        assert!(nextest.contains(&"--retries=0"), "{nextest:?}");
        assert_eq!(&nextest[..2], ["--profile", NEXTEST_PROFILE], "still CI's profile and its bounds");
    }

    /// A shard holding more than the per-shard cap measures nothing; that is said as NOT MEASURED (a warning), never only as a plain
    /// line a reader can miss (run 9393: ten of twelve shards refused 20 mutants each and the run read green).
    #[test]
    fn a_shard_over_the_cap_is_not_measured_and_names_the_cap_it_is_over() {
        let mut over = Fake::new();
        over.listed = 2 * MAX_PER_SHARD + 2;
        let scratch = tempfile::tempdir().unwrap();
        let s = measure(
            &over,
            scratch.path(),
            "headsha",
            "base",
            Some((0, 2)),
            scratch.path(),
            Mode::ReportOnly,
        );
        assert_eq!(s.not_measured.len(), 1, "{:?}", s.not_measured);
        assert!(
            s.not_measured[0].contains(&format!("cap of {MAX_PER_SHARD} per shard")),
            "{:?}",
            s.not_measured
        );
        let text = report(&s, Mode::ReportOnly, std::time::Instant::now()).text;
        assert!(text.contains("NOT MEASURED"), "{text}");
    }

    /// A diff with more mutants than the shards can hold plans every shard within the cap and names the rest NOT MEASURED in the plan
    /// (run 9393: 237 mutants in twelve shards of 20, over the cap of 16, so ten shards measured nothing and nothing said so).
    #[test]
    fn a_plan_keeps_every_shard_within_the_cap_and_names_what_it_leaves_out() {
        for n in [
            1,
            SHARD_TARGET,
            SHARD_TARGET * MAX_SHARDS + 1,
            MAX_SHARDS * MAX_PER_SHARD,
            MAX_SHARDS * MAX_PER_SHARD + 5,
            1000,
        ] {
            let mut f = Fake::new();
            f.listed = n;
            let scratch = tempfile::tempdir().unwrap();
            let p = plan(&f, scratch.path(), "base", scratch.path());
            let shards = plan_outputs(&p);
            let list: Vec<String> = serde_json::from_str(shards.lines().find_map(|l| l.strip_prefix("shards=")).unwrap()).unwrap();
            assert!(!list.is_empty() && list.len() <= MAX_SHARDS, "n {n}: {list:?}");
            // Every shard is k/total of one split: total slices of at most the cap each, of which the first MAX_SHARDS run.
            let total = parse_shard(&list[0]).unwrap().1 as usize;
            assert!(list.iter().all(|s| parse_shard(s).unwrap().1 as usize == total), "{list:?}");
            let chosen = n.min(MAX_PER_LANDING);
            assert_eq!(p.selected, chosen, "{p:?}");
            assert!(
                chosen.div_ceil(total) <= MAX_PER_SHARD,
                "n {n}: {total} slices of {}",
                chosen.div_ceil(total)
            );
            // The landing cap leaves mutants out before the shard limit can (MAX_PER_LANDING fits in MAX_SHARDS shards).
            const { assert!(MAX_PER_LANDING <= MAX_SHARDS * MAX_PER_SHARD) };
            let fits = n <= MAX_PER_LANDING;
            assert_eq!(p.not_measured.is_empty(), fits, "n {n}: {p:?}");
            if !fits {
                assert!(plan_text(&p).contains("NOT MEASURED"), "{}", plan_text(&p));
            }
        }
    }

    /// Every shard prints one result line (JSON) the record job reads, so a shard that printed none is known to have measured nothing.
    #[test]
    fn a_shard_prints_one_result_line_with_its_counts() {
        let f = Fake::new();
        let scratch = tempfile::tempdir().unwrap();
        let s = measure(
            &f,
            scratch.path(),
            "headsha",
            "base",
            Some((1, 4)),
            scratch.path(),
            Mode::ReportOnly,
        );
        let text = report(&s, Mode::ReportOnly, std::time::Instant::now()).text;
        let lines: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("mutants shard result: ")).collect();
        assert_eq!(lines.len(), 1, "{text}");
        let v: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!((v["shard"].as_str(), v["tested"].as_u64()), (Some("1/4"), Some(1)), "{v}");
    }

    /// The mutants build incrementally even where CI turned incremental builds off for sccache (`CARGO_INCREMENTAL=0`): the explicit
    /// value on the child wins over the inherited one. Without it each mutant rebuilt the whole crate (docs/benchmarks.md).
    #[test]
    fn the_mutants_build_incrementally_whatever_the_caller_set() {
        let d = tempfile::tempdir().unwrap();
        let cmd = mutants_command(d.path(), &args(&["--list"]), d.path());
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        assert!(envs.contains(&("CARGO_INCREMENTAL".into(), Some("1".into()))), "{envs:?}");
        assert!(envs.iter().any(|(k, _)| k == "TMPDIR"), "{envs:?}");
        let argv: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(argv, ["mutants", "--list"]);
    }

    /// User decision, 2026-11-28 (in chat): a landing tests at most MAX_PER_LANDING mutants, the plan splits only those, and the rest is
    /// NOT MEASURED in the plan with the reason and the base.
    #[test]
    fn a_landing_over_the_cap_plans_only_the_capped_mutants_and_names_the_rest() {
        let mut f = Fake::new();
        f.listed = 200;
        f.groups = 20;
        let scratch = tempfile::tempdir().unwrap();
        let p = plan(&f, scratch.path(), "basesha", scratch.path());
        let out = plan_outputs(&p);
        assert!(out.contains("count=200\n"), "{out}");
        assert!(out.contains(&format!("selected={MAX_PER_LANDING}\n")), "{out}");
        assert_eq!(p.slices, shard_count(MAX_PER_LANDING), "{p:?}");
        let why = p
            .not_measured
            .iter()
            .find(|w| w.contains("per-landing cap"))
            .unwrap_or_else(|| panic!("{p:?}"));
        assert!(
            why.contains(&format!("{} of the 200", 200 - MAX_PER_LANDING)) && why.contains("basesha"),
            "{why}"
        );
    }

    /// The capped mutants are chosen round-robin over the changed functions, so every function gets its share, and the same diff always
    /// gives the same choice (each shard chooses again from its own listing, and must agree with the plan).
    #[test]
    fn the_capped_mutants_are_chosen_evenly_over_the_functions_and_the_same_every_time() {
        let run = || {
            let mut f = Fake::new();
            f.listed = 200;
            f.groups = 3;
            let scratch = tempfile::tempdir().unwrap();
            let s = measure(
                &f,
                scratch.path(),
                "headsha",
                "base",
                Some((0, 6)),
                scratch.path(),
                Mode::ReportOnly,
            );
            assert!(s.not_measured.is_empty(), "a slice of 10 of the capped 60: {:?}", s.not_measured);
            f.run_filters()
        };
        let first = run();
        assert_eq!(
            first.len(),
            MAX_PER_LANDING,
            "every shard limits its run to the landing's capped choice: {first:?}"
        );
        for g in 0..3 {
            let n = first.iter().filter(|r| r.contains(&format!("replace f{g} "))).count();
            assert_eq!(n, MAX_PER_LANDING / 3, "function f{g}: {first:?}");
        }
        assert_eq!(first, run(), "the choice is deterministic");
    }

    /// Round-robin keeps a small function whole and splits the rest evenly.
    #[test]
    fn round_robin_takes_one_mutant_of_each_function_in_turn() {
        let m = |name: &str, function: &str| Listed {
            name: name.into(),
            group: function.into(),
        };
        let mut all = vec![
            m("a1", "a"),
            m("a2", "a"),
            m("a3", "a"),
            m("a4", "a"),
            m("b1", "b"),
            m("c1", "c"),
            m("c2", "c"),
            m("c3", "c"),
        ];
        assert_eq!(select_round_robin(&all, 5), ["a1", "b1", "c1", "a2", "c2"]);
        assert_eq!(select_round_robin(&all, 100).len(), all.len());
        all.clear();
        assert!(select_round_robin(&all, 5).is_empty());
    }

    #[test]
    fn a_shard_is_k_of_n_with_k_below_n() {
        assert_eq!(parse_shard("0/4"), Ok((0, 4)));
        assert_eq!(parse_shard("3/4"), Ok((3, 4)));
        for bad in ["4/4", "0/0", "a/4", "1", "-1/4", ""] {
            assert!(parse_shard(bad).is_err(), "{bad}");
        }
    }

    /// A planned shard goes to cargo-mutants whole (the listing and the run), is never sliced again, and a shard over the budget is
    /// not measured, never a partial pass.
    #[test]
    fn a_planned_shard_is_passed_on_whole_and_one_over_the_budget_is_not_measured() {
        let f = Fake::new();
        let scratch = tempfile::tempdir().unwrap();
        let s = measure(
            &f,
            scratch.path(),
            "headsha",
            "base",
            Some((1, 4)),
            scratch.path(),
            Mode::ReportOnly,
        );
        let shards: Vec<Vec<String>> = f.calls().into_iter().filter(|a| a.iter().any(|x| x == "--shard")).collect();
        assert_eq!(shards.len(), 2, "the listing and the run: {shards:?}");
        assert!(
            shards.iter().all(|a| a.windows(2).any(|w| w[0] == "--shard" && w[1] == "1/4")),
            "{shards:?}"
        );
        assert_eq!(s.tested, 1);
        let mut over = Fake::new();
        over.listed = 2 * MAX_PER_SHARD + 2;
        let scratch = tempfile::tempdir().unwrap();
        let s = measure(
            &over,
            scratch.path(),
            "headsha",
            "base",
            Some((0, 2)),
            scratch.path(),
            Mode::ReportOnly,
        );
        assert_eq!((s.tested, s.over_cap), (0, MAX_PER_SHARD + 1), "{:?}", s.lines);
        // The slice is over the shard cap, not the landing cap.
        const { assert!(MAX_PER_SHARD * 2 + 2 <= MAX_PER_LANDING) };
        assert!(s.lines.iter().any(|l| l.contains("plan more shards")), "{:?}", s.lines);
    }

    #[test]
    fn the_baseline_failures_are_the_failing_lines_and_the_tail_of_its_log_without_colours() {
        let log =
            "   Compiling x\n        PASS [ 1s] a::b\n\u{1b}[31;1m        FAIL\u{1b}[0m [ 2s] a::c\nerror: test run failed\nlast line\n";
        let got = baseline_failures(log);
        assert!(
            got.contains("FAIL [ 2s] a::c") && got.contains("error: test run failed") && got.contains("last line"),
            "{got}"
        );
        assert!(!got.contains('\u{1b}'), "{got}");
        assert_eq!(baseline_failures(""), "(the baseline log is empty)");
        let many: String = (0..30).map(|i| format!("FAIL [ 1s] t{i}\n")).collect();
        assert!(baseline_failures(&many).matches("FAIL [ 1s] t").count() <= 15, "bounded");
    }

    #[test]
    fn the_pin_is_a_plain_version() {
        assert!(
            PIN.split('.').count() == 3 && PIN.split('.').all(|p| p.parse::<u32>().is_ok()),
            "{PIN}"
        );
    }

    /// The planned shards follow the diff's mutant count (user decision 143, 2026-11-28), not a fixed eight: none for none, one more
    /// for each `SHARD_TARGET`, never over `MAX_SHARDS`.
    #[test]
    fn the_shards_follow_the_mutant_count() {
        assert_eq!(shard_count(0), 0);
        assert_eq!(shard_count(1), 1);
        assert_eq!(shard_count(SHARD_TARGET), 1);
        assert_eq!(shard_count(SHARD_TARGET + 1), 2);
        assert_eq!(shard_count(SHARD_TARGET * MAX_SHARDS), MAX_SHARDS);
        assert_eq!(
            shard_count(SHARD_TARGET * MAX_SHARDS + 1),
            MAX_SHARDS,
            "capped: the shard cap decides the rest"
        );
    }

    #[test]
    fn the_plan_counts_the_mutants_of_every_workspace_and_names_one_shard_for_each_slice() {
        let mut f = Fake::new();
        f.listed = SHARD_TARGET + 1;
        let scratch = tempfile::tempdir().unwrap();
        let p = plan(&f, scratch.path(), "base", scratch.path());
        // Only `crates` has a diff in the fake: one more than a shard's target, two shards. Nothing is checked out or run: listing mutates nothing.
        assert_eq!((p.count, p.shards, p.slices), (SHARD_TARGET + 1, 2, 2), "{p:?}");
        assert!(p.not_measured.is_empty(), "{p:?}");
        assert!(
            f.calls()
                .iter()
                .all(|c| c[0] != "checkout" && !c.contains(&"--in-place".to_string())),
            "{:?}",
            f.calls()
        );
        let out = plan_outputs(&p);
        assert!(
            out.contains("run=true\n")
                && out.contains(&format!("count={}\n", SHARD_TARGET + 1))
                && out.contains("slices=2\n")
                && out.contains("shards=[\"0/2\",\"1/2\"]\n"),
            "{out}"
        );
    }

    #[test]
    fn a_diff_without_mutants_plans_no_shard_and_a_listing_that_fails_is_not_measured_never_a_clean_run() {
        let mut f = Fake::new();
        f.listed = 0;
        let scratch = tempfile::tempdir().unwrap();
        let none = plan(&f, scratch.path(), "base", scratch.path());
        assert_eq!((none.count, none.shards), (0, 0));
        assert!(plan_outputs(&none).contains("run=false\n") && plan_outputs(&none).contains("shards=[]\n"));
        // The pinned tool is missing: nothing can be listed, which is not "no mutants" (ER-33).
        let mut g = Fake::new();
        g.version = "cargo-mutants 0.0.1\n".into();
        let broken = plan(&g, scratch.path(), "base", scratch.path());
        assert_eq!(broken.shards, 0);
        assert_eq!(broken.not_measured.len(), 1, "{broken:?}");
        assert!(plan_outputs(&broken).contains("run=false\n"));
        assert!(plan_text(&broken).contains("NOT MEASURED"), "{}", plan_text(&broken));
    }

    /// The scratch parent (user decision 143): the dev-targets folder's `mutants` where there is one, else the job's `RUNNER_TEMP`, else the cause.
    /// Written against the proof run 9374's two MISSED mutants (`-> Ok(Default::default())` and `delete !` of the empty-value filter).
    #[test]
    fn the_scratch_parent_is_the_dev_targets_folder_else_the_runner_temp_else_the_cause() {
        let dir = tempfile::tempdir().unwrap();
        let (root, targets, runner) = (dir.path().join("repo"), dir.path().join("targets"), dir.path().join("runner"));
        std::fs::create_dir_all(&root).unwrap();
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let env = |vars: Vec<(&'static str, String)>| move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        // A named dev-targets folder wins over RUNNER_TEMP.
        let both = env(vec![
            (crate::places::DEV_TARGETS_ENV, text(&targets)),
            ("RUNNER_TEMP", text(&runner)),
        ]);
        assert_eq!(scratch_parent(&root, &both).unwrap(), targets.join("mutants"));
        // CI has no dev-targets folder: the job's temp folder.
        let ci = env(vec![("RUNNER_TEMP", text(&runner))]);
        assert_eq!(scratch_parent(&root, &ci).unwrap(), runner.join("mutants"));
        // An empty RUNNER_TEMP is no folder: the dev-targets cause, never a path below "".
        assert!(scratch_parent(&root, &env(vec![("RUNNER_TEMP", String::new())])).is_err());
        assert!(scratch_parent(&root, &env(vec![])).is_err());
    }
}
