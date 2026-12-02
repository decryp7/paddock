//! `dev ci playwright-list` (user decision 211, 2026-12-02): a spec file that does not load fails locally, in seconds.
//!
//! Playwright loads every spec of a run before it starts a test; a spec that throws while loading (run 9569: `Cannot use({ trace }) in a
//! describe group`) drops every test of the run, and only a CI run showed it. `playwright test --list` loads the specs and the config,
//! starts no web server and runs no test, so it is a cheap static row of the push gate and of the member gate.
//!
//! The command gets the changed files that can affect a Playwright project ([`is_candidate`]), finds the projects (every tracked
//! `playwright.config.ts`) they belong to ([`owners`]) and runs `node_modules/.bin/playwright test --list --reporter=json` in each project's
//! folder. The JSON reporter is the tool's own parser output (ER-42): [`judge`] reads its `errors` and its specs.
//!
//! - a load error in `errors` is a finding, with the file, the line and the message;
//! - **0 tests listed is `check broken`** (exit 7, ER-33): a config that selects nothing, or output that cannot be read, proves nothing;
//! - a missing `node_modules` or, for an app, a missing or stale `ui/dist` (the app configs' build guard throws at load) is **not measured**
//!   (exit 6) with the reason and the next step, never a pass;
//! - an app that `docs/ci-active-apps.toml` leaves out is listed as inactive and not run.
//!
//! It installs nothing (the binary is read from `node_modules/.bin`, never through `npx`) and starts no server (ER-45).
//!
//! **Report-only (ER-41).** [`BLOCKING`] is `false`: a finding is a `::warning::` and the exit is 0 (not measured and check broken keep their
//! own codes). It becomes `true` after the first green use on the real tree, recorded in [`BLOCKING_RECORD`]; the review date is
//! [`REVIEW_BY`]. Measured time: docs/benchmarks.md, "playwright-list row".

use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Whether a finding fails the command. Report-only until the first green use on the real tree is recorded in [`BLOCKING_RECORD`].
pub const BLOCKING: bool = false;

/// Where the first green use that makes the row blocking is recorded: empty while it is report-only (set [`BLOCKING`] and this to the run
/// id and date together; ER-41).
pub const BLOCKING_RECORD: &str = "";

/// The row's review date (ER-41): three months after it starts reporting (2026-12-02). A row that caught nothing real by then is deleted;
/// one that did is made blocking.
pub const REVIEW_BY: &str = "2027-03-02";

/// The name of a Playwright configuration file: one per project.
pub const CONFIG_NAME: &str = "playwright.config.ts";

/// The shared end-to-end package every project's configuration imports: a change there can break every project.
const SHARED_E2E: &str = "ui/projects/paddock-e2e/";

/// Its own self-test project, which only its own folder reaches.
const SELFTEST: &str = "ui/projects/paddock-e2e/selftest/";

/// The preconditions of an app project: its configuration's build guard throws at load unless `ui/dist` is built from the current sources.
const UI_DIST_MARKER: &str = "ui/dist/paddock-ui/package.json";

/// Arguments of `dev ci playwright-list`.
#[derive(Args, Debug)]
pub struct PlaywrightListArgs {
    /// The repository root (default: this checkout's root).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Fail on a finding whatever [`BLOCKING`] says (the positive control and a local strict run).
    #[arg(long)]
    pub strict: bool,
    /// The apps `docs/ci-active-apps.toml` leaves out: their projects are listed as inactive and not run.
    #[arg(long, value_delimiter = ',')]
    pub inactive: Vec<String>,
    /// The changed files (repository-relative); only the ones [`is_candidate`] accepts are used.
    #[arg(long = "files", num_args = 1.., required = true)]
    pub files: Vec<String>,
}

/// Whether a changed file can affect a Playwright project: a configuration, a spec, anything in an `e2e` folder or the shared end-to-end
/// package. The planner uses it to skip the row when nothing like that changed; [`owners`] then finds the projects.
pub fn is_candidate(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with(SHARED_E2E)
        || name == CONFIG_NAME
        || name.ends_with(".spec.ts")
        || name.ends_with(".e2e.ts")
        || path.split('/').any(|c| c == "e2e")
}

/// The app a repository path belongs to (`apps/<app>/...`), `None` for the foundation (`ui`, `crates`, ...).
pub fn app_of(path: &str) -> Option<&str> {
    path.strip_prefix("apps/")
        .and_then(|r| r.split('/').next())
        .filter(|a| !a.is_empty())
}

/// The folder of a configuration path (`apps/dyno/app/playwright.config.ts` -> `apps/dyno/app`; empty for the root).
fn dir_of(config: &str) -> &str {
    config.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The projects (configuration paths of `configs`) a changed file belongs to: every project for the shared package (outside its self-test),
/// else the project whose folder is the file's nearest enclosing one.
pub fn owners<'a>(configs: &'a [String], file: &str) -> Vec<&'a str> {
    if file.starts_with(SHARED_E2E) && !file.starts_with(SELFTEST) {
        return configs.iter().map(String::as_str).collect();
    }
    configs
        .iter()
        .map(String::as_str)
        .filter(|c| {
            let d = dir_of(c);
            d.is_empty() || file.starts_with(&format!("{d}/"))
        })
        .max_by_key(|c| dir_of(c).len())
        .into_iter()
        .collect()
}

/// What `playwright test --list` showed for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every spec loaded: how many tests in how many files.
    Listed {
        /// Tests listed.
        tests: usize,
        /// Spec files that hold them.
        files: usize,
    },
    /// The specs or the configuration did not load: one line each (location and message).
    Findings(Vec<String>),
    /// Nothing was listed or the output cannot be read: the check proves nothing (ER-33).
    Broken(String),
    /// The project could not be looked at (a stale `ui/dist`), with the reason.
    NotMeasured(String),
}

/// Reads the JSON reporter's output (`stdout`) and the error text (`stderr`) of one `playwright test --list` run.
pub fn judge(stdout: &str, stderr: &str) -> Verdict {
    let text = format!("{stdout}\n{stderr}");
    let parsed: Result<Value, _> = serde_json::from_str(stdout);
    let Ok(report) = parsed else {
        // No report: the configuration itself did not load. The build guard of the app configs says so in words; anything else is the
        // change's own failure (a config that throws), with the end of what Playwright printed.
        if text.contains("rebuild ui") {
            return Verdict::NotMeasured(
                "ui/dist is missing or older than the ui sources (the configuration's build guard refused it)".into(),
            );
        }
        let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).take(3).collect();
        return if tail.is_empty() {
            Verdict::Broken("playwright printed no report and no error".into())
        } else {
            Verdict::Findings(vec![format!("the configuration does not load: {}", tail.join(" | "))])
        };
    };
    let errors: Vec<String> = report
        .get("errors")
        .and_then(Value::as_array)
        .map(|errs| {
            errs.iter()
                .map(|e| {
                    let message = e.get("message").and_then(Value::as_str).unwrap_or("(no message)");
                    let first = message.lines().next().unwrap_or(message);
                    match e.get("location") {
                        Some(l) => format!(
                            "{}:{}: {first}",
                            l.get("file").and_then(Value::as_str).map_or_else(String::new, short_path),
                            l.get("line").and_then(Value::as_u64).unwrap_or(0)
                        ),
                        None => first.to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if !errors.is_empty() {
        return Verdict::Findings(errors);
    }
    let mut tests = 0;
    let mut files = BTreeSet::new();
    for suite in report.get("suites").and_then(Value::as_array).into_iter().flatten() {
        count(suite, &mut tests, &mut files);
    }
    if tests == 0 {
        return Verdict::Broken("0 tests listed: the configuration selects no spec, or the output has no suites".into());
    }
    Verdict::Listed { tests, files: files.len() }
}

/// Adds the specs of a suite and its child suites.
fn count(suite: &Value, tests: &mut usize, files: &mut BTreeSet<String>) {
    for spec in suite.get("specs").and_then(Value::as_array).into_iter().flatten() {
        *tests += spec.get("tests").and_then(Value::as_array).map_or(1, |t| t.len().max(1));
        if let Some(f) = spec.get("file").and_then(Value::as_str) {
            files.insert(f.to_string());
        }
    }
    for child in suite.get("suites").and_then(Value::as_array).into_iter().flatten() {
        count(child, tests, files);
    }
}

/// A path as a reader needs it: the part from the first `apps/` or `ui/` folder on (the report's paths are absolute).
fn short_path(path: &str) -> String {
    for marker in ["/apps/", "/ui/"] {
        if let Some(at) = path.find(marker) {
            return path[at + 1..].to_string();
        }
    }
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// The projects to list for `files`, without the ones an inactive app owns, and the inactive apps that were left out.
pub fn plan(configs: &[String], files: &[String], inactive: &[String]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut run = BTreeSet::new();
    let mut left_out = BTreeSet::new();
    for file in files.iter().filter(|f| is_candidate(f)) {
        for config in owners(configs, file) {
            match app_of(config).filter(|a| inactive.iter().any(|i| i == a)) {
                Some(app) => {
                    left_out.insert(app.to_string());
                }
                None => {
                    run.insert(config.to_string());
                }
            }
        }
    }
    (run, left_out)
}

fn not_measured(reason: impl std::fmt::Display, next: &str) -> CliError {
    CliError::new(
        Exit::NotMeasured,
        format!("::error::playwright-list NOT MEASURED: {reason}. Next step: {next}."),
    )
}

/// The longest one `playwright test --list` may take: a hang detector (ER-12), not a speed limit. Measured 0.4 to 1.5 s per project
/// (docs/benchmarks.md, "The playwright-list row in the push gate"), so 120 s is a wide margin on a loaded machine.
const LIST_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs `playwright test --list --reporter=json` in `dir` through paddock-proc (bounded, no console window on Windows, killed with its parent)
/// and judges what it printed. A run that was ended, whose output was cut at the cap or that cannot start is `check broken` (ER-33), never a
/// pass.
pub fn list_in(bin: &Path, dir: &Path) -> Result<Verdict, CliError> {
    let mut cmd = paddock_proc::command(bin);
    cmd.current_dir(dir)
        .args(["test", "--list", "--reporter=json", "--config", CONFIG_NAME]);
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(LIST_LIMIT).max_output(1 << 26)).map_err(|e| {
        CliError::new(
            Exit::CheckBroken,
            format!("::error::playwright-list CHECK BROKEN: cannot run {}: {e}", bin.display()),
        )
    })?;
    if !matches!(out.outcome, paddock_proc::Outcome::Exited(_)) {
        return Ok(Verdict::Broken(format!(
            "playwright did not end by itself ({:?}) within {} s",
            out.outcome,
            LIST_LIMIT.as_secs()
        )));
    }
    if out.truncated {
        return Ok(Verdict::Broken(
            "playwright's report is over the 64 MiB cap, so it cannot be read whole".into(),
        ));
    }
    Ok(judge(&out.stdout_text(), &out.stderr_text()))
}

/// One project's run: the verdict, and the seconds it took.
fn list_project(root: &Path, config: &str) -> Result<(Verdict, f64), CliError> {
    let bin = root.join(if cfg!(windows) {
        "node_modules/.bin/playwright.cmd"
    } else {
        "node_modules/.bin/playwright"
    });
    if !bin.is_file() {
        return Err(not_measured(
            "node_modules/.bin/playwright is missing (this row never installs anything)",
            "run `./dev deps install` (a clone of the shared cache) and push again; this is not a finding in your change",
        ));
    }
    if app_of(config).is_some() && !root.join(UI_DIST_MARKER).is_file() {
        return Err(not_measured(
            format!("{UI_DIST_MARKER} is missing: the app configurations refuse to load without a built ui"),
            "run `./dev deps ui` (or `npm run build -w ui`) and push again; this is not a finding in your change",
        ));
    }
    let started = std::time::Instant::now();
    let verdict = list_in(&bin, &root.join(dir_of(config)))?;
    let seconds = started.elapsed().as_secs_f64();
    Ok((verdict, seconds))
}

/// `dev ci playwright-list`.
pub fn command(a: &PlaywrightListArgs) -> Result<Report, CliError> {
    let root = match &a.root {
        Some(r) => r.clone(),
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("current folder: {e}")))?;
            crate::worktree::git::git_at(&cwd)
                .text(&["rev-parse", "--show-toplevel"])
                .map(|t| PathBuf::from(t.trim()))
                .map_err(|e| CliError::failure(format!("playwright-list: {e}")))?
        }
    };
    let tracked = crate::worktree::git::git_at(&root)
        .text(&["ls-files", "--", &format!("*{CONFIG_NAME}")])
        .map_err(|e| {
            not_measured(
                format!("the tracked configurations cannot be listed: {e}"),
                "run it in a full checkout (`./dev worktree add` makes one)",
            )
        })?;
    let configs: Vec<String> = tracked
        .lines()
        .filter(|l| l.rsplit('/').next() == Some(CONFIG_NAME))
        .map(str::to_string)
        .collect();
    let (run, left_out) = plan(&configs, &a.files, &a.inactive);
    let mut text = String::new();
    let mut data = Vec::new();
    let (mut findings, mut broken, mut not_run) = (0usize, 0usize, 0usize);
    let blocking = BLOCKING || a.strict;
    let level = if blocking { "error" } else { "warning" };
    for app in &left_out {
        text.push_str(&format!(
            "playwright-list: {app} is inactive ({}): its projects are not listed\n",
            crate::active_apps::FILE
        ));
    }
    for config in &run {
        match list_project(&root, config) {
            Err(e) => return Err(e),
            Ok((Verdict::Listed { tests, files }, s)) => {
                text.push_str(&format!(
                    "playwright-list: {config}: {tests} tests in {files} files load ({s:.1} s)\n"
                ));
                data.push(json!({"project": config, "verdict": "listed", "tests": tests, "files": files, "seconds": s}));
            }
            Ok((Verdict::Findings(lines), s)) => {
                findings += lines.len();
                for l in &lines {
                    text.push_str(&format!(
                        "::{level}::playwright-list: {config}: {l} Next step: fix the spec or the configuration so `npx playwright test --list` in {} loads every file ({s:.1} s).\n",
                        dir_of(config)
                    ));
                }
                data.push(json!({"project": config, "verdict": "findings", "findings": lines}));
            }
            Ok((Verdict::Broken(why), _)) => {
                broken += 1;
                text.push_str(&format!("::error::playwright-list CHECK BROKEN: {config}: {why}. Next step: run `npx playwright test --list` in {} and read what it prints.\n", dir_of(config)));
                data.push(json!({"project": config, "verdict": "check broken", "reason": why}));
            }
            Ok((Verdict::NotMeasured(why), _)) => {
                not_run += 1;
                text.push_str(&format!(
                    "::error::playwright-list NOT MEASURED: {config}: {why}. Next step: run `./dev deps ui` and push again; this is not a finding in your change.\n"
                ));
                data.push(json!({"project": config, "verdict": "not measured", "reason": why}));
            }
        }
    }
    if run.is_empty() && left_out.is_empty() {
        text.push_str("playwright-list: no project owns a changed file\n");
    }
    if findings > 0 && !blocking {
        text.push_str(&format!(
            "playwright-list: report-only until its first green use is recorded (review by {REVIEW_BY}); {findings} finding(s)\n"
        ));
    }
    let report = Report::new(
        json!({"projects": data, "inactive": left_out, "blocking": blocking, "review_by": REVIEW_BY}),
        text,
    );
    // The codes that say "this proves nothing" are never softened by report-only (ER-33): broken beats not measured beats a finding.
    Ok(if broken > 0 {
        report.with_exit(Exit::CheckBroken)
    } else if not_run > 0 {
        report.with_exit(Exit::NotMeasured)
    } else if findings > 0 && blocking {
        report.with_exit(Exit::Findings)
    } else {
        report
    })
}

#[cfg(test)]
mod tests;
