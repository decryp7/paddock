//! The adapters from each runner's native report to the results lines of [`super::results`] (user decision 398): nextest's JUnit XML,
//! Playwright's JSON report and vitest's JSON report. `./dev ci test-results write` runs them as the `job-record` action's step, so the
//! job uploads one `results.jsonl` ([`super::results::RESULTS_FILE`]) and the readers never see a native format. Each report is read
//! through a parser (roxmltree, serde_json), never a text match (ER-42). A report that cannot be read whole becomes a `problem` line
//! with its tool's `end` line, so the readers say not measured (ER-33); a tool with no report writes no lines (its log is the fallback).

use super::results::{Line, Outcome, RESULTS_FILE, Tool, artifact_name, write_lines};
use clap::{Args, Subcommand};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The lines of one tool's native report: its `test` lines, a `problem` line when the report is not whole, and the closing `end` line.
pub fn adapt(tool: Tool, text: &str) -> Vec<Line> {
    let mut problems = Vec::new();
    let mut tests = match tool {
        Tool::Nextest => junit(text, &mut problems),
        Tool::Playwright => playwright(text, &mut problems),
        Tool::Vitest => vitest(text, &mut problems),
    }
    .unwrap_or_else(|why| {
        problems.push(format!("the report cannot be read: {why}"));
        Vec::new()
    });
    tests.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    let mut lines: Vec<Line> = tests.into_iter().map(|(id, outcome)| Line::Test { tool, id, outcome }).collect();
    let n = lines.len();
    lines.extend(problems.into_iter().map(|why| Line::Problem { tool, why }));
    lines.push(Line::End { tool, tests: n });
    lines
}

type Tests = Vec<(String, Outcome)>;

/// nextest's JUnit: a `testcase` with a `failure` or `error` of its own is failed; one whose only problems are `flakyFailure` or
/// `flakyError` entries, or a `failure` of type `flaky failure` (`flaky-result = "fail"`), is flaky; a `skipped` child is skipped.
/// Names are `<classname> <name>`, the binary id and test name nextest's log prints, so a test has one name in log and results.
fn junit(text: &str, problems: &mut Vec<String>) -> Result<Tests, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if !matches!(root.tag_name().name(), "testsuites" | "testsuite") {
        return Err(format!("the root element is <{}>, not <testsuites>", root.tag_name().name()));
    }
    let mut out = Vec::new();
    for tc in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
        let id = format!("{} {}", tc.attribute("classname").unwrap_or(""), tc.attribute("name").unwrap_or(""));
        let kids = |names: &[&str]| {
            tc.children()
                .filter(|c| c.is_element() && names.contains(&c.tag_name().name()))
                .collect::<Vec<_>>()
        };
        let hard = kids(&["failure", "error"]);
        let outcome = if hard.iter().any(|n| n.attribute("type") != Some("flaky failure")) {
            Outcome::Failed
        } else if !hard.is_empty() || !kids(&["flakyFailure", "flakyError"]).is_empty() {
            Outcome::Flaky
        } else if !kids(&["skipped"]).is_empty() {
            Outcome::Skipped
        } else {
            Outcome::Passed
        };
        out.push((id, outcome));
    }
    if root.tag_name().name() == "testsuites"
        && let Some(n) = root.attribute("tests").and_then(|t| t.parse::<usize>().ok())
        && n != out.len()
    {
        problems.push(format!("the file counts {n} tests but holds {} test cases", out.len()));
    }
    Ok(out)
}

/// Playwright's JSON report: a test with status `unexpected` failed, `flaky` passed on a retry, `skipped` did not run. A result
/// `interrupted`, an error outside the tests (`errors`) or stats that differ from the suites is a problem.
fn playwright(text: &str, problems: &mut Vec<String>) -> Result<Tests, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let suites = v["suites"].as_array().ok_or("the report has no `suites`")?;
    if let Some(e) = v["errors"].as_array().filter(|e| !e.is_empty()) {
        problems.push(format!("Playwright reports {} error(s) outside its tests", e.len()));
    }
    let mut out = Vec::new();
    for s in suites {
        walk(s, &mut Vec::new(), &mut out, problems);
    }
    for (key, outcome) in [("unexpected", Outcome::Failed), ("flaky", Outcome::Flaky)] {
        let counted = out.iter().filter(|(_, o)| *o == outcome).count();
        if let Some(n) = v["stats"][key].as_u64()
            && n as usize != counted
        {
            problems.push(format!("its stats count {n} {key} tests but the suites hold {counted}"));
        }
    }
    Ok(out)
}

fn walk(suite: &Value, titles: &mut Vec<String>, out: &mut Tests, problems: &mut Vec<String>) {
    let title = suite["title"].as_str().unwrap_or("");
    // A file's own suite is titled with the file; the name carries the file once, from the spec.
    let pushed = !title.is_empty() && suite["file"].as_str() != Some(title);
    if pushed {
        titles.push(title.to_string());
    }
    for spec in suite["specs"].as_array().into_iter().flatten() {
        for t in spec["tests"].as_array().into_iter().flatten() {
            if t["results"].as_array().into_iter().flatten().any(|r| r["status"] == "interrupted") {
                problems.push("Playwright was interrupted".to_string());
            }
            let outcome = match t["status"].as_str().unwrap_or("") {
                "unexpected" => Outcome::Failed,
                "flaky" => Outcome::Flaky,
                "skipped" => Outcome::Skipped,
                _ => Outcome::Passed,
            };
            let project = t["projectName"].as_str().filter(|p| !p.is_empty()).map(|p| format!("[{p}] › "));
            let mut name = format!(
                "{}{}:{}:{}",
                project.unwrap_or_default(),
                spec["file"].as_str().unwrap_or(""),
                spec["line"].as_u64().unwrap_or(0),
                spec["column"].as_u64().unwrap_or(0)
            );
            for part in titles.iter().map(String::as_str).chain([spec["title"].as_str().unwrap_or("")]) {
                name.push_str(" › ");
                name.push_str(part);
            }
            out.push((name, outcome));
        }
    }
    for s in suite["suites"].as_array().into_iter().flatten() {
        walk(s, titles, out, problems);
    }
    if pushed {
        titles.pop();
    }
}

/// vitest's JSON report (the jest shape): each `testResults` entry is a spec file, failed when its status is `failed`.
fn vitest(text: &str, problems: &mut Vec<String>) -> Result<Tests, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let files = v["testResults"].as_array().ok_or("the report has no `testResults`")?;
    let out: Tests = files
        .iter()
        .map(|r| {
            let name = r["name"].as_str().unwrap_or("(unnamed file)").to_string();
            (
                name,
                if r["status"] == "failed" {
                    Outcome::Failed
                } else {
                    Outcome::Passed
                },
            )
        })
        .collect();
    if v["success"] == false && !out.iter().any(|(_, o)| *o == Outcome::Failed) {
        problems.push("the report says the run failed but names no failed file".into());
    }
    Ok(out)
}

/// Arguments of `dev ci test-results`.
#[derive(Args, Debug)]
pub struct TestResultsArgs {
    /// The command to run.
    #[command(subcommand)]
    pub command: TestResultsCommand,
}

/// The commands of `dev ci test-results`.
#[derive(Subcommand, Debug)]
pub enum TestResultsCommand {
    /// Turn the native reports of this job's test tools into the one `results.jsonl` the readers read (the `job-record` action runs it).
    Write(Box<WriteArgs>),
    /// Keep the nextest report of the run that just ended as `junit-<label>.xml` beside it, before the next run of the same profile writes
    /// over `junit.xml` (run 10803: a job's five runs left only the last one's report).
    Keep(KeepArgs),
    /// Copy this job's one fresh `junit.xml` to a file (the `run-test` workflow's artifact), wherever nextest wrote it: the build folder's
    /// `nextest/ci` or a `target/nextest/ci` of the checkout (run 11391: on Windows the dev tool's report lay in its own `target`).
    Collect(CollectArgs),
}

/// Arguments of `dev ci test-results collect`.
#[derive(Args, Debug)]
pub struct CollectArgs {
    /// The checkout (or the workspace folder) to search, as `write --discover` does.
    #[arg(long)]
    pub discover: PathBuf,
    /// The job's build folder (`$PADDOCK_BUILD_FOLDER`), whose `nextest/ci` is searched as well.
    #[arg(long)]
    pub build_folder: Option<PathBuf>,
    /// The file the report is copied to.
    #[arg(long)]
    pub to: PathBuf,
    /// The tests step ran, so a report must exist: finding none is a `::warning::` (the artifact lacks its counts), not a notice.
    #[arg(long)]
    pub expect_report: bool,
    /// The file (`$PADDOCK_NOT_MEASURED_FILE` of the tests step) in which a test that could not look says so: a record in it, or a file that is
    /// gone or unreadable, ends with exit 6 (not measured), so the job is not green.
    #[arg(long)]
    pub not_measured: Option<PathBuf>,
}

/// `dev ci test-results collect`, the runner's temp folder from `$RUNNER_TEMP`.
pub fn collect(a: &CollectArgs) -> Result<Report, CliError> {
    let report = collect_with(a, std::env::var_os("RUNNER_TEMP").map(PathBuf::from).as_deref())?;
    Ok(match &a.not_measured {
        Some(file) => with_not_measured(report, file),
        None => report,
    })
}

/// `report` with what the tests could not look at (`paddock_env::not_measured`, the one reader). nextest counts such a test as passed; here it
/// makes the run not measured. The tests step makes the file before the tests start, so a missing one is no "nothing was recorded" (ER-33).
fn with_not_measured(mut report: Report, file: &std::path::Path) -> Report {
    let (why, next) = match file.try_exists().and_then(|there| {
        if there {
            paddock_env::not_measured::read(file).map(Some)
        } else {
            Ok(None)
        }
    }) {
        Ok(Some(read)) if read.is_clean() => {
            report.text.push_str("test-results: no test said that it could not look\n");
            return report;
        }
        Ok(Some(read)) => {
            // Each test once: a repeated test says the same in every iteration.
            for r in super::run_test::one_each(&read) {
                report.text.push_str(&format!(
                    "test-results: {} {}: {} (next: {})\n",
                    r.package, r.test, r.reason, r.next
                ));
            }
            let next = if read.records.is_empty() {
                "run the tests again; a test was ended while it wrote its line"
            } else {
                "give the test what its reason above names, or run it where that exists"
            };
            (read.summary(), next)
        }
        Ok(None) => (
            format!(
                "not measured: {} is gone, so which tests could not look is not known",
                file.display()
            ),
            "the tests step makes this file before the tests; read its log for what removed it, then run the tests again",
        ),
        Err(e) => (
            format!(
                "not measured: {} could not be read ({e}), so which tests could not look is not known",
                file.display()
            ),
            "make the file readable for the user of this job, then run the tests again",
        ),
    };
    report.text.push_str(&crate::log_text::error_line(&format!("{why}."), next));
    report.text.push('\n');
    report.with_exit(paddock_cli::Exit::NotMeasured)
}

/// [`collect`] with the runner's temp folder given (the job's start marker is below it). Only a `junit.xml` newer than the marker is this
/// job's (the build folder and the checkout are kept between jobs); no marker proves nothing, so none is taken. No report is a warning when the tests
/// ran (`--expect-report`) and a notice when they did not; two different fresh reports, or a folder that cannot be listed, are a warning and
/// none is copied, never a guess (ER-33).
pub fn collect_with(a: &CollectArgs, runner_temp: Option<&std::path::Path>) -> Result<Report, CliError> {
    // No runner temp folder, no marker, and no guess at one (a relative path would name whatever folder the step runs in): nothing is taken.
    let Some(runner_temp) = runner_temp else {
        return Ok(Report::new(
            json!({"collected": false}),
            "::warning::test-results: RUNNER_TEMP is not set, so nothing proves a report is this job's; none is collected\n".to_string(),
        ));
    };
    let marker = crate::ci_build_jobs::job_start_marker(runner_temp);
    let found = super::results_find::find_reports(&a.discover, a.build_folder.as_deref());
    let mut text = String::new();
    for p in &found.problems {
        text.push_str(&format!("::warning::test-results: {}\n", p.why));
    }
    let mut fresh = Vec::new();
    for f in found.nextest.iter().filter(|f| f.file_name().is_some_and(|n| n == "junit.xml")) {
        match stale(f, Some(&marker)) {
            None => fresh.push(f.clone()),
            Some(why) => text.push_str(&format!("test-results: {why}\n")),
        }
    }
    if !found.problems.is_empty() {
        // A folder that could not be listed may hold the report: what was found is not the whole answer (ER-33).
        text.push_str("::warning::test-results: a folder of the search could not be listed, so no report is collected\n");
        return Ok(Report::new(json!({"collected": false}), text));
    }
    match fresh.as_slice() {
        [one] => match std::fs::create_dir_all(a.to.parent().unwrap_or(std::path::Path::new("."))).and_then(|()| std::fs::copy(one, &a.to))
        {
            Ok(_) => text.push_str(&format!("test-results: collected {} as {}\n", one.display(), a.to.display())),
            Err(e) => text.push_str(&format!(
                "::warning::test-results: {} could not be copied to {} ({e})\n",
                one.display(),
                a.to.display()
            )),
        },
        [] => text.push_str(&format!(
            "{}test-results: no fresh nextest `ci` junit.xml under {} or the build folder{}\n",
            if a.expect_report { "::warning::" } else { "::notice::" },
            a.discover.display(),
            if a.expect_report {
                " although the tests ran: the artifact has no counts"
            } else {
                " (the tests did not run)"
            }
        )),
        many => {
            let names: Vec<String> = many.iter().map(|f| f.display().to_string()).collect();
            text.push_str(&format!(
                "::warning::test-results: {} fresh junit.xml files ({}); none is copied, so the artifact has no report\n",
                many.len(),
                names.join(", ")
            ));
        }
    }
    let collected = a.to.try_exists();
    let collected = collected.map_err(|e| CliError::failure(format!("whether {} was written is not known: {e}", a.to.display())))?;
    Ok(Report::new(json!({"collected": collected}), text))
}

/// Arguments of `dev ci test-results keep`.
#[derive(Args, Debug)]
pub struct KeepArgs {
    /// The name it is kept under: `junit-<label>.xml` (letters, digits, `.`, `_` and `-`).
    #[arg(long)]
    pub label: String,
    /// The nextest profile whose report is kept (`<build folder>/nextest/<profile>/junit.xml`).
    #[arg(long, default_value = "ci")]
    pub profile: String,
    /// The build folders to look in (default: `$PADDOCK_BUILD_FOLDER`, the build-folder action's, and `target` of the current folder).
    #[arg(long = "in")]
    pub dirs: Vec<PathBuf>,
}

/// `dev ci test-results keep`.
pub fn keep(a: &KeepArgs) -> Result<Report, CliError> {
    let mut dirs = a.dirs.clone();
    if dirs.is_empty() {
        dirs.extend(
            std::env::var_os(paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
        );
        dirs.push(PathBuf::from("target"));
    }
    keep_in(&dirs, &a.profile, &a.label)
}

/// [`keep`] over the folders given: each `<dir>/nextest/<profile>/junit.xml` is renamed to `junit-<label>.xml` in the same folder (a
/// rename keeps its time, so the writer's job-start check still holds). No report is a quiet line (the run wrote none); a rename that
/// fails is a `::warning::` that names the report the job's results will lack, never a failed step.
pub fn keep_in(dirs: &[PathBuf], profile: &str, label: &str) -> Result<Report, CliError> {
    let safe = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !safe(label) || !safe(profile) || label.starts_with('.') {
        return Err(CliError::usage(format!(
            "test-results keep: --label {label:?} and --profile {profile:?} must be letters, digits, `.`, `_` and `-`"
        )));
    }
    let mut kept = Vec::new();
    let mut lines = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for dir in dirs {
        let from = dir.join("nextest").join(profile).join("junit.xml");
        // One folder named twice (the build folder is `./target`) is kept once.
        let key = paddock_env::winpath::real(&from).unwrap_or_else(|_| from.clone());
        if !seen.insert(key) {
            continue;
        }
        let to = from.with_file_name(format!("junit-{label}.xml"));
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                lines.push_str(&format!("test-results: kept {} as {}\n", from.display(), to.display()));
                kept.push(to.display().to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => lines.push_str(&format!(
                "::warning::test-results: {} could not be kept as {} ({e}); the next nextest run writes over it, so this job's results lack that run's tests\n",
                from.display(),
                to.display()
            )),
        }
    }
    if lines.is_empty() {
        let names: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        lines = format!(
            "test-results: no nextest `{profile}` report to keep in {} (the run wrote none)\n",
            names.join(", ")
        );
    }
    Ok(Report::new(json!({"kept": kept}), lines))
}

/// Arguments of `dev ci test-results write`.
#[derive(Args, Debug)]
pub struct WriteArgs {
    /// nextest's JUnit XML files (every `junit.xml` of the job's runs); a missing file is skipped.
    #[arg(long)]
    pub nextest: Vec<PathBuf>,
    /// Playwright's JSON report files; a missing file is skipped.
    #[arg(long)]
    pub playwright: Vec<PathBuf>,
    /// vitest's JSON report files; a missing file is skipped.
    #[arg(long)]
    pub vitest: Vec<PathBuf>,
    /// The folder `results.jsonl` is written to.
    #[arg(long)]
    pub dir: PathBuf,
    /// The job's start marker (`$PADDOCK_JOB_TEMP/.job-start`, made by `job-tmpdir.sh setup`): a report not newer than it is an earlier job's
    /// (the build folder is kept between jobs) and is left out; a marker that does not exist proves nothing, so no report is read.
    #[arg(long)]
    pub newer_than: Option<PathBuf>,
    /// The same, with the marker at the path the job's first step makes ([`crate::ci_build_jobs::job_start_marker`] below `$RUNNER_TEMP`).
    #[arg(long)]
    pub since_job_start: bool,
    /// Also read every `playwright-*.json` of [`crate::ci_build_jobs::test_results_folder`] below `$RUNNER_TEMP` (the reporter's folder).
    #[arg(long)]
    pub runner_reports: bool,
    /// The checkout to search for the job's reports ([`super::results_find`]): nextest's `junit*.xml` of every `target/nextest/ci` and vitest's
    /// `vitest-*.json` of every `.angular/vitest-results`, none of it inside `node_modules` or `.git`. Added to the files named above.
    #[arg(long)]
    pub discover: Option<PathBuf>,
    /// With `--discover`: the job's build folder (`$PADDOCK_BUILD_FOLDER`), whose `nextest/ci` is searched as well.
    #[arg(long)]
    pub build_folder: Option<PathBuf>,
    /// The job's display name: with `--attempt`, the artifact's name is written to the step outputs as `name`.
    #[arg(long)]
    pub job_name: Option<String>,
    /// The run attempt.
    #[arg(long)]
    pub attempt: Option<u64>,
    /// The step outputs file (`$GITHUB_OUTPUT`): `path` (empty when no report existed) and `name` are appended.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

/// Why `file` is not this job's report, `None` when it is (or no marker was asked for): it is older than the job's start `marker`, or the
/// marker is missing, so nothing proves it fresh (ER-33).
fn stale(file: &std::path::Path, marker: Option<&std::path::Path>) -> Option<String> {
    let marker = marker?;
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified());
    let start = match modified(marker) {
        Ok(start) => start,
        Err(e) => {
            return Some(format!(
                "{} left out: no job start marker ({}: {e}), so nothing proves it is this job's",
                file.display(),
                marker.display()
            ));
        }
    };
    match there(modified(file)) {
        There::Yes(t) if t >= start => None,
        There::Yes(_) => Some(format!("{} left out: older than the job's start", file.display())),
        There::No => None, // the read below skips it
        There::NotKnown(e) => Some(format!("{} left out: whether it is this job's is not known: {e}", file.display())),
    }
}

/// `dev ci test-results write`. Several files of one tool (a job that runs the tool more than once) are one tool's lines with one
/// `end` line, so the count check still holds.
pub fn write(a: &WriteArgs) -> Result<Report, CliError> {
    write_with(a, std::env::var_os("RUNNER_TEMP").map(PathBuf::from).as_deref())
}

/// [`write`] with the runner's temp folder given (the marker of `--since-job-start` is below it).
pub fn write_with(a: &WriteArgs, runner_temp: Option<&std::path::Path>) -> Result<Report, CliError> {
    // The Playwright reports the job's reporter left in the runner's temp folder, in file-name order.
    let mut playwright = a.playwright.clone();
    if a.runner_reports
        && let Some(folder) = runner_temp.map(crate::ci_build_jobs::test_results_folder)
    {
        let listed = match there(crate::look::listing(&folder)) {
            There::Yes(entries) => entries,
            There::No => Vec::new(),
            There::NotKnown(e) => {
                crate::log_text::eline(&format!(
                    "::warning::test-results: the browser reports in {} are not in the results: {e}",
                    folder.display()
                ));
                Vec::new()
            }
        };
        let mut found: Vec<PathBuf> = listed
            .iter()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("playwright-") && n.ends_with(".json"))
            })
            .collect();
        found.sort();
        playwright.extend(found);
    }
    let marker = if a.since_job_start {
        // No runner temp folder is a marker that does not exist: nothing proves the reports.
        Some(crate::ci_build_jobs::job_start_marker(
            runner_temp.unwrap_or(std::path::Path::new("no-runner-temp")),
        ))
    } else {
        a.newer_than.clone()
    };
    let fail = |what: String| {
        CliError::failure(format!("test-results write: {what}"))
            .with_hint("The job's result is unaffected; the readers read the job's log for the tests of this job.")
    };
    let mut nextest = a.nextest.clone();
    let mut vitest = a.vitest.clone();
    // Seconds and folders of the search, and bytes and milliseconds of each file, are in the step's output (ER-27): a slow step names its cost.
    let mut timing = Vec::new();
    // A folder of the search that exists and could not be listed: its reports are unknown, so the tool's results carry a `problem` line.
    let mut search_problems: Vec<super::results_find::Problem> = Vec::new();
    if let Some(root) = &a.discover {
        let started = std::time::Instant::now();
        let found = super::results_find::find_reports(root, a.build_folder.as_deref());
        timing.push(format!(
            "test results: searched {} in {} ms ({} folder(s) read): {} nextest, {} vitest report(s)\n",
            root.display(),
            started.elapsed().as_millis(),
            found.folders,
            found.nextest.len(),
            found.vitest.len()
        ));
        let (have_n, have_v) = (nextest.clone(), vitest.clone());
        nextest.extend(found.nextest.into_iter().filter(|f| !have_n.contains(f)));
        vitest.extend(found.vitest.into_iter().filter(|f| !have_v.contains(f)));
        for p in found.problems {
            timing.push(format!("::warning::test-results: {}\n", p.why));
            search_problems.push(p);
        }
    }
    let mut lines = Vec::new();
    let mut seen = Vec::new();
    let mut left_out = Vec::new();
    for (tool, files) in [(Tool::Nextest, &nextest), (Tool::Playwright, &playwright), (Tool::Vitest, &vitest)] {
        let mut mine: Vec<Line> = Vec::new();
        let mut read_any = false;
        for f in files {
            if let Some(why) = stale(f, marker.as_deref()) {
                left_out.push(why);
                continue;
            }
            let read_at = std::time::Instant::now();
            let text = match std::fs::read_to_string(f) {
                Ok(text) => text,
                // A file that is not there is skipped (the documented case); one that is there and cannot be read is a problem, not a pass.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    let why = format!("{} exists but cannot be read ({e})", f.display());
                    timing.push(format!("::warning::test-results: {why}\n"));
                    mine.push(Line::Problem { tool, why });
                    read_any = true;
                    continue;
                }
            };
            let read_ms = read_at.elapsed().as_millis();
            read_any = true;
            seen.push(f.display().to_string());
            let parse_at = std::time::Instant::now();
            let adapted = adapt(tool, &text);
            timing.push(format!(
                "test results: {}: {} B, read {read_ms} ms, parsed {} ms, {} test(s)\n",
                f.display(),
                text.len(),
                parse_at.elapsed().as_millis(),
                adapted.iter().filter(|l| matches!(l, Line::Test { .. })).count()
            ));
            mine.extend(adapted.into_iter().filter(|l| !matches!(l, Line::End { .. })));
        }
        // The folders that could not be listed: those of this tool's places always, and an ordinary folder (any tool's reports may lie below
        // it) only for a tool that has a report in this job: its results are then not whole. A job that ran no such tool reads as "no tests",
        // not as broken (the warning above names the folder either way).
        if tool != Tool::Playwright {
            let had_report = read_any;
            for p in search_problems.iter().filter(|p| p.tool.is_none_or(|t| t == tool)) {
                if p.tool.is_none() && !had_report {
                    continue;
                }
                mine.push(Line::Problem { tool, why: p.why.clone() });
                read_any = true;
            }
        }
        if read_any {
            let n = mine.iter().filter(|l| matches!(l, Line::Test { .. })).count();
            lines.extend(mine);
            lines.push(Line::End { tool, tests: n });
        }
    }
    let path = a.dir.join(RESULTS_FILE);
    if !lines.is_empty() {
        std::fs::create_dir_all(&a.dir)
            .and_then(|()| std::fs::write(&path, write_lines(&lines)))
            .map_err(|e| fail(format!("{}: {e}", path.display())))?;
    }
    let shown = if lines.is_empty() {
        String::new()
    } else {
        path.display().to_string()
    };
    if let Some(out) = &a.output {
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(out)
            .and_then(|mut f| {
                let name = a
                    .job_name
                    .as_ref()
                    .map(|j| artifact_name(j, a.attempt.unwrap_or(1)))
                    .unwrap_or_default();
                f.write_all(format!("path={shown}\nname={name}\n").as_bytes())
            })
            .map_err(|e| fail(format!("{}: {e}", out.display())))?;
    }
    let skipped: String = timing
        .iter()
        .cloned()
        .chain(left_out.iter().map(|w| format!("test results: {w}\n")))
        .collect();
    let text = if lines.is_empty() && !left_out.is_empty() {
        // The job ran tests (reports exist) and every one was thrown away: a counted warning, never a quiet line (run 10753).
        format!(
            "{skipped}::warning::test-results: every native report was left out ({} file(s), reasons above); the readers read the log for this job's tests\n",
            left_out.len()
        )
    } else if lines.is_empty() {
        format!("{skipped}test results: no native report read; the readers read the log\n")
    } else {
        format!(
            "{skipped}test results written: {} ({} line(s) from {})\n",
            path.display(),
            lines.len(),
            seen.join(", ")
        )
    };
    Ok(Report::new(json!({"path": shown, "lines": lines.len()}), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::results::{Parsed, findings_of, parse_lines};

    /// A real report of @playwright/test 1.64 (`playwright test --list` of dyno's chromium project, cut to its first file): every test is
    /// `skipped`, there are no errors; the adapter names each test by project, file, position and titles.
    #[test]
    fn a_real_playwright_json_report_is_read() {
        let lines = adapt(Tool::Playwright, include_str!("../../tests/ci-runs/playwright-json-list.json"));
        let (f, present) = findings_of(&Parsed {
            lines: lines.clone(),
            cut: None,
        });
        assert_eq!(present, vec![Tool::Playwright]);
        assert!(f.broken.is_none() && !f.any(), "{f:?}");
        let tests: Vec<&Line> = lines.iter().filter(|l| matches!(l, Line::Test { .. })).collect();
        assert!(!tests.is_empty());
        assert!(
            tests
                .iter()
                .all(|l| matches!(l, Line::Test { id, outcome: Outcome::Skipped, .. } if id.starts_with("[chromium] › axe.spec.ts:"))),
            "{tests:?}"
        );
    }

    /// A real report of vitest 5.0.5 through `ng test` (`--reporters=json`), workbench-demo's one spec file, times zeroed and the path made
    /// relative to ui/.
    #[test]
    fn a_real_vitest_json_report_is_read() {
        let lines = adapt(Tool::Vitest, include_str!("../../tests/ci-runs/vitest-json-passed.json"));
        let (f, present) = findings_of(&Parsed {
            lines: lines.clone(),
            cut: None,
        });
        assert_eq!(present, vec![Tool::Vitest]);
        assert!(f.broken.is_none() && !f.any(), "{f:?}");
        assert!(
            matches!(&lines[0], Line::Test { id, outcome: Outcome::Passed, .. } if id == "projects/workbench-demo/src/app/demo.contributions.spec.ts"),
            "{lines:?}"
        );
    }

    /// A report older than the job's start marker belongs to an earlier job on this host (the build folder is kept between jobs): it is
    /// never read, and a job with no marker proves nothing about its files, so none is read either (ER-33).
    #[test]
    fn a_report_older_than_the_jobs_start_marker_is_never_read() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let old = d.join("old-junit.xml");
        std::fs::write(&old, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        let marker = d.join(".job-start");
        std::fs::write(&marker, "").unwrap();
        let new = d.join("new-junit.xml");
        std::fs::write(&new, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let args = |files: Vec<PathBuf>, marker: Option<PathBuf>, out: &str| WriteArgs {
            nextest: files,
            playwright: vec![],
            vitest: vec![],
            dir: d.join(out),
            job_name: None,
            attempt: None,
            newer_than: marker,
            since_job_start: false,
            runner_reports: false,
            discover: None,
            build_folder: None,
            output: None,
        };
        // Stale: nothing is written, and the report says which file was left out.
        let r = write(&args(vec![old.clone()], Some(marker.clone()), "o1")).unwrap();
        assert!(!d.join("o1").try_exists().unwrap());
        assert!(r.text.contains("older than the job's start"), "{}", r.text);
        // Fresh: read. No marker: not provable, so not read.
        write(&args(vec![new.clone()], Some(marker), "o2")).unwrap();
        assert!(d.join("o2").join(RESULTS_FILE).try_exists().unwrap());
        let r = write(&args(vec![new], Some(d.join("no-such-marker")), "o3")).unwrap();
        assert!(
            !d.join("o3").try_exists().unwrap() && r.text.contains("no job start marker"),
            "{}",
            r.text
        );
        // One whose time cannot be read is not taken for fresh, and the report says so.
        let no_name = std::path::Path::new("a\0b.xml");
        assert!(stale(no_name, Some(&d.join(".job-start"))).is_some_and(|w| w.contains("is not known")));
        assert_eq!(stale(&d.join("none.xml"), Some(&d.join(".job-start"))), None, "the read skips it");
    }

    #[test]
    fn write_turns_the_native_files_into_one_results_file_and_skips_a_missing_one() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let junit = dir.join("junit.xml");
        std::fs::write(&junit, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let out = dir.join("out");
        let outputs = dir.join("github-output");
        let a = WriteArgs {
            nextest: vec![junit, dir.join("junit-missing.xml")],
            playwright: vec![dir.join("none.json")],
            vitest: vec![],
            dir: out.clone(),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: None,
            build_folder: None,
            job_name: Some("ui (ubuntu-latest)".into()),
            attempt: Some(2),
            output: Some(outputs.clone()),
        };
        write(&a).unwrap();
        let text = std::fs::read_to_string(out.join(RESULTS_FILE)).unwrap();
        let p: Parsed = parse_lines(&text).unwrap();
        let (f, present) = findings_of(&p);
        assert_eq!(present, vec![Tool::Nextest], "a tool with no report writes no lines");
        assert!(f.broken.is_none() && f.failed.len() == 1 && f.flaky.len() == 1, "{f:?}");
        let outs = std::fs::read_to_string(&outputs).unwrap();
        assert!(
            outs.contains("path=") && outs.contains("name=test-results-ui-ubuntu-latest-a2"),
            "{outs}"
        );
        // No report at all: no file, an empty output.
        let none = WriteArgs {
            nextest: vec![],
            playwright: vec![],
            vitest: vec![],
            dir: dir.join("o2"),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: None,
            build_folder: None,
            job_name: Some("ui (ubuntu-latest)".into()),
            attempt: Some(2),
            output: Some(outputs.clone()),
        };
        write(&none).unwrap();
        assert!(!dir.join("o2").try_exists().unwrap());
    }

    /// The marker path is the job's start step's own (`ci_build_jobs::job_start_marker`): a job that passed it has the marker, new reports are
    /// read and a report of an earlier job on a kept build folder is left out; with every report left out the writer says so as a warning.
    #[test]
    fn since_job_start_reads_the_new_report_leaves_out_the_old_one_and_warns_when_everything_was_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let (old, new) = (d.join("old-junit.xml"), d.join("new-junit.xml"));
        std::fs::write(&old, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        let temp = d.join("runner-temp");
        std::fs::create_dir_all(&temp).unwrap();
        crate::ci_build_jobs::mark_job_start(temp.to_str()).unwrap();
        std::fs::write(&new, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let args = |files: Vec<PathBuf>, out: &str| WriteArgs {
            nextest: files,
            playwright: vec![],
            vitest: vec![],
            dir: d.join(out),
            job_name: None,
            attempt: None,
            newer_than: None,
            since_job_start: true,
            runner_reports: false,
            discover: None,
            build_folder: None,
            output: None,
        };
        let r = write_with(&args(vec![old.clone(), new.clone()], "both"), Some(&temp)).unwrap();
        assert!(d.join("both").join(RESULTS_FILE).try_exists().unwrap(), "the new report is read");
        assert!(
            r.text.contains("older than the job's start") && !r.text.contains("::warning::"),
            "{}",
            r.text
        );
        let r = write_with(&args(vec![old], "none"), Some(&temp)).unwrap();
        assert!(!d.join("none").try_exists().unwrap());
        assert!(
            r.text.contains("::warning::test-results: every native report was left out"),
            "{}",
            r.text
        );
        // A job that never passed the start step has no marker: nothing proves the reports, and that is a warning, never a quiet line.
        let bare = tempfile::tempdir().unwrap();
        let r = write_with(&args(vec![new], "nomarker"), Some(bare.path())).unwrap();
        assert!(
            !d.join("nomarker").try_exists().unwrap() && r.text.contains("::warning::") && r.text.contains("no job start marker"),
            "{}",
            r.text
        );
        // No reports at all (the job ran no test tool): nothing to warn about.
        let r = write_with(&args(vec![], "empty"), Some(&temp)).unwrap();
        assert!(!r.text.contains("::warning::"), "{}", r.text);
    }

    /// `--discover` finds the reports itself and the step's output carries the time lines: the search (milliseconds, folders read, files
    /// found) and, per file, its bytes and its reading and parsing milliseconds (ER-27). A report inside `node_modules` is not read.
    #[test]
    fn discover_reads_the_reports_it_finds_and_the_output_gives_their_cost() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        let report = include_str!("../../tests/ci-runs/nextest-junit-r1.xml");
        for place in ["crates/target/nextest/ci/junit.xml", "node_modules/p/target/nextest/ci/junit.xml"] {
            let f = root.join(place);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, report).unwrap();
        }
        let a = WriteArgs {
            nextest: vec![],
            playwright: vec![],
            vitest: vec![],
            dir: tmp.path().join("out"),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: Some(root.clone()),
            build_folder: None,
            job_name: None,
            attempt: None,
            output: None,
        };
        let r = write_with(&a, None).unwrap();
        let line = |starts: &str| {
            r.text
                .lines()
                .find(|l| l.starts_with(starts))
                .unwrap_or_else(|| panic!("no `{starts}` line: {}", r.text))
        };
        let search = line("test results: searched");
        assert!(
            search.contains(" ms (") && search.contains("folder(s) read): 1 nextest, 0 vitest report(s)"),
            "{search}"
        );
        let file = r
            .text
            .lines()
            .find(|l| l.contains("junit.xml: ") && l.contains(" B, read "))
            .expect(&r.text);
        assert!(
            file.contains(" ms, parsed ") && file.ends_with(" test(s)") && !file.contains("node_modules"),
            "{file}"
        );
        assert!(
            r.text.contains("test results written") && !r.text.contains("node_modules"),
            "{}",
            r.text
        );
        // Control: a root with no report writes nothing and still says what was searched.
        let none = write_with(
            &WriteArgs {
                discover: Some(tmp.path().join("out")),
                ..a
            },
            None,
        )
        .unwrap();
        assert!(
            none.text.contains("searched") && none.text.contains("no native report read"),
            "{}",
            none.text
        );
    }

    /// A report that exists and cannot be read, and a report place that cannot be listed, are a `::warning::` with the path and a `problem`
    /// line of that tool: its results are broken (not measured), never a pass (ER-33); the readable report beside it is still read.
    #[test]
    fn a_report_that_cannot_be_read_is_a_warning_and_a_problem_line_of_its_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        let place = root.join("crates/target/nextest/ci");
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("junit.xml"), include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        std::fs::write(place.join("junit-bad.xml"), [0xff_u8, 0xfe, 0x00, 0x9f]).unwrap();
        let args = |discover: PathBuf, out: &str| WriteArgs {
            nextest: vec![],
            playwright: vec![],
            vitest: vec![],
            dir: tmp.path().join(out),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: Some(discover),
            build_folder: None,
            job_name: None,
            attempt: None,
            output: None,
        };
        let r = write_with(&args(root.clone(), "out"), None).unwrap();
        let warning = r
            .text
            .lines()
            .find(|l| l.starts_with("::warning::test-results:"))
            .unwrap_or_else(|| panic!("{}", r.text));
        assert!(warning.contains("junit-bad.xml") && warning.contains("cannot be read"), "{warning}");
        let parsed = parse_lines(&std::fs::read_to_string(tmp.path().join("out").join(RESULTS_FILE)).unwrap()).unwrap();
        let (f, present) = findings_of(&parsed);
        assert_eq!(present, vec![Tool::Nextest]);
        assert!(f.broken.is_some(), "a tool with an unreadable report is broken, not passed: {f:?}");
        assert!(
            parsed.lines.iter().any(|l| matches!(l, Line::Test { .. })),
            "the readable report was still read"
        );
        // Control: without the bad file the same tree is whole.
        std::fs::remove_file(place.join("junit-bad.xml")).unwrap();
        write_with(&args(root, "out2"), None).unwrap();
        let ok = parse_lines(&std::fs::read_to_string(tmp.path().join("out2").join(RESULTS_FILE)).unwrap()).unwrap();
        assert!(findings_of(&ok).0.broken.is_none());
    }

    /// A report place that cannot be listed (here `target/nextest` is a file) is a warning with its path and a problem line of nextest.
    #[cfg(unix)]
    #[test]
    fn a_report_place_that_cannot_be_listed_is_a_warning_and_a_problem_line() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        std::fs::create_dir_all(root.join("crates/target")).unwrap();
        std::fs::write(root.join("crates/target/nextest"), "not a folder").unwrap();
        let a = WriteArgs {
            nextest: vec![],
            playwright: vec![],
            vitest: vec![],
            dir: tmp.path().join("out"),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: Some(root),
            build_folder: None,
            job_name: None,
            attempt: None,
            output: None,
        };
        let r = write_with(&a, None).unwrap();
        assert!(
            r.text.contains("::warning::test-results:") && r.text.contains("crates/target/nextest/ci cannot be listed"),
            "{}",
            r.text
        );
        let parsed = parse_lines(&std::fs::read_to_string(tmp.path().join("out").join(RESULTS_FILE)).unwrap()).unwrap();
        let (f, present) = findings_of(&parsed);
        assert!(present.contains(&Tool::Nextest) && f.broken.is_some(), "{f:?} {present:?}");
    }

    /// An ordinary folder of the checkout that cannot be listed is a `::warning::` with its path always, but a `problem` line only for a tool
    /// that has a report in this job: a job with no test tool at all reads as "no tests", not as broken (the readers treat a tool with a
    /// problem line as not measured). Control: the same folder next to a nextest report breaks nextest (and only nextest).
    #[cfg(unix)]
    #[test]
    fn an_unreadable_ordinary_folder_breaks_only_the_tools_that_ran() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("checkout");
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        let shut = paddock_testkit::shut_folder(&locked, 0o000);
        if std::fs::read_dir(&locked).is_ok() {
            drop(shut);
            paddock_testkit::not_measured!("this user can list a mode 000 folder (root)");
        }
        let args = |out: &str| WriteArgs {
            nextest: vec![],
            playwright: vec![],
            vitest: vec![],
            dir: tmp.path().join(out),
            newer_than: None,
            since_job_start: false,
            runner_reports: false,
            discover: Some(root.clone()),
            build_folder: None,
            job_name: None,
            attempt: None,
            output: None,
        };
        // No test tool ran: the warning names the folder, and nothing is written, so nothing reads as broken.
        let none = write_with(&args("none"), None).unwrap();
        assert!(
            none.text.contains("::warning::test-results:") && none.text.contains("locked"),
            "{}",
            none.text
        );
        assert!(
            !tmp.path().join("none").join(RESULTS_FILE).try_exists().unwrap(),
            "a job with no report has no results file"
        );
        // A nextest report beside it: nextest is broken by the unknown folder, vitest (which did not run) has no lines at all.
        let place = root.join("crates/target/nextest/ci");
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("junit.xml"), include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let some = write_with(&args("some"), None).unwrap();
        drop(shut);
        assert!(
            some.text.contains("::warning::test-results:") && some.text.contains("locked"),
            "{}",
            some.text
        );
        let parsed = parse_lines(&std::fs::read_to_string(tmp.path().join("some").join(RESULTS_FILE)).unwrap()).unwrap();
        let (f, present) = findings_of(&parsed);
        assert_eq!(present, vec![Tool::Nextest], "only the tool that ran has lines");
        assert!(f.broken.is_some(), "{f:?}");
    }

    /// Every job that writes test results (uses the `job-record` action) also passes a step that makes the job's start marker (the
    /// `build-jobs` action or `setup-rust`, which runs `ci build-jobs`): without it the writer finds no marker and throws every report away
    /// (run 10753: the Linux jobs and the Mac's alike).
    #[test]
    fn tree_every_job_that_writes_test_results_passes_the_step_that_makes_the_start_marker() {
        let jobs = workflow_jobs();
        let mut checked = 0;
        for (file, job, body) in jobs.iter().filter(|(_, _, b)| b.contains("actions/job-record")) {
            checked += 1;
            // A step may be a local composite action that holds the start step itself (`bundle-app`): its steps count as the job's.
            let body = &with_local_actions(body);
            assert!(
                body.contains("actions/build-jobs") || body.contains("actions/setup-rust"),
                "{file}: job `{job}` writes test results but passes no step that makes the job's start marker (the build-jobs action or setup-rust)"
            );
        }
        assert!(checked >= 10, "the contract saw {checked} jobs: the reader is broken");
    }

    /// Run 10803's shape, as the crate job now runs it: the first run's report (a test that failed, then passed on its retry) is kept before
    /// a later run writes `junit.xml`, and the writer reads both, so the results carry the FLAKY test the log names. Control: without the
    /// keep, the second run's report replaces the first and the flaky test is gone.
    #[test]
    fn a_kept_report_of_an_earlier_run_reaches_the_results_with_its_flaky_test() {
        let flaky_report = include_str!("../../tests/ci-runs/nextest-junit-r1.xml");
        let quiet = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="1" failures="0" errors="0">
  <testsuite name="paddock-repo-graph" tests="1" disabled="0" errors="0" failures="0">
    <testcase name="graph::reads" classname="paddock-repo-graph" time="0.1"/>
  </testsuite>
</testsuites>
"#;
        let flaky_of = |dir: &std::path::Path, keep: bool| {
            let target = dir.join("target");
            let ci = target.join("nextest").join("ci");
            std::fs::create_dir_all(&ci).unwrap();
            std::fs::write(ci.join("junit.xml"), flaky_report).unwrap();
            if keep {
                let r = keep_in(std::slice::from_ref(&target), "ci", "main").unwrap();
                assert!(r.text.contains("kept"), "{}", r.text);
                assert!(paddock_testkit::path::is_file(ci.join("junit-main.xml")));
            }
            std::fs::write(ci.join("junit.xml"), quiet).unwrap();
            let mut reports: Vec<PathBuf> = std::fs::read_dir(&ci)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("junit") && n.ends_with(".xml"))
                })
                .collect();
            reports.sort();
            let out = dir.join("out");
            write_with(
                &WriteArgs {
                    nextest: reports,
                    playwright: vec![],
                    vitest: vec![],
                    dir: out.clone(),
                    job_name: None,
                    attempt: None,
                    newer_than: None,
                    since_job_start: false,
                    runner_reports: false,
                    discover: None,
                    build_folder: None,
                    output: None,
                },
                None,
            )
            .unwrap();
            let text = std::fs::read_to_string(out.join(RESULTS_FILE)).unwrap();
            parse_lines(&text)
                .unwrap()
                .lines
                .iter()
                .filter(|l| {
                    matches!(
                        l,
                        Line::Test {
                            outcome: Outcome::Flaky,
                            ..
                        }
                    )
                })
                .count()
        };
        let kept = tempfile::tempdir().unwrap();
        assert!(flaky_of(kept.path(), true) >= 1, "the kept report's flaky test reaches the results");
        let lost = tempfile::tempdir().unwrap();
        assert_eq!(
            flaky_of(lost.path(), false),
            0,
            "control: without the keep the first run's report is gone"
        );
        // No report: a quiet line, nothing renamed; a bad label is refused.
        let none = tempfile::tempdir().unwrap();
        let r = keep_in(&[none.path().to_path_buf()], "ci", "x").unwrap();
        assert!(r.text.contains("no nextest `ci` report"), "{}", r.text);
        assert!(keep_in(&[none.path().to_path_buf()], "ci", "../x").is_err());
    }

    /// Every job of `.gitea/workflows` as (file, job name, the job's text).
    /// `body` followed by the text of every local composite action it uses (one level: the actions the shared ones use are read where
    /// they are named), so a test that asks "does this job pass the step X" sees the steps an action runs for it.
    fn with_local_actions(body: &str) -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut out = body.to_string();
        for part in body.split("uses: ./.gitea/actions/").skip(1) {
            let name: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            if let Ok(text) = std::fs::read_to_string(root.join(".gitea/actions").join(&name).join("action.yml")) {
                out.push('\n');
                out.push_str(&text);
            }
        }
        out
    }

    fn workflow_jobs() -> Vec<(String, String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut all = Vec::new();
        for (file, text) in crate::ci_files::workflows(&root).unwrap() {
            let at = text.find("\njobs:\n").unwrap_or_else(|| panic!("{file}: its jobs cannot be read"));
            let mut name = String::new();
            let mut body: Vec<&str> = Vec::new();
            for line in text[at + 7..].lines() {
                let top = line
                    .strip_prefix("  ")
                    .filter(|r| r.ends_with(':') && !r.starts_with(' ') && !r.starts_with('#'));
                if let Some(n) = top {
                    let done = std::mem::replace(&mut name, n.trim_end_matches(':').to_string());
                    all.push((file.clone(), done, body.join("\n")));
                    body.clear();
                } else {
                    body.push(line);
                }
            }
            all.push((file, name, body.join("\n")));
        }
        all
    }

    /// Run 10803 (job 76051): the crate job ran nextest's `ci` profile five times in one workspace, each run wrote the same
    /// `<target>/nextest/ci/junit.xml`, and only the last (129 tests) reached the results; the first run's flaky test was lost and the
    /// reader rightly said not measured. A job that writes test results and runs the `ci` profile more than once keeps each run's report
    /// (`./dev ci test-results keep --label <l>`) before the next run writes over it: one keep for every run but the last.
    #[test]
    fn a_job_that_runs_nextest_more_than_once_keeps_each_runs_report() {
        let mut checked = 0;
        for (file, job, body) in workflow_jobs().iter().filter(|(_, _, b)| b.contains("actions/job-record")) {
            let code = body.lines().filter(|l| !l.trim_start().starts_with('#'));
            let runs = code
                .clone()
                .filter(|l| l.contains("cargo nextest run") && l.contains("--profile ci"))
                .count();
            let keeps = code.filter(|l| l.contains("test-results keep")).count();
            if runs >= 2 {
                checked += 1;
                assert!(
                    keeps + 1 >= runs,
                    "{file}: job `{job}` runs nextest's ci profile {runs} times but keeps {keeps} report(s): each run writes the same junit.xml, so keep each one with `./dev ci test-results keep --label <l>` before the next run"
                );
            }
        }
        assert!(
            checked >= 1,
            "the contract saw no job with several runs: the reader is broken (the crate job of ci.yml has five)"
        );
    }

    /// Run 11391 (Windows, `tools/paddock-dev`): the build folder held no report, because nextest wrote `junit.xml` under the workspace's
    /// own `target/nextest/ci` (its log is `tests/ci-runs/run-11391-windows-collect.log`). The artifact must still get it, but only a report
    /// newer than the job's start, and never a guess between two.
    #[test]
    fn collect_finds_the_report_nextest_wrote_under_the_workspace_target_when_the_build_folder_has_none() {
        let log = include_str!("../../tests/ci-runs/run-11391-windows-collect.log");
        let seen = log
            .lines()
            .find(|l| l.contains("/tools/paddock-dev/target/nextest/ci/junit.xml"))
            .expect("the run's listing names the report");
        let rel = seen.split("Windows-s1/").nth(1).expect("the checkout of slot 1");
        let tmp = tempfile::tempdir().unwrap();
        let (checkout, bf, temp) = (
            tmp.path().join("checkout"),
            tmp.path().join("target-run-test-s1"),
            tmp.path().join("runner-temp"),
        );
        std::fs::create_dir_all(&bf).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let old = checkout.join(rel);
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        crate::ci_build_jobs::mark_job_start(temp.to_str()).unwrap();
        let to = tmp.path().join("out/junit.xml");
        let args = CollectArgs {
            discover: checkout.join("tools/paddock-dev"),
            build_folder: Some(bf.clone()),
            to: to.clone(),
            expect_report: true,
            not_measured: None,
        };
        // An earlier job's report on the kept checkout is left out.
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(
            !to.try_exists().unwrap() && r.text.contains("older than the job's start"),
            "{}",
            r.text
        );
        // This job's report, in the workspace's own target, is collected.
        std::fs::write(&old, include_str!("../../tests/ci-runs/nextest-junit-r1.xml")).unwrap();
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(paddock_testkit::path::is_file(&to) && r.text.contains("collected"), "{}", r.text);
        // A second fresh report (the build folder's) is a warning and nothing is copied over the first.
        std::fs::remove_file(&to).unwrap();
        std::fs::create_dir_all(bf.join("nextest/ci")).unwrap();
        std::fs::write(
            bf.join("nextest/ci/junit.xml"),
            include_str!("../../tests/ci-runs/nextest-junit-r1.xml"),
        )
        .unwrap();
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(
            !to.try_exists().unwrap() && r.text.contains("::warning::") && r.text.contains("2 fresh junit.xml"),
            "{}",
            r.text
        );
        // No marker proves nothing: nothing is taken.
        let bare = tempfile::tempdir().unwrap();
        let r = collect_with(&args, Some(bare.path())).unwrap();
        assert!(!to.try_exists().unwrap() && r.text.contains("no job start marker"), "{}", r.text);
        // No runner temp folder at all: no relative fallback, a warning.
        let r = collect_with(&args, None).unwrap();
        assert!(
            !to.try_exists().unwrap() && r.text.contains("::warning::") && r.text.contains("RUNNER_TEMP is not set"),
            "{}",
            r.text
        );
    }

    /// Roadmap 1784: nextest counts a test that could not look as passed, so the step that collects the results says so and is not green.
    #[test]
    fn a_test_that_could_not_look_ends_the_collect_step_as_not_measured() {
        use paddock_cli::Exit;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("not-measured.jsonl");
        // Through the command's own function, so that its call can't go.
        let collect = |file: &std::path::Path| {
            super::collect(&CollectArgs {
                discover: tmp.path().join("workspace"),
                build_folder: None,
                to: tmp.path().join("out/junit.xml"),
                expect_report: false,
                not_measured: Some(file.to_path_buf()),
            })
            .unwrap()
        };
        std::fs::create_dir(tmp.path().join("workspace")).unwrap();
        // No file: the tests step makes one, so this one is lost.
        let r = collect(&file);
        assert!(
            r.exit == Exit::NotMeasured && r.text.contains("is gone") && r.text.contains("what removed it"),
            "{}",
            r.text
        );
        // Nothing recorded.
        std::fs::write(&file, "").unwrap();
        let r = collect(&file);
        assert!(r.exit == Exit::Ok && !r.text.contains("::error::"), "{}", r.text);
        // One test recorded itself.
        let record = paddock_env::not_measured::Record {
            test: "real_browser::a_page_opens".into(),
            package: "chromium-driver".into(),
            reason: "no test browser".into(),
            next: "install it".into(),
            group: String::new(),
        };
        // Said in both iterations, printed once.
        paddock_env::not_measured::append(&file, &record).unwrap();
        paddock_env::not_measured::append(&file, &record).unwrap();
        let r = collect(&file);
        assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
        assert!(
            r.text
                .contains("::error::not measured: 1 tests (chromium-driver real_browser::a_page_opens)"),
            "{}",
            r.text
        );
        assert_eq!(r.text.matches("no test browser (next: install it)").count(), 1, "{}", r.text);
        // A line that nobody can read, and a file that cannot be read (a folder in its place).
        std::fs::write(&file, "half a li").unwrap();
        let r = collect(&file);
        assert!(
            r.exit == Exit::NotMeasured && r.text.contains("while it wrote its line"),
            "{}",
            r.text
        );
        let r = collect(tmp.path());
        assert!(
            r.exit == Exit::NotMeasured && r.text.contains("could not be read") && r.text.contains("make the file readable"),
            "{}",
            r.text
        );
    }

    /// The tests ran (`--expect-report`) and the log is there, but nothing fresh is: a warning, never a quiet notice; a report of another
    /// run beside it (`junit-all-features.xml`, kept by `test-results keep`) is not this run's report and is not counted.
    #[test]
    fn collect_warns_when_the_tests_ran_and_no_report_is_found_and_never_counts_a_kept_report() {
        let tmp = tempfile::tempdir().unwrap();
        let (ws, temp) = (tmp.path().join("ws"), tmp.path().join("runner-temp"));
        std::fs::create_dir_all(ws.join("target/nextest/ci")).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        crate::ci_build_jobs::mark_job_start(temp.to_str()).unwrap();
        std::fs::write(temp.join("nextest.log"), "Summary: 1 test run: 1 passed\n").unwrap();
        std::fs::write(
            ws.join("target/nextest/ci/junit-all-features.xml"),
            include_str!("../../tests/ci-runs/nextest-junit-r1.xml"),
        )
        .unwrap();
        let to = tmp.path().join("out/junit.xml");
        let mut args = CollectArgs {
            discover: ws.clone(),
            build_folder: None,
            to: to.clone(),
            expect_report: true,
            not_measured: None,
        };
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(!to.try_exists().unwrap(), "a kept report is not the run's report");
        assert!(
            r.text.contains("::warning::") && r.text.contains("although the tests ran"),
            "{}",
            r.text
        );
        // The tests did not run: a notice.
        args.expect_report = false;
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(r.text.contains("::notice::") && !r.text.contains("::warning::"), "{}", r.text);
        // A place of the search that cannot be listed (a file where the folder should be): the answer is not whole, nothing is collected.
        let odd = tmp.path().join("odd");
        std::fs::create_dir_all(odd.join("target/nextest")).unwrap();
        std::fs::write(odd.join("target/nextest/ci"), "not a folder").unwrap();
        args.discover = odd;
        let r = collect_with(&args, Some(&temp)).unwrap();
        assert!(
            !to.try_exists().unwrap() && r.text.contains("cannot be listed") && r.text.contains("no report is collected"),
            "{}",
            r.text
        );
    }
}
