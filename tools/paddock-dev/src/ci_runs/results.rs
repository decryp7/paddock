//! The test results schema and its reader (user decision 398 and its refinement, 2026-12-13; ER-21, ER-42, ER-33).
//!
//! Every graded job uploads one file, `results.jsonl`, as the artifact [`artifact_name`] (the `job-record` action does it, `if: always()`).
//! It is JSON Lines with a version: one object per line, each with `"v": 1` and a `kind`: one `test` line per test result (nextest,
//! Playwright, vitest), one `step` line per CI step result, one `plan` line per plan record, a `problem` line when a tool's own report
//! could not be read whole and an `end` line that closes each tool's lines with their count. Each runner still writes its native file
//! (nextest JUnit, Playwright JSON, vitest JSON); a small adapter per runner ([`super::results_adapt`], `./dev ci test-results write`)
//! turns it into these lines. The readers ([`super::green`], [`super::verdict`] and the trial and fix-item readers through them) read only
//! this schema, defined once here (ER-22), through [`read_job`]; the log ([`logfind`]) is the labelled fallback for a tool with no lines.
//!
//! Why JSON Lines: a file cut off by a dead job still parses up to its last whole line, as the truncated plan log of run 10253 taught.
//! A cut file is read as far as it goes and says it was cut; a tool whose lines have no `end` line, or whose count differs, is not
//! measured (ER-33), never a pass. A line of another version is refused with a message that names both versions.

use super::client::Client;
use super::job_record::slug;
use super::logfind::{self, Findings};
use crate::escape_ci::artifact::unzip_one;
use serde_json::{Value, json};

/// The artifact name's prefix.
pub const ARTIFACT_PREFIX: &str = "test-results";
/// The file inside the artifact.
pub const RESULTS_FILE: &str = "results.jsonl";
/// The schema version every line carries. A change that old readers would misread bumps it.
pub const V: u64 = 1;
/// How long the server keeps the artifact, days (the `job-record` action's upload step; a test ties them).
pub const RETENTION_DAYS: u32 = 14;
/// The largest results file the reader takes; this bounds a wrong or hostile artifact.
pub const MAX_FILE_BYTES: u64 = 64 << 20;

/// A test tool whose results are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// cargo-nextest (JUnit XML).
    Nextest,
    /// Playwright (JSON reporter).
    Playwright,
    /// vitest (JSON reporter).
    Vitest,
}

/// Every tool with its name in the lines.
pub const TOOLS: [(Tool, &str); 3] = [
    (Tool::Nextest, "nextest"),
    (Tool::Playwright, "playwright"),
    (Tool::Vitest, "vitest"),
];

impl Tool {
    /// The tool's name in a line.
    pub fn name(self) -> &'static str {
        TOOLS.iter().find(|(t, _)| *t == self).map_or("", |(_, n)| n)
    }
    fn of(name: &str) -> Option<Tool> {
        TOOLS.iter().find(|(_, n)| *n == name).map(|(t, _)| *t)
    }
}

/// How a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Passed on its first try.
    Passed,
    /// Failed (on every try).
    Failed,
    /// Failed, then passed on a retry (ER-12).
    Flaky,
    /// Did not run.
    Skipped,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
            Outcome::Flaky => "flaky",
            Outcome::Skipped => "skipped",
        }
    }
    fn of(word: &str) -> Option<Outcome> {
        [Outcome::Passed, Outcome::Failed, Outcome::Flaky, Outcome::Skipped]
            .into_iter()
            .find(|o| o.word() == word)
    }
}

/// One line of `results.jsonl`.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// One test result: nextest's `<binary id> <test>`, Playwright's `[project] › file:line:col › titles`, vitest's spec file.
    Test {
        /// The tool.
        tool: Tool,
        /// The test's name.
        id: String,
        /// How it ended.
        outcome: Outcome,
    },
    /// One CI step result: the step's id and its outcome (`success`, `failure`, `cancelled`, `skipped`).
    Step {
        /// The step's id.
        name: String,
        /// Its outcome.
        outcome: String,
    },
    /// A plan record (the planner's own JSON object).
    Plan {
        /// The record.
        record: Value,
    },
    /// The tool's own report could not be read whole: the reading is not measured.
    Problem {
        /// The tool.
        tool: Tool,
        /// Why.
        why: String,
    },
    /// Closes the tool's lines: how many `test` lines it wrote.
    End {
        /// The tool.
        tool: Tool,
        /// Its count of `test` lines.
        tests: usize,
    },
}

impl Line {
    /// The line as one JSON object (without the newline).
    pub fn to_json(&self) -> Value {
        match self {
            Line::Test { tool, id, outcome } => json!({"v": V, "kind": "test", "tool": tool.name(), "id": id, "outcome": outcome.word()}),
            Line::Step { name, outcome } => json!({"v": V, "kind": "step", "name": name, "outcome": outcome}),
            Line::Plan { record } => json!({"v": V, "kind": "plan", "record": record}),
            Line::Problem { tool, why } => json!({"v": V, "kind": "problem", "tool": tool.name(), "why": why}),
            Line::End { tool, tests } => json!({"v": V, "kind": "end", "tool": tool.name(), "tests": tests}),
        }
    }

    /// Reads one line's object. A version other than [`V`] is refused with both versions named.
    pub fn from_json(v: &Value) -> Result<Line, String> {
        match v["v"].as_u64() {
            Some(V) => {}
            Some(other) => {
                return Err(format!(
                    "a results line has schema version {other}; this reader knows version {V} (update paddock-dev, or record the run again)"
                ));
            }
            None => return Err("a results line has no numeric `v` (schema version)".into()),
        }
        let text = |k: &str| {
            v[k].as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("a {:?} line has no `{k}`", v["kind"]))
        };
        let tool = || {
            let n = text("tool")?;
            Tool::of(&n).ok_or_else(|| format!("a results line names the unknown tool {n:?}"))
        };
        match v["kind"].as_str() {
            Some("test") => {
                let o = text("outcome")?;
                Ok(Line::Test {
                    tool: tool()?,
                    id: text("id")?,
                    outcome: Outcome::of(&o).ok_or_else(|| format!("a test line has the unknown outcome {o:?}"))?,
                })
            }
            Some("step") => Ok(Line::Step {
                name: text("name")?,
                outcome: text("outcome")?,
            }),
            Some("plan") => Ok(Line::Plan {
                record: v["record"].clone(),
            }),
            Some("problem") => Ok(Line::Problem {
                tool: tool()?,
                why: text("why")?,
            }),
            Some("end") => Ok(Line::End {
                tool: tool()?,
                tests: v["tests"].as_u64().ok_or("an end line has no `tests` count")? as usize,
            }),
            other => Err(format!("a results line has the unknown kind {other:?}")),
        }
    }
}

/// The lines written as JSON Lines text: one object and a newline each.
pub fn write_lines(lines: &[Line]) -> String {
    lines.iter().map(|l| format!("{}\n", l.to_json())).collect()
}

/// A file read as far as it goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    /// The whole lines.
    pub lines: Vec<Line>,
    /// Set when the file ends in a partial line (it was cut off): what was read.
    pub cut: Option<String>,
}

/// Reads JSON Lines text. A partial last line (no newline, not JSON) is the cut-off case: the whole lines before it are returned and
/// [`Parsed::cut`] says so. Any other bad line, and any line of another version, is an error naming its line number.
pub fn parse_lines(text: &str) -> Result<Parsed, String> {
    let mut lines = Vec::new();
    let mut cut = None;
    let ends_whole = text.ends_with('\n') || text.is_empty();
    let all: Vec<&str> = text.split('\n').collect();
    let last = all.len().saturating_sub(1);
    for (i, raw) in all.iter().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(raw) {
            Ok(v) => lines.push(Line::from_json(&v).map_err(|e| format!("line {}: {e}", i + 1))?),
            Err(e) if i == last && !ends_whole => {
                cut = Some(format!(
                    "the file was cut off in line {} ({e}); its {} whole line(s) were read",
                    i + 1,
                    lines.len()
                ));
            }
            Err(e) => return Err(format!("line {} is not JSON: {e}", i + 1)),
        }
    }
    Ok(Parsed { lines, cut })
}

/// The tests a parsed file shows, tool by tool. A tool with lines but no matching `end` line, a `problem` line, or a cut file is
/// `broken` (ER-33). Returns the findings and the tools the file has lines for.
pub fn findings_of(p: &Parsed) -> (Findings, Vec<Tool>) {
    let mut f = Findings::default();
    let mut present: Vec<Tool> = Vec::new();
    let broken = |f: &mut Findings, why: String| {
        f.broken.get_or_insert(why);
    };
    let count = |tool: Tool| {
        p.lines
            .iter()
            .filter(|l| matches!(l, Line::Test { tool: t, .. } if *t == tool))
            .count()
    };
    for l in &p.lines {
        let tool = match l {
            Line::Test { tool, .. } | Line::Problem { tool, .. } | Line::End { tool, .. } => *tool,
            Line::Step { .. } | Line::Plan { .. } => continue,
        };
        if !present.contains(&tool) {
            present.push(tool);
        }
        match l {
            Line::Test {
                tool: Tool::Vitest,
                id,
                outcome: Outcome::Failed | Outcome::Flaky,
            } => {
                f.vitest_failed.insert(id.clone());
            }
            Line::Test {
                id,
                outcome: Outcome::Failed,
                ..
            } => {
                f.failed.insert(id.clone());
            }
            Line::Test {
                id,
                outcome: Outcome::Flaky,
                ..
            } => {
                f.flaky.insert(id.clone());
            }
            Line::Problem { tool, why } => broken(&mut f, format!("the {} results cannot be trusted: {why}", tool.name())),
            _ => {}
        }
    }
    for tool in present.clone() {
        let end = p.lines.iter().find_map(|l| match l {
            Line::End { tool: t, tests } if *t == tool => Some(*tests),
            _ => None,
        });
        match end {
            None => {
                let why = p.cut.clone().unwrap_or_else(|| "the file has no closing line for it".into());
                broken(&mut f, format!("the {} results are incomplete: {why}", tool.name()));
            }
            Some(n) if n != count(tool) => broken(
                &mut f,
                format!("the {} results count {n} tests but the file holds {}", tool.name(), count(tool)),
            ),
            Some(_) => {}
        }
    }
    (f, present)
}

/// The artifact a job's results are uploaded as: the prefix, the job's slug and the attempt.
pub fn artifact_name(job: &str, attempt: u64) -> String {
    format!("{ARTIFACT_PREFIX}-{}-a{attempt}", slug(job))
}

/// What asking for a job's results found.
#[derive(Debug, Clone, PartialEq)]
pub enum Fetched {
    /// The file, read as far as it goes.
    Read(Parsed),
    /// No artifact: the job wrote none, or it expired. The reason.
    Missing(String),
    /// An artifact that cannot be listed, downloaded, opened or parsed. The reason.
    Unreadable(String),
}

/// Reads the results of `job` in `attempt` of `run`.
pub fn fetch(client: &mut Client, run: u64, attempt: u64, job: &str) -> Fetched {
    let name = artifact_name(job, attempt);
    let list = match client.run_artifacts(run, &name) {
        Ok(Some(l)) => l,
        Ok(None) => return Fetched::Missing(format!("the server has no artifact list for run {run}")),
        Err(e) => return Fetched::Unreadable(format!("the artifacts of run {run} cannot be listed: {e}")),
    };
    let Some(a) = list.iter().find(|a| a.name == name && !a.expired) else {
        return Fetched::Missing(format!("run {run} has no artifact {name}"));
    };
    let zip = match client.artifact_zip(a.id, MAX_FILE_BYTES) {
        Ok(Some(z)) => z,
        Ok(None) => return Fetched::Missing(format!("the download of artifact {name} is gone (expired)")),
        Err(e) => return Fetched::Unreadable(format!("artifact {name} cannot be downloaded: {e}")),
    };
    match unzip_one(&zip, RESULTS_FILE, MAX_FILE_BYTES) {
        Ok(bytes) => match parse_lines(&String::from_utf8_lossy(&bytes)) {
            Ok(p) => Fetched::Read(p),
            Err(e) => Fetched::Unreadable(format!("artifact {name}: {e}")),
        },
        Err(e) if e.starts_with("the artifact holds no ") => Fetched::Missing(format!("artifact {name} holds no {RESULTS_FILE}")),
        Err(e) => Fetched::Unreadable(format!("artifact {name}: {e}")),
    }
}

/// What a job's tests showed, and where that was read from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobFindings {
    /// The tests that failed or were flaky ([`Findings::broken`] set when the reading cannot be trusted).
    pub findings: Findings,
    /// One `read from log: ...` line when a tool, or the whole job, was read from the log. Empty when every tool the job ran was read
    /// from its results.
    pub notes: Vec<String>,
}

/// Reads a job's tests: each tool from the results when [`Fetched`] has lines for it, else from `log`. `log` is also the cross-check: a
/// tool whose results show no failure where the log names one is `broken` (ER-33).
pub fn read_job(fetched: &Fetched, log: Option<&str>) -> JobFindings {
    let mut out = JobFindings::default();
    let (mut f, present, why) = match fetched {
        Fetched::Read(p) => {
            let (f, present) = findings_of(p);
            (f, present, None)
        }
        Fetched::Missing(w) => (
            Findings::default(),
            Vec::new(),
            Some(format!("read from log: no test results ({w})")),
        ),
        Fetched::Unreadable(w) => (
            Findings::default(),
            Vec::new(),
            Some(format!("read from log: the test results could not be read ({w})")),
        ),
    };
    let mut from_log = Vec::new();
    for (tool, name) in TOOLS {
        let mut of_log = Findings::default();
        if let Some(log) = log {
            match tool {
                Tool::Nextest => logfind::read_nextest(log, &mut of_log),
                Tool::Playwright => logfind::read_playwright(log, &mut of_log),
                Tool::Vitest => logfind::read_vitest(log, &mut of_log),
            }
        }
        if present.contains(&tool) {
            // The results are the reading; the log only checks them.
            if let Fetched::Read(p) = fetched {
                let own = Parsed {
                    lines: p.lines.iter().filter(|l| line_tool(l) == Some(tool)).cloned().collect(),
                    cut: p.cut.clone(),
                };
                let (mine, _) = findings_of(&own);
                if of_log.any() && !mine.any() && mine.broken.is_none() {
                    f.broken.get_or_insert(format!(
                        "the {name} results show no failing or flaky test but the log names one: they disagree"
                    ));
                }
            }
        } else {
            if of_log.any() || of_log.broken.is_some() {
                from_log.push(name);
            }
            f.flaky.extend(of_log.flaky);
            f.failed.extend(of_log.failed);
            f.vitest_failed.extend(of_log.vitest_failed);
            if let Some(b) = of_log.broken {
                f.broken.get_or_insert(b);
            }
        }
    }
    match why {
        Some(w) => out.notes.push(w),
        None if !from_log.is_empty() => out.notes.push(format!(
            "read from log: {} (no test results for it in the artifact)",
            from_log.join(", ")
        )),
        None => {}
    }
    out.findings = f;
    out
}

/// The one way a reader that has a job's log takes the job's tests (decision 398): the results artifact first ([`fetch`], [`read_job`]),
/// the log for a tool with no lines, and a `::notice::` line saying `read from log` whenever the log was used. `attempt` names the
/// artifact (the run attempt the job belongs to).
pub fn of_job(client: &mut Client, run: u64, attempt: u64, job: &str, log: &str) -> JobFindings {
    let found = read_job(&fetch(client, run, attempt, job), Some(log));
    for note in &found.notes {
        super::green::notice(&format!("test results of job {job:?} of run {run}: {note}"));
    }
    found
}

/// The plan job's display name: the job whose results artifact carries the run's `plan` line. A test ties it to ci.yml's plan job.
pub const PLAN_JOB: &str = "plan (affected projects)";

/// The plan record of run `run` (the `plan` line of the plan job's results): `Ok(None)` when the run has no such artifact (not written,
/// or expired) or no `plan` line; `Err` when the artifact cannot be read.
pub fn plan_record(client: &mut Client, run: u64, attempt: u64) -> Result<Option<Value>, String> {
    match fetch(client, run, attempt, PLAN_JOB) {
        Fetched::Read(p) => Ok(p.lines.into_iter().find_map(|l| match l {
            Line::Plan { record } => Some(record),
            _ => None,
        })),
        Fetched::Missing(_) => Ok(None),
        Fetched::Unreadable(why) => Err(why),
    }
}

fn line_tool(l: &Line) -> Option<Tool> {
    match l {
        Line::Test { tool, .. } | Line::Problem { tool, .. } | Line::End { tool, .. } => Some(*tool),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::results_adapt::adapt;

    const JUNIT: &str = include_str!("../../tests/ci-runs/nextest-junit-r1.xml");

    fn test_line(id: &str, outcome: Outcome) -> Line {
        Line::Test {
            tool: Tool::Nextest,
            id: id.into(),
            outcome,
        }
    }

    #[test]
    fn the_plan_record_is_the_plan_line_of_the_plan_jobs_results() {
        use crate::ci_runs::testutil::{Fake, serve_results};
        const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";
        let record = serde_json::json!({"version": 1, "commit": "a".repeat(40), "scope": "plan scope: {}"});
        let text = write_lines(&[
            Line::Step {
                name: "plan".into(),
                outcome: "success".into(),
            },
            Line::Plan { record: record.clone() },
        ]);
        let mut f = Fake::default();
        serve_results(&mut f, API, 7, PLAN_JOB, 9, &text);
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "tok");
        assert_eq!(plan_record(&mut c, 7, 1), Ok(Some(record)));
        // A run with no results artifact: no record, not an error. A results file without a plan line: the same.
        let mut f = Fake::default();
        f.json(
            &format!("{API}/runs/7/artifacts?name={}", artifact_name(PLAN_JOB, 1)),
            serde_json::json!({"total_count": 0, "artifacts": []}),
        );
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "tok");
        assert_eq!(plan_record(&mut c, 7, 1), Ok(None));
        let mut f = Fake::default();
        serve_results(
            &mut f,
            API,
            7,
            PLAN_JOB,
            9,
            &write_lines(&[Line::Step {
                name: "plan".into(),
                outcome: "success".into(),
            }]),
        );
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "tok");
        assert_eq!(plan_record(&mut c, 7, 1), Ok(None));
        // An artifact that cannot be read is an error naming why, never "no record".
        let mut f = Fake::default();
        serve_results(&mut f, API, 7, PLAN_JOB, 9, "{\"v\":2,\"kind\":\"plan\"}\n");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "tok");
        assert!(plan_record(&mut c, 7, 1).unwrap_err().contains("version 2"));
    }

    #[test]
    fn every_line_kind_round_trips_through_its_text() {
        let lines = vec![
            test_line("bin t::a", Outcome::Failed),
            Line::Test {
                tool: Tool::Vitest,
                id: "src/x.spec.ts".into(),
                outcome: Outcome::Skipped,
            },
            Line::Step {
                name: "build".into(),
                outcome: "success".into(),
            },
            Line::Plan {
                record: serde_json::json!({"scope": {"v": 3}}),
            },
            Line::Problem {
                tool: Tool::Playwright,
                why: "interrupted".into(),
            },
            Line::End {
                tool: Tool::Nextest,
                tests: 1,
            },
        ];
        let text = write_lines(&lines);
        assert_eq!(text.lines().count(), lines.len(), "one object per line");
        assert!(text.lines().all(|l| l.contains("\"v\":1")), "{text}");
        assert_eq!(parse_lines(&text).unwrap(), Parsed { lines, cut: None });
    }

    #[test]
    fn a_line_of_another_version_is_refused_naming_both_versions() {
        let e = parse_lines("{\"v\":2,\"kind\":\"end\",\"tool\":\"nextest\",\"tests\":0}\n").unwrap_err();
        assert!(e.contains("version 2") && e.contains("version 1") && e.contains("line 1"), "{e}");
        let e = parse_lines("{\"kind\":\"end\"}\n").unwrap_err();
        assert!(e.contains("no numeric `v`"), "{e}");
    }

    #[test]
    fn a_cut_file_reads_its_whole_lines_and_says_it_was_cut() {
        let whole = write_lines(&[test_line("bin t::a", Outcome::Failed), test_line("bin t::b", Outcome::Passed)]);
        let text = format!("{whole}{{\"v\":1,\"kind\":\"te");
        let p = parse_lines(&text).unwrap();
        assert_eq!(p.lines.len(), 2);
        assert!(
            p.cut
                .as_deref()
                .is_some_and(|c| c.contains("cut off in line 3") && c.contains("2 whole line")),
            "{:?}",
            p.cut
        );
        // A cut file is a reading of nothing: the tool has no closing line, so the job is not measured (ER-33).
        let (f, _) = findings_of(&p);
        assert!(
            f.broken
                .as_deref()
                .is_some_and(|b| b.contains("incomplete") && b.contains("cut off")),
            "{:?}",
            f.broken
        );
        assert!(f.failed.contains("bin t::a"), "what was read is kept");
        // A bad line in the middle is a corrupt file, not a cut one.
        assert!(parse_lines("{\"v\":1\n{\"v\":1,\"kind\":\"end\",\"tool\":\"nextest\",\"tests\":0}\n").is_err());
    }

    #[test]
    fn a_count_that_differs_from_the_lines_is_not_measured() {
        let text = write_lines(&[
            test_line("bin t::a", Outcome::Passed),
            Line::End {
                tool: Tool::Nextest,
                tests: 2,
            },
        ]);
        let (f, _) = findings_of(&parse_lines(&text).unwrap());
        assert!(
            f.broken
                .as_deref()
                .is_some_and(|b| b.contains("count 2 tests but the file holds 1")),
            "{:?}",
            f.broken
        );
    }

    #[test]
    fn the_nextest_junit_adapter_names_tests_as_the_log_does() {
        let lines = adapt(Tool::Nextest, JUNIT);
        let (f, present) = findings_of(&Parsed { lines, cut: None });
        assert_eq!(present, vec![Tool::Nextest]);
        assert!(f.broken.is_none(), "{:?}", f.broken);
        assert_eq!(f.flaky.iter().collect::<Vec<_>>(), ["nxjunit tests::flaky_once"]);
        assert_eq!(f.failed.iter().collect::<Vec<_>>(), ["nxjunit tests::always_fails"]);
    }

    #[test]
    fn a_junit_file_that_is_not_xml_or_miscounts_is_a_problem_not_a_pass() {
        for bad in [
            "<testsuites",
            "plain text",
            "<testsuites tests=\"3\"><testsuite><testcase classname=\"b\" name=\"t\"/></testsuite></testsuites>",
        ] {
            let (f, _) = findings_of(&Parsed {
                lines: adapt(Tool::Nextest, bad),
                cut: None,
            });
            assert!(f.broken.is_some(), "{bad}");
        }
    }

    #[test]
    fn the_playwright_and_vitest_adapters_read_their_json() {
        // Shapes from the Playwright JSON reporter (suites, specs, tests with status and projectName) and vitest's jest-style report.
        let pw = r#"{"suites":[{"title":"layout.spec.ts","file":"layout.spec.ts","specs":[],"suites":[{"title":"settings","file":"layout.spec.ts","specs":[
            {"title":"no wrap","file":"layout.spec.ts","line":271,"column":7,"tests":[{"projectName":"chromium","status":"flaky","results":[{"status":"failed"},{"status":"passed"}]}]},
            {"title":"opens","file":"layout.spec.ts","line":9,"column":3,"tests":[{"projectName":"chromium","status":"expected","results":[{"status":"passed"}]}]}]}]}],
            "errors":[],"stats":{"expected":1,"unexpected":0,"flaky":1,"skipped":0}}"#;
        let (f, present) = findings_of(&Parsed {
            lines: adapt(Tool::Playwright, pw),
            cut: None,
        });
        assert_eq!(present, vec![Tool::Playwright]);
        assert_eq!(
            f.flaky.iter().collect::<Vec<_>>(),
            ["[chromium] › layout.spec.ts:271:7 › settings › no wrap"]
        );
        assert!(f.failed.is_empty() && f.broken.is_none(), "{f:?}");
        let vt =
            r#"{"success":false,"testResults":[{"name":"src/a.spec.ts","status":"failed"},{"name":"src/b.spec.ts","status":"passed"}]}"#;
        let (f, _) = findings_of(&Parsed {
            lines: adapt(Tool::Vitest, vt),
            cut: None,
        });
        assert_eq!(f.vitest_failed.iter().collect::<Vec<_>>(), ["src/a.spec.ts"]);
        // A report that says it failed and names nothing, or stats that disagree with the suites, is not a reading.
        for (tool, bad) in [
            (Tool::Vitest, r#"{"success":false,"testResults":[]}"#),
            (Tool::Playwright, r#"{"suites":[],"errors":[],"stats":{"unexpected":2}}"#),
            (Tool::Playwright, r#"{"suites":[],"errors":[{"message":"x"}]}"#),
        ] {
            let (f, _) = findings_of(&Parsed {
                lines: adapt(tool, bad),
                cut: None,
            });
            assert!(f.broken.is_some(), "{bad}");
        }
    }

    #[test]
    fn a_tool_with_no_results_is_read_from_the_log_and_says_so() {
        let log = include_str!("../../tests/ci-runs/nextest-r1-fail.log");
        let jf = read_job(&Fetched::Missing("run 1 has no artifact".into()), Some(log));
        assert!(jf.findings.any(), "the log is read");
        assert!(
            jf.notes.iter().any(|n| n.starts_with("read from log: no test results")),
            "{:?}",
            jf.notes
        );
        // Results for one tool only: the other tool's log is read and named.
        let nx = Parsed {
            lines: adapt(Tool::Nextest, JUNIT),
            cut: None,
        };
        let jf = read_job(&Fetched::Read(nx), Some(include_str!("../../tests/ci-runs/playwright-project.log")));
        assert!(jf.notes.iter().any(|n| n.contains("playwright")), "{:?}", jf.notes);
    }

    #[test]
    fn results_that_show_no_failure_where_the_log_names_one_disagree_and_are_not_measured() {
        let clean = Parsed {
            lines: vec![
                test_line("nxflaky t::ok", Outcome::Passed),
                Line::End {
                    tool: Tool::Nextest,
                    tests: 1,
                },
            ],
            cut: None,
        };
        let jf = read_job(&Fetched::Read(clean), Some(include_str!("../../tests/ci-runs/nextest-r1-fail.log")));
        assert!(
            jf.findings.broken.as_deref().is_some_and(|b| b.contains("they disagree")),
            "{:?}",
            jf.findings.broken
        );
    }
}
