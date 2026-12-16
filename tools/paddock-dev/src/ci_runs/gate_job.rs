//! The job side of remote gate rows (user decision 481a; docs/plans/remote-gate-rows.md): what `gate-rows.yml` runs and how it reports.
//!
//! - [`RowSpec`] / [`parse_rows`]: the rows a dispatch asks for (id, workspace, nextest filterset), one JSON input (parse, don't validate).
//! - [`yield_to`]: whether an unfinished run goes before this job ([`super::remote_rows::outranks`]); `ci gate-yield` and the in-job
//!   watcher both ask it, so the start check and the running check are one decision (ER-22).
//! - [`verdict_line`] / [`parse_log`]: the one line a row prints when it ends, and the reader of a finished job's log. The log is the
//!   channel: the driver already reads job logs through the client ([`super::client::Client::log`]); a row with no line is not measured
//!   (ER-33), never passed.

use super::client::RunInfo;
use super::remote_rows::{Verdict, outranks};
use serde_json::{Value, json};

/// The marker every verdict line carries; the reader finds it anywhere in a log line (a runner may prefix a time).
pub const MARKER: &str = "gate-row-verdict";

/// The most rows one dispatch carries (a bound on the input, not on the repository: the workspaces are a handful).
pub const MAX_ROWS: usize = 32;

/// One row the job runs: the id of the push gate's table, its workspace and its nextest filterset (empty: every test).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSpec {
    /// The row id (`tests crates`).
    pub id: String,
    /// The Cargo workspace folder.
    pub workspace: String,
    /// The nextest filterset (`--filter` of `ci test-cache run`), empty for the whole workspace.
    pub filter: String,
}

/// The rows as the dispatch input (a JSON list).
pub fn rows_json(rows: &[RowSpec]) -> String {
    Value::Array(
        rows.iter()
            .map(|r| json!({"id": r.id, "workspace": r.workspace, "filter": r.filter}))
            .collect(),
    )
    .to_string()
}

/// The rows of a dispatch input. Refuses a list that is not JSON, is empty, is longer than [`MAX_ROWS`], or has a row without an id or a
/// workspace, or with a workspace that could leave the checkout.
pub fn parse_rows(input: &str) -> Result<Vec<RowSpec>, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| format!("the rows input is not JSON: {e}"))?;
    let list = v.as_array().ok_or("the rows input is not a list")?;
    if list.is_empty() || list.len() > MAX_ROWS {
        return Err(format!("the rows input holds {} row(s); it takes 1 to {MAX_ROWS}", list.len()));
    }
    list.iter()
        .map(|r| {
            let s = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_string);
            let id = s("id")
                .filter(|i| !i.is_empty() && !i.contains(['\n', '\t']))
                .ok_or("a row has no usable `id`")?;
            let workspace = s("workspace")
                .filter(|w| !w.is_empty() && !w.starts_with('/') && !w.split('/').any(|p| p == ".." || p.is_empty()))
                .ok_or_else(|| format!("row `{id}` has no usable `workspace`"))?;
            let filter = s("filter").ok_or_else(|| format!("row `{id}` has no `filter` (empty for every test)"))?;
            Ok(RowSpec { id, workspace, filter })
        })
        .collect()
}

/// The unfinished runs of the server, newest first (the reader `ci dispatch` waits on, [`super::dispatch`]).
pub fn unfinished(client: &mut super::client::Client<'_>) -> Result<Vec<RunInfo>, String> {
    super::dispatch::unfinished_runs(client)
}

/// The unfinished run that goes before this job (`own` is the job's own run, never a reason to yield), if any.
pub fn yield_to(unfinished: &[RunInfo], own: u64) -> Option<&RunInfo> {
    unfinished.iter().find(|r| r.id != own && outranks(r))
}

/// The line a row prints when it ends: marker, id, verdict word and reason, tab-separated, one line.
pub fn verdict_line(id: &str, v: &Verdict) -> String {
    let (word, why) = match v {
        Verdict::Passed => ("passed", String::new()),
        Verdict::Failed(e) => ("failed", e.clone()),
        Verdict::NotMeasured(w) => ("not measured", w.clone()),
    };
    let one = |s: &str| s.replace(['\n', '\r', '\t'], " ");
    format!("{MARKER}\t{}\t{word}\t{}", one(id), one(&why))
}

/// The verdicts a finished job's log reports, in order; a line that is not a whole verdict line is ignored. A row printed twice keeps its
/// last line (a rerun of the step).
pub fn parse_log(log: &str) -> Vec<(String, Verdict)> {
    let mut out: Vec<(String, Verdict)> = Vec::new();
    for line in log.lines() {
        let Some((_, rest)) = line.split_once(&format!("{MARKER}\t")) else {
            continue;
        };
        let mut parts = rest.trim_end().splitn(3, '\t');
        let (Some(id), Some(word)) = (parts.next(), parts.next()) else {
            continue;
        };
        let why = parts.next().unwrap_or("").to_string();
        let v = match word {
            "passed" => Verdict::Passed,
            "failed" => Verdict::Failed(why),
            "not measured" => Verdict::NotMeasured(why),
            _ => continue,
        };
        out.retain(|(i, _)| i != id);
        out.push((id.to_string(), v));
    }
    out
}

/// How a row's command ended, as far as the job can tell: the facts the local executor decides a row from (the exit, the not-measured
/// file of its tests, the nextest log), so the job and the push gate share one verdict path (ER-22).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ended {
    /// The exit code (`None`: ended by a signal).
    pub code: Option<i32>,
    /// Why the tests could not look, when a test recorded it or the not-measured file cannot be read (never a pass, ER-33).
    pub unmeasured: Option<String>,
    /// The failure is explained by FLAKY tests alone: whether they block depends on the change's reach, which only the Mac's graded row
    /// knows ([`crate::pre_push::flaky`]), so the job reports `not measured` and the Mac decides.
    pub flaky_only: bool,
}

/// The facts of an ended row command: its exit, the file the tests record "could not look" in ([`paddock_env::not_measured`], read by the
/// local executor's own reader [`crate::pre_push::exec::unmeasured_by_file`]) and its whole output.
pub fn ended_from(code: Option<i32>, not_measured_file: &std::path::Path, output: &str) -> Ended {
    let unmeasured = if code == Some(0) {
        crate::pre_push::exec::unmeasured_by_file(not_measured_file).map(|(reason, _)| reason)
    } else {
        None
    };
    let flaky_only = matches!(code, Some(c) if c != 0 && c != NOT_MEASURED_EXIT)
        && crate::nextest_log::read(output).is_ok_and(|n| n.explains_failure_by_flaky_only());
    Ended {
        code,
        unmeasured,
        flaky_only,
    }
}

/// The verdict of an ended row command: the exit decides, except that a pass whose tests recorded "could not look" is `not measured`,
/// and a failure that is only FLAKY tests is `not measured` (the Mac's graded row decides, ER-12), never a pass.
pub fn verdict_of(e: &Ended) -> Verdict {
    match e.code {
        Some(0) => match &e.unmeasured {
            Some(why) => Verdict::NotMeasured(why.clone()),
            None => Verdict::Passed,
        },
        Some(NOT_MEASURED_EXIT) => Verdict::NotMeasured("the tests could not look (exit 6); see the job log".into()),
        Some(_) if e.flaky_only => Verdict::NotMeasured(
            "only FLAKY tests failed (failed once, passed their retry); whether they block depends on the change's reach, so the local graded row decides".into(),
        ),
        Some(c) => Verdict::Failed(format!("the tests failed (exit {c}); see the job log")),
        None => Verdict::NotMeasured("the row's command was ended by a signal".into()),
    }
}

/// The arguments of a row's `ci test-cache run`: the push gate's own builder ([`crate::pre_push::gates::test_cache_command`]) with the
/// app's `nextestConfig` read from its contract in `root`, so the job runs the command the local row builds.
pub fn row_args(root: &std::path::Path, row: &RowSpec) -> Vec<String> {
    let cfg = crate::pre_push::nextest_config_of(root, &row.workspace);
    crate::pre_push::gates::test_cache_command(&row.workspace, None, cfg.as_deref(), &row.filter)
}

/// A row's command while it runs: the job watches it and may stop it.
pub trait Running {
    /// How it ended once it did, `None` while it runs.
    fn poll(&mut self) -> Option<Ended>;
    /// Asks it to stop (through its own handle, ER-51) and waits for it to end.
    fn stop(&mut self);
}

/// What the job does with processes and the server; the real one starts `ci test-cache run`, a test's is a script.
pub trait Runner {
    /// Whether a run that goes first is unfinished: its description, `None` when none is, or why it could not be read (the job then goes
    /// on: the capacity bound of one gate job still holds, ER-12 states a limit is a hang detector, not a verdict).
    fn yield_now(&mut self) -> Result<Option<String>, String>;
    /// Starts the row's command.
    fn start(&mut self, row: &RowSpec) -> Result<Box<dyn Running>, String>;
    /// Waits one tick (the real one sleeps a second).
    fn tick(&mut self);
}

/// Exit code of a row's command that means "could not look" ([`paddock_cli::Exit::NotMeasured`]).
const NOT_MEASURED_EXIT: i32 = 6;

/// Runs the rows one after another and returns one verdict per row, in order (ER-22: the job's whole control flow in one pure function).
/// Before each row, and every `check_every` ticks while it runs, a run that goes first stops the job: the running row is stopped and
/// ends `not measured`, as does every row after it. A failing row never stops the others (each is a separate package set).
pub fn run_rows(rows: &[RowSpec], runner: &mut dyn Runner, check_every: u32) -> Vec<(String, Verdict)> {
    let mut out: Vec<(String, Verdict)> = Vec::new();
    let mut yielded: Option<String> = None;
    for row in rows {
        if yielded.is_none() {
            yielded = runner.yield_now().unwrap_or(None);
        }
        if let Some(why) = &yielded {
            out.push((row.id.clone(), Verdict::NotMeasured(format!("yielded to {why}"))));
            continue;
        }
        let mut running = match runner.start(row) {
            Ok(r) => r,
            Err(e) => {
                out.push((
                    row.id.clone(),
                    Verdict::NotMeasured(format!("the row's command did not start: {e}")),
                ));
                continue;
            }
        };
        let mut ticks = 0u32;
        let verdict = loop {
            if let Some(ended) = running.poll() {
                break verdict_of(&ended);
            }
            runner.tick();
            ticks += 1;
            if check_every > 0
                && ticks.is_multiple_of(check_every)
                && let Ok(Some(why)) = runner.yield_now()
            {
                running.stop();
                let w = format!("yielded to {why}");
                yielded = Some(why);
                break Verdict::NotMeasured(w);
            }
        };
        out.push((row.id.clone(), verdict));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, event: &str, path: &str) -> RunInfo {
        RunInfo {
            id,
            event: event.into(),
            path: path.into(),
            status: "in_progress".into(),
            ..Default::default()
        }
    }

    #[test]
    fn rows_round_trip_and_a_bad_input_is_refused_with_its_reason() {
        let rows = vec![RowSpec {
            id: "tests crates".into(),
            workspace: "crates".into(),
            filter: "package(=a)".into(),
        }];
        assert_eq!(parse_rows(&rows_json(&rows)).unwrap(), rows);
        for bad in [
            "x",
            "{}",
            "[]",
            r#"[{"id":"a","workspace":"../x","filter":""}]"#,
            r#"[{"id":"a","workspace":"/etc","filter":""}]"#,
            r#"[{"id":"","workspace":"crates","filter":""}]"#,
            r#"[{"id":"a","workspace":"crates"}]"#,
        ] {
            assert!(parse_rows(bad).is_err(), "{bad}");
        }
        let many = format!(
            "[{}]",
            vec![r#"{"id":"a","workspace":"crates","filter":""}"#; MAX_ROWS + 1].join(",")
        );
        assert!(parse_rows(&many).is_err());
    }

    #[test]
    fn a_job_yields_to_a_train_a_landing_and_the_nightly_but_never_to_itself_or_a_gate_run() {
        let train = run(5, "workflow_dispatch", "ci.yml@refs/heads/train/t");
        let gate = run(6, "workflow_dispatch", "gate-rows.yml@refs/heads/gate/x/0123456789ab");
        let me = run(7, "workflow_dispatch", "ci.yml@refs/heads/train/mine");
        assert_eq!(yield_to(&[gate.clone(), train.clone()], 7).map(|r| r.id), Some(5));
        assert_eq!(yield_to(&[gate, me], 7).map(|r| r.id), None);
        assert_eq!(
            yield_to(&[run(8, "schedule", "nightly.yml@refs/heads/main")], 7).map(|r| r.id),
            Some(8)
        );
        assert_eq!(yield_to(&[], 7).map(|r| r.id), None);
    }

    #[test]
    fn positive_control_a_log_with_no_line_for_a_row_reports_nothing_and_a_prefix_is_tolerated() {
        let log = format!(
            "2026-12-16T10:00:00Z noise\n2026-12-16T10:00:01Z {}\n{}\ngate-row-verdict\tbroken\n",
            verdict_line("tests crates", &Verdict::Passed),
            verdict_line("tests apps/dyno", &Verdict::Failed("a\ntest failed".into())),
        );
        let got = parse_log(&log);
        assert_eq!(
            got,
            vec![
                ("tests crates".to_string(), Verdict::Passed),
                ("tests apps/dyno".to_string(), Verdict::Failed("a test failed".into())),
            ]
        );
        assert!(parse_log("the job died before any row").is_empty());
    }

    struct Script {
        yields: Vec<Option<String>>,
        exits: Vec<(u32, Option<i32>)>,
        stopped: std::rc::Rc<std::cell::Cell<u32>>,
    }
    struct Fake {
        left: u32,
        code: Option<i32>,
        stopped: std::rc::Rc<std::cell::Cell<u32>>,
    }
    impl Running for Fake {
        fn poll(&mut self) -> Option<Ended> {
            if self.left == 0 {
                return Some(Ended {
                    code: self.code,
                    ..Default::default()
                });
            }
            self.left -= 1;
            None
        }
        fn stop(&mut self) {
            self.stopped.set(self.stopped.get() + 1);
        }
    }
    impl Runner for Script {
        fn yield_now(&mut self) -> Result<Option<String>, String> {
            Ok(if self.yields.is_empty() { None } else { self.yields.remove(0) })
        }
        fn start(&mut self, _: &RowSpec) -> Result<Box<dyn Running>, String> {
            let (left, code) = self.exits.remove(0);
            Ok(Box::new(Fake {
                left,
                code,
                stopped: self.stopped.clone(),
            }))
        }
        fn tick(&mut self) {}
    }
    fn spec(id: &str) -> RowSpec {
        RowSpec {
            id: id.into(),
            workspace: "crates".into(),
            filter: String::new(),
        }
    }

    #[test]
    fn rows_end_passed_failed_or_not_measured_by_their_exit_and_one_failure_does_not_stop_the_others() {
        let stopped = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut s = Script {
            yields: vec![],
            exits: vec![(0, Some(0)), (0, Some(101)), (0, Some(6)), (0, None)],
            stopped,
        };
        let rows: Vec<RowSpec> = ["a", "b", "c", "d"].iter().map(|i| spec(i)).collect();
        let got = run_rows(&rows, &mut s, 1);
        assert_eq!(got[0].1, Verdict::Passed);
        assert!(matches!(got[1].1, Verdict::Failed(_)));
        assert!(matches!(got[2].1, Verdict::NotMeasured(_)));
        assert!(matches!(got[3].1, Verdict::NotMeasured(_)));
    }

    #[test]
    fn a_run_that_goes_first_before_a_row_ends_that_row_and_the_rest_not_measured_without_starting_them() {
        let stopped = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut s = Script {
            yields: vec![None, Some("run 5".into())],
            exits: vec![(0, Some(0))],
            stopped: stopped.clone(),
        };
        let got = run_rows(&[spec("a"), spec("b"), spec("c")], &mut s, 1);
        assert_eq!(got[0].1, Verdict::Passed);
        assert_eq!(got[1].1, Verdict::NotMeasured("yielded to run 5".into()));
        assert_eq!(got[2].1, Verdict::NotMeasured("yielded to run 5".into()));
        assert!(s.exits.is_empty() && stopped.get() == 0);
    }

    #[test]
    fn positive_control_a_run_that_goes_first_while_a_row_runs_stops_it_and_is_never_a_pass() {
        let stopped = std::rc::Rc::new(std::cell::Cell::new(0));
        // The first check (before the row) sees nothing; the row runs 3 polls; the check at tick 1 sees a train.
        let mut s = Script {
            yields: vec![None, Some("run 9".into())],
            exits: vec![(3, Some(0)), (0, Some(0))],
            stopped: stopped.clone(),
        };
        let got = run_rows(&[spec("a"), spec("b")], &mut s, 1);
        assert_eq!(stopped.get(), 1, "the running row was asked to stop");
        assert!(matches!(&got[0].1, Verdict::NotMeasured(w) if w.contains("run 9")), "{got:?}");
        assert!(matches!(&got[1].1, Verdict::NotMeasured(_)));
    }

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_row_runs_the_command_the_local_row_builds_with_the_apps_nextest_config() {
        let d = temp();
        let app = d.path().join("apps/x");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("paddock.ci.json"), r#"{"nextestConfig":"apps/x/.config/nextest.toml"}"#).unwrap();
        let row = RowSpec {
            id: "tests apps/x/app/src-tauri".into(),
            workspace: "apps/x/app/src-tauri".into(),
            filter: "package(=a)".into(),
        };
        let want =
            crate::pre_push::gates::test_cache_command("apps/x/app/src-tauri", None, Some("apps/x/.config/nextest.toml"), "package(=a)");
        assert_eq!(row_args(d.path(), &row), want);
        assert!(want.iter().any(|a| a == "--nextest-config"), "{want:?}");
        // A workspace with no contract gets no config argument.
        let plain = RowSpec {
            workspace: "crates".into(),
            ..row
        };
        assert!(!row_args(d.path(), &plain).iter().any(|a| a == "--nextest-config"));
    }

    #[test]
    fn positive_control_a_test_that_recorded_not_measured_in_a_passing_run_is_not_a_pass() {
        let d = temp();
        let file = d.path().join("nm.jsonl");
        let rec = paddock_env::not_measured::Record {
            test: "t::needs_a_browser".into(),
            package: "p".into(),
            reason: "no browser".into(),
            next: "install it".into(),
        };
        std::fs::write(&file, format!("{}\n", rec.line())).unwrap();
        let e = ended_from(Some(0), &file, "");
        assert!(
            matches!(verdict_of(&e), Verdict::NotMeasured(w) if w.contains("p t::needs_a_browser")),
            "{e:?}"
        );
        // The control: the same exit with no record is a pass, and an absent file is a clean read.
        assert_eq!(verdict_of(&ended_from(Some(0), &d.path().join("absent"), "")), Verdict::Passed);
    }

    #[test]
    fn a_not_measured_file_that_cannot_be_read_is_not_a_pass() {
        let d = temp();
        // A directory where the file should be: it exists and cannot be read.
        let e = ended_from(Some(0), d.path(), "");
        assert!(
            matches!(verdict_of(&e), Verdict::NotMeasured(w) if w.contains("cannot be read")),
            "{e:?}"
        );
    }

    #[test]
    fn a_failure_of_flaky_tests_alone_is_not_measured_so_the_graded_local_row_decides_and_a_real_failure_stays_failed() {
        let d = temp();
        let none = d.path().join("absent");
        let flaky = crate::nextest_log::flaky_only_log("nxflaky", "t::flaky_once");
        assert!(matches!(verdict_of(&ended_from(Some(100), &none, &flaky)), Verdict::NotMeasured(_)));
        let real = flaky.replace(
            "PASS [   0.063s] (1/2) nxflaky t::passes",
            "FAIL [   0.063s] (1/2) nxflaky t::passes",
        );
        assert_ne!(real, flaky);
        assert!(matches!(verdict_of(&ended_from(Some(100), &none, &real)), Verdict::Failed(_)));
        assert!(matches!(
            verdict_of(&ended_from(Some(101), &none, "no nextest run here")),
            Verdict::Failed(_)
        ));
    }

    #[test]
    fn a_row_printed_twice_keeps_its_last_line() {
        let log = format!(
            "{}\n{}\n",
            verdict_line("r", &Verdict::NotMeasured("yielded to run 5".into())),
            verdict_line("r", &Verdict::Passed)
        );
        assert_eq!(parse_log(&log), vec![("r".to_string(), Verdict::Passed)]);
    }
}
