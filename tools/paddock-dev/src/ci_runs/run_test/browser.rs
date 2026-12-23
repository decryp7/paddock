//! `ci run-test --app <app> --spec <file:line> --project <browser>`: one browser test of an app, N times, on the Linux runner.
//!
//! [`crate::ci_runs::run_test`] dispatches and reads it as it does a Cargo test. In the job, `ci browser-repeat` ([`run`]) checks the inputs
//! again and runs the app's own end-to-end commands from its `paddock.ci.json` (the builds, the folder, the port: [`commands`]) with the
//! Playwright line's selection replaced by the one test, `--repeat-each`, no retry and one worker. A first `--list` pass starts the project's
//! browser and checks that the selection holds a test, so neither a missing browser nor an empty selection looks like a result. The kit's
//! repeat reporter ([`REPORTER`]) prints each repeat and the count, and fails a run with fewer repeats than asked.
//!
//! No input is ever part of a command's text: the lines name variables, and the values travel in the environment.

use super::{ReadAtRef, WORKFLOW};
use crate::ci_run::{self, contract};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[cfg(test)]
mod tests;

/// The most repeats one run takes: a bound on a typed number (each failed repeat keeps a trace of about 2 MB). 200 clean repeats show a
/// failure rate below 1.5% with 95% confidence.
pub const MAX_REPEATS: u32 = 200;

/// The kit's reporter that prints each repeat's result; `resultsReporters()` adds it when [`REPEATS_ENV`] is set.
pub const REPORTER: &str = "ui/projects/paddock-e2e/src/repeat-reporter.ts";

/// The variable of the asked repeats, which switches [`REPORTER`] on.
pub const REPEATS_ENV: &str = "PW_REPEATS";
const SPEC_ENV: &str = "PW_REPEAT_SPEC";
const PROJECT_ENV: &str = "PW_REPEAT_PROJECT";
const OUTPUT_ENV: &str = "PW_REPEAT_OUTPUT";

/// The command every end-to-end line of a contract runs its tests with.
const PLAYWRIGHT: &str = "npx playwright test";

/// The most seconds one command may run: 200 repeats of a test that uses its whole 60 s limit, with room for the restarts; below the job's 300
/// minutes.
const LINE_MAX_SECS: u64 = 14_400;

/// A checked browser test.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserTest {
    /// The app: its folder under `apps/`.
    pub app: String,
    /// The spec file, relative to the Playwright config's folder, and its line: `e2e/flows.spec.ts:743`.
    pub spec: String,
    /// The Playwright project.
    pub project: String,
}

impl BrowserTest {
    /// The folder of the app's Playwright config, from the repository root.
    pub fn folder(&self) -> String {
        format!("apps/{}/app", self.app)
    }

    /// The spec file and the line.
    fn file_and_line(&self) -> (&str, usize) {
        let (file, line) = self.spec.rsplit_once(':').unwrap_or((&self.spec, ""));
        (file, line.parse().unwrap_or(0))
    }
}

/// A name of letters, digits, `.`, `_` and `-` that starts with none of `.` and `-` (never a path step or a flag).
fn plain_name(n: &str) -> bool {
    !n.is_empty() && !n.starts_with(['.', '-']) && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// The checked browser test, or why it is refused. The workflow's "Check the inputs" step holds the same rules.
pub fn parse(app: &str, spec: &str, project: &str) -> Result<BrowserTest, String> {
    if !plain_name(app) {
        return Err(format!("--app {app:?} is not an app's folder name under apps/ (like dyno)"));
    }
    let t = BrowserTest {
        app: app.into(),
        spec: spec.into(),
        project: project.into(),
    };
    let (file, line) = t.file_and_line();
    let script = [".ts", ".js", ".mjs"].iter().any(|e| file.ends_with(e));
    if line == 0 || line > 1_000_000 || spec != format!("{file}:{line}") || !script || !file.split('/').all(plain_name) {
        return Err(format!(
            "--spec {spec:?} is not a test file and its line, relative to apps/{app}/app (like e2e/flows.spec.ts:743)"
        ));
    }
    if !plain_name(project) {
        return Err(format!(
            "--project {project:?} is not a Playwright project name (like webkit or chromium)"
        ));
    }
    Ok(t)
}

/// Whether the ref's tree has what the run needs: the app's Playwright config, [`REPORTER`] and the spec with that line.
pub fn check_tree(read: ReadAtRef<'_>, t: &BrowserTest, git_ref: &str) -> Result<(), String> {
    let config = format!("{}/playwright.config.ts", t.folder());
    if read(&config)?.is_none() {
        return Err(format!(
            "{config} is not on {git_ref}: --app names no app with Playwright tests of its own"
        ));
    }
    if read(REPORTER)?.is_none() {
        return Err(format!(
            "{REPORTER} is not on {git_ref}: merge the branch that has it (or origin/main once it landed) and push, or the repeats are not counted"
        ));
    }
    let (file, line) = t.file_and_line();
    let path = format!("{}/{file}", t.folder());
    let text = read(&path)?.ok_or_else(|| format!("{path} is not on {git_ref}: --spec is relative to {}", t.folder()))?;
    let lines = text.lines().count();
    if lines < line {
        return Err(format!(
            "{path} on {git_ref} has {lines} lines, not {line}: name the line of the `test(` call"
        ));
    }
    Ok(())
}

/// The phase of `contract` whose Playwright line fits `project`: the one that names it, else one that names no project, else the first one
/// (its builds, folder and port serve every project of the config).
fn phase_for<'a>(contract: &'a Value, project: &str) -> Option<&'a str> {
    let own = |line: &str| {
        line.split_whitespace()
            .find_map(|w| w.strip_prefix("--project="))
            .map(str::to_string)
    };
    let found: Vec<(&str, Option<String>)> = contract::phases(contract)
        .into_iter()
        .filter_map(|p| {
            let lines = contract[p].as_array()?;
            let line = lines.iter().filter_map(Value::as_str).find(|l| l.contains(PLAYWRIGHT))?;
            Some((p, own(line)))
        })
        .collect();
    let pick = |want: &dyn Fn(&Option<String>) -> bool| found.iter().find(|(_, o)| want(o)).map(|(p, _)| *p);
    pick(&|o| o.as_deref() == Some(project))
        .or_else(|| pick(&Option::is_none))
        .or_else(|| pick(&|_| true))
}

/// The commands of the repeat run: the app's end-to-end phase up to its Playwright line, then that line's start (its port and switches) with
/// the one test selected, first listed and then run. An app whose contract has no such phase gets the builds every app's specs need and
/// the ports of its own config.
pub fn commands(contract: &Value, t: &BrowserTest) -> Result<Vec<String>, String> {
    let (mut lines, start) = match phase_for(contract, &t.project) {
        Some(phase) => {
            let all = contract::phase_lines(contract, &t.app, phase)?;
            let at = all
                .iter()
                .position(|l| l.contains(PLAYWRIGHT))
                .ok_or("the phase lost its Playwright line")?;
            let end = all[at].find(PLAYWRIGHT).map_or(0, |i| i + PLAYWRIGHT.len());
            (all[..at].to_vec(), all[at][..end].to_string())
        }
        None => (
            vec![
                "npm run build -w ui".into(),
                "npm run build:e2e -w ui".into(),
                format!("cd {}", t.folder()),
            ],
            PLAYWRIGHT.to_string(),
        ),
    };
    let select = format!("{start} \"${SPEC_ENV}\" --project=\"${PROJECT_ENV}\"");
    lines.push(format!("{select} --list"));
    lines.push(format!(
        "{select} --repeat-each=\"${REPEATS_ENV}\" --retries=0 --workers=1 --output=\"${OUTPUT_ENV}\""
    ));
    Ok(lines)
}

/// The command line of `ci browser-repeat`, which the workflow runs.
#[derive(Debug, Clone, clap::Args)]
pub struct BrowserRepeatArgs {
    /// The app: its folder under `apps/`.
    #[arg(long)]
    pub app: String,
    /// The spec file, relative to the app's Playwright config, and its line.
    #[arg(long, value_name = "FILE:LINE")]
    pub spec: String,
    /// The Playwright project.
    #[arg(long)]
    pub project: String,
    /// How many times the test runs, 1 to 200.
    #[arg(long)]
    pub repeats: u32,
    /// The folder of the failed repeats' traces and page snapshots.
    #[arg(long)]
    pub output: PathBuf,
    /// Print the commands and run nothing.
    #[arg(long)]
    pub list: bool,
    /// The repository root (default: the folder with a `.git` above the current one).
    #[arg(long)]
    pub root: Option<PathBuf>,
}

/// The variables the commands read, by name.
type Variables = Vec<(&'static str, String)>;

/// Checks the inputs against the checkout and gives the commands and the variables they read.
fn prepare(a: &BrowserRepeatArgs, root: &Path) -> Result<(Vec<String>, Variables), String> {
    let t = parse(&a.app, &a.spec, &a.project)?;
    if a.repeats == 0 || a.repeats > MAX_REPEATS {
        return Err(format!("--repeats {} is out of range: use 1 to {MAX_REPEATS}", a.repeats));
    }
    let read = |p: &str| match std::fs::read_to_string(root.join(p)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{p} could not be read: {e}")),
    };
    check_tree(&read, &t, "this checkout")?;
    let lines = commands(&contract::load(root, &t.app)?, &t)?;
    let path = |p: PathBuf| {
        p.to_str()
            .map(str::to_string)
            .ok_or_else(|| format!("{} is not UTF-8", p.display()))
    };
    // Playwright reads the selection as a pattern over whole paths, so the spec's whole path names that file and no other.
    let spec = path(root.join(t.folder()))? + "/" + &t.spec;
    let env = vec![
        (SPEC_ENV, spec),
        (PROJECT_ENV, t.project),
        (REPEATS_ENV, a.repeats.to_string()),
        (OUTPUT_ENV, path(a.output.clone())?),
        // One shard of one: the contract's shard lines derive their port from its index.
        ("E2E_SHARD", "1/1".into()),
        ("E2E_INDEX", "1".into()),
    ];
    Ok((lines, env))
}

/// `ci browser-repeat`: the commands, through the executor of `ci run`.
pub fn run(a: &BrowserRepeatArgs, out: &mut dyn Write) -> i32 {
    let root = a
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| ci_run::find_root(&d)));
    let ready = root
        .ok_or_else(|| "no repository root (a folder with .git) above the current folder".to_string())
        .and_then(|root| {
            let (lines, vars) = prepare(a, &root)?;
            Ok((root, ci_run::expand(&lines)?, vars))
        });
    let (root, lines, vars) = match ready {
        Ok(r) => r,
        Err(why) => {
            let _ = writeln!(
                out,
                "::error::ci browser-repeat: {why}. Next: correct the inputs of {WORKFLOW} (`./dev ci run-test --help`)"
            );
            return 1;
        }
    };
    let mut env: HashMap<String, String> = ci_run::job_env(&crate::process_env::vars().collect());
    env.extend(vars.into_iter().map(|(k, v)| (k.to_string(), v)));
    let args = ci_run::RunArgs {
        project: a.app.clone(),
        phase: "browser-repeat".into(),
        keep_going: false,
        kind: paddock_throttle::programs::Work::Other,
        list: a.list,
        max_secs: LINE_MAX_SECS,
        heavy: false,
        root: Some(root.clone()),
    };
    if a.list {
        ci_run::print_lines(&lines, out);
        return 0;
    }
    let stop = Arc::new(AtomicBool::new(false));
    crate::stop_signals::stop_on_signals(&stop);
    let recorder = super::super::step::records(&|name| env.get(name).cloned(), &root);
    let job = ci_run::Job {
        root: &root,
        env: &env,
        stop: &stop,
        recorder: recorder.as_deref(),
    };
    ci_run::execute(&args, &job, &lines, &[], out)
}
