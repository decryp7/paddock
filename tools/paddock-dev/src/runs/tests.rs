// ci-runs-reader: the tests serve recorded runs through the one Gitea reader to draw their timeline; no pass/fail verdict on a commit
//! Tests of the run timeline: the core names nothing outside itself, the trace file has the documented shape, every phase without
//! data is drawn as "not measured" with its length, and a recorded run goes through the real reader to a file.

use super::adapt_ci::{Landing, collect, timeline};
use super::landing_events::{self, LandingSpan};
use super::model::{Measure, Span, Timeline, human};
use super::trace::{how_to_open, to_trace_json};
use crate::ci_runs::client::{Client, JobTimes, RunTimes, StepTimes};
use crate::ci_runs::testutil::Fake;
use serde_json::Value;
use std::path::PathBuf;

/// Words that must not stand in the generic core: a project, a host, a CI product, or a path outside the folder.
const FORBIDDEN: &[&str] = &["paddock", "gitea", "github", "decryp", "localhost", "crate::", "ci_runs", "./dev"];

/// The forbidden words a text holds.
fn names_in(text: &str) -> Vec<&'static str> {
    let low = text.to_ascii_lowercase();
    FORBIDDEN.iter().copied().filter(|w| low.contains(w)).collect()
}

#[test]
fn the_generic_core_names_no_project_host_or_outside_module() {
    let core = [
        ("model.rs", include_str!("model.rs")),
        ("schedule.rs", include_str!("schedule.rs")),
        ("run_settings.rs", include_str!("../run_settings.rs")),
        ("trace.rs", include_str!("trace.rs")),
        ("worklog.rs", include_str!("worklog.rs")),
    ];
    for (file, text) in core {
        assert_eq!(names_in(text), Vec::<&str>::new(), "{file} names something outside the core");
    }
}

#[test]
fn the_name_check_sees_a_planted_name() {
    // Positive control: the check must go red when a name is planted.
    assert_eq!(
        names_in("use crate::ci_runs::x; // a Gitea job"),
        vec!["gitea", "crate::", "ci_runs"]
    );
}

fn events(text: &str) -> Vec<Value> {
    serde_json::from_str::<Value>(text).unwrap().as_array().unwrap().clone()
}

#[test]
fn the_trace_is_an_array_of_complete_events_and_names_for_groups_and_lanes() {
    let mut t = Timeline::new("a run");
    t.push(Span::measured("job a", "steps", "build", 1_000_000, 3_500_000).with_outcome("success"));
    t.push(Span::measured("job b", "steps", "test", 2_000_000, 2_500_000));
    let v = events(&to_trace_json(&t));
    let x: Vec<&Value> = v.iter().filter(|e| e["ph"] == "X").collect();
    assert_eq!(x.len(), 2);
    assert_eq!(
        (x[0]["ts"].as_i64(), x[0]["dur"].as_i64()),
        (Some(1_000_000), Some(2_500_000)),
        "microseconds"
    );
    assert_eq!(x[0]["args"]["outcome"], "success");
    // Source and parent travel in the attributes, so another source needs no new format.
    let mut t2 = Timeline::new("r");
    let parent = t2.push(Span::measured("g", "l", "p", 0, 2));
    t2.push(Span::measured("g", "l", "n", 0, 1).with_source("shim").with_parent(parent));
    let x2 = events(&to_trace_json(&t2))
        .into_iter()
        .find(|e| e["ph"] == "X" && e["name"] == "n")
        .unwrap();
    assert_eq!(
        (
            x2["args"]["source"].as_str(),
            x2["args"]["parent"].as_u64(),
            x2["args"]["id"].as_u64()
        ),
        (Some("shim"), Some(parent as u64), Some(2))
    );
    assert_ne!(x[0]["pid"], x[1]["pid"], "two groups, two tracks");
    let names: Vec<&str> = v
        .iter()
        .filter(|e| e["ph"] == "M")
        .filter_map(|e| e["args"]["name"].as_str())
        .collect();
    for want in ["a run", "job a", "job b", "steps"] {
        assert!(names.contains(&want), "{want} in {names:?}");
    }
}

#[test]
fn a_phase_without_data_is_a_slice_named_not_measured_with_its_length_and_reason() {
    let mut t = Timeline::new("r");
    t.push(Span::not_measured(
        "g",
        "l",
        "queue",
        0,
        90_000_000,
        "the server sent no created time",
    ));
    let v = events(&to_trace_json(&t));
    let x = v.iter().find(|e| e["ph"] == "X").unwrap();
    assert_eq!(x["name"], "not measured: queue");
    assert_eq!(x["cat"], "not-measured");
    assert_eq!(x["dur"], 90_000_000);
    assert_eq!(x["args"]["length"], "1m30s");
    assert_eq!(x["args"]["not measured because"], "the server sent no created time");
}

#[test]
fn how_to_open_names_the_viewer_and_opens_nothing() {
    let line = how_to_open("/tmp/x.json");
    assert!(
        line.contains("https://ui.perfetto.dev") && line.contains("/tmp/x.json") && line.contains("uploads nothing"),
        "{line}"
    );
}

#[test]
fn lengths_are_written_for_a_person() {
    assert_eq!(human(300_000), "0.3s");
    assert_eq!(human(125_000_000), "2m05s");
    assert_eq!(human(3_723_000_000), "1h02m03s");
}

fn step(name: &str, a: Option<i64>, b: Option<i64>, c: &str) -> StepTimes {
    StepTimes {
        name: name.into(),
        conclusion: c.into(),
        started: a,
        completed: b,
    }
}

fn run() -> RunTimes {
    RunTimes {
        id: 7,
        title: "t".into(),
        status: "completed".into(),
        conclusion: "success".into(),
        created: Some(0),
        started: Some(10_000_000),
        completed: Some(100_000_000),
        ..RunTimes::default()
    }
}

fn job(created: Option<i64>, steps: Vec<StepTimes>) -> JobTimes {
    JobTimes {
        id: 1,
        name: "build".into(),
        status: "completed".into(),
        conclusion: "success".into(),
        created,
        started: Some(20_000_000),
        completed: Some(60_000_000),
        steps,
        ..JobTimes::default()
    }
}

/// The timeline with no landing found, read at 1000 s.
fn tl(run: &RunTimes, jobs: &[JobTimes]) -> Timeline {
    timeline(run, jobs, Landing::NotFound("none in this test".into()), NOW)
}

/// The reading time of the tests: 1000 s after the epoch.
const NOW: i64 = 1_000_000_000;

fn of<'a>(t: &'a Timeline, group: &str, lane: &str) -> Vec<&'a Span> {
    t.spans.iter().filter(|s| s.group == group && s.lane == lane).collect()
}

#[test]
fn a_job_without_a_created_time_has_its_queue_drawn_as_not_measured_with_a_length() {
    let t = tl(&run(), &[job(None, vec![step("a", Some(20_000_000), Some(60_000_000), "success")])]);
    let q = of(&t, "build", "queue");
    assert_eq!(q.len(), 1);
    assert!(
        matches!(&q[0].measure, Measure::NotMeasured(r) if r.contains("no created time")),
        "{:?}",
        q[0]
    );
    assert_eq!(q[0].duration(), 10_000_000, "from the run's start to the job's start");
    // Control: with a created time the same phase is measured.
    let t = tl(&run(), &[job(Some(12_000_000), vec![])]);
    assert!(of(&t, "build", "queue")[0].is_measured());
    assert_eq!(of(&t, "build", "queue")[0].duration(), 8_000_000);
}

#[test]
fn a_step_without_times_and_the_stretches_no_step_covers_are_never_a_silent_gap() {
    let steps = vec![
        step("one", Some(20_000_000), Some(30_000_000), "success"),
        step("two", None, None, "failure"),
        step("three", Some(45_000_000), Some(50_000_000), "success"),
    ];
    let t = tl(&run(), &[job(Some(12_000_000), steps)]);
    let s = of(&t, "build", "steps");
    let two = s.iter().find(|x| x.name == "two").unwrap();
    assert!(!two.is_measured());
    assert_eq!((two.start, two.end), (30_000_000, 45_000_000), "the length the neighbours leave");
    let after = s.iter().filter(|x| x.name == "no step covers this time").collect::<Vec<_>>();
    assert_eq!(after.len(), 1, "the 10 s after the last step, up to the job's end: {s:?}");
    assert_eq!(after[0].duration(), 10_000_000);
}

#[test]
fn a_skipped_step_is_a_point_and_a_short_hand_over_is_no_gap() {
    let steps = vec![
        step("skipped", None, None, "skipped"),
        step("one", Some(21_000_000), Some(60_000_000), "success"),
    ];
    let t = tl(&run(), &[job(Some(12_000_000), steps)]);
    let s = of(&t, "build", "steps");
    assert!(s[0].is_measured() && s[0].duration() == 0 && s[0].outcome.as_deref() == Some("skipped"));
    assert!(s.iter().all(|x| x.is_measured()), "a 1 s hand-over is not drawn: {s:?}");
}

#[test]
fn a_run_with_no_created_time_draws_its_first_phase_as_not_measured() {
    let mut r = run();
    r.created = None;
    let t = tl(&r, &[]);
    let first = of(&t, "run 7", "run").into_iter().find(|s| s.name == "created to started").unwrap();
    assert!(!first.is_measured());
}

#[test]
fn a_landing_start_without_an_end_is_not_measured_and_runs_to_the_last_event() {
    let spans = vec![
        LandingSpan {
            step: "dispatch".into(),
            branch: "b".into(),
            start: 1,
            end: Some(5),
            outcome: Some("ok".into()),
            on_run: None,
            detail: None,
        },
        LandingSpan {
            step: "wait".into(),
            branch: "b".into(),
            start: 5,
            end: None,
            outcome: None,
            on_run: None,
            detail: None,
        },
    ];
    let t = timeline(
        &run(),
        &[],
        Landing::Found {
            spans: &spans,
            last: Some(40),
            damaged: 0,
        },
        NOW,
    );
    let l = of(&t, "landing", "phases");
    assert!(l[0].is_measured() && l[0].outcome.as_deref() == Some("ok"));
    assert!(!l[1].is_measured() && l[1].end == 40, "{:?}", l[1]);
}

#[test]
fn an_event_file_gives_its_steps_and_is_found_by_the_run_it_waited_on() {
    let text = [
        r#"{"@t":"2026-12-20T10:00:00.000000Z","Event":"start","SpanId":"x.1","Step":"dispatch","Branch":"b"}"#,
        r#"{"@t":"2026-12-20T10:00:02.000000Z","Event":"end","SpanId":"x.1","Step":"dispatch","Outcome":"ok","Detail":"Red { run: 7 }"}"#,
        r#"{"@t":"2026-12-20T10:00:03.000000Z","Event":"run","Branch":"b","Run":11206}"#,
        r#"{"@t":"2026-12-20T10:00:04.000000Z","Event":"start","SpanId":"x.2","Step":"wait","Branch":"b"}"#,
        "not json",
    ]
    .join("\n");
    let landing_events::Steps { spans, last, damaged, .. } = landing_events::parse(&text);
    assert_eq!(damaged, 1);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].end.unwrap() - spans[0].start, 2_000_000);
    assert_eq!(spans[0].detail.as_deref(), Some("Red { run: 7 }"));
    assert!(spans[1].end.is_none() && spans[1].detail.is_none());
    assert_eq!(last, Some(spans[1].start));
    assert!(landing_events::names_run(&text, 11206) && !landing_events::names_run(&text, 11207));
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("land-1")).unwrap();
    std::fs::write(dir.path().join("land-1").join("events.clef"), &text).unwrap();
    assert!(landing_events::find(dir.path(), 11206).unwrap().is_some());
    // "None names it" only when every line of every file was read.
    let why = landing_events::find(dir.path(), 5).unwrap_err();
    assert!(why.starts_with("1 of its lines in ") && why.contains("land-1"), "{why}");
    std::fs::write(dir.path().join("land-1").join("events.clef"), text.replace("not json", "")).unwrap();
    std::fs::create_dir(dir.path().join("a-dry-run")).unwrap();
    std::fs::write(dir.path().join("a-file"), "").unwrap();
    assert_eq!(landing_events::find(dir.path(), 5), Ok(None));
    assert_eq!(landing_events::find(&dir.path().join("never"), 5), Ok(None));
    std::fs::create_dir_all(dir.path().join("land-2").join("events.clef")).unwrap();
    let why = landing_events::find(dir.path(), 5).unwrap_err();
    assert!(why.contains("land-2") && why.contains("cannot be read"), "{why}");
    assert!(
        landing_events::find(dir.path(), 11206).unwrap().is_some(),
        "the one that names it is the answer"
    );
}

#[test]
fn each_branch_of_a_landing_has_one_answer() {
    use landing_events::{STOPPED, Standing, Steps, standings};
    let span = |branch: &str| LandingSpan {
        step: "wait".into(),
        branch: branch.into(),
        start: 0,
        end: Some(1),
        outcome: Some("ok".into()),
        on_run: None,
        detail: None,
    };
    let steps = |over: &[(&str, &str)], damaged| Steps {
        spans: ["a b", "a", "b", "a", ""].map(span).to_vec(),
        last: Some(1),
        over: over.iter().map(|(b, how)| (b.to_string(), how.to_string())).collect(),
        damaged,
    };
    let over = |how: &str| Standing::Over(how.into());
    let unknown = |why: &str| Standing::NotKnown(why.into());
    let gone = "2 lines of its events cannot be read";
    let nobody = "whether it still runs is not known: ps";
    // What the events say is over, what the record has, how many lines are damaged, whether the landing runs, and the answers for a and b.
    type Case<'a> = (
        &'a [(&'a str, &'a str)],
        &'a [(&'a str, &'a str)],
        usize,
        Result<bool, &'a str>,
        [Standing; 2],
    );
    let cases: [Case<'_>; 13] = [
        (&[], &[], 0, Ok(false), [Standing::NoEnd, Standing::NoEnd]),
        (&[], &[], 0, Ok(true), [Standing::Runs, Standing::Runs]),
        (&[], &[], 0, Err("ps"), [unknown(nobody), unknown(nobody)]),
        (&[], &[], 2, Ok(false), [unknown(gone), unknown(gone)]),
        (&[], &[], 2, Ok(true), [Standing::Runs, Standing::Runs]),
        (&[], &[("a", "landed")], 0, Ok(false), [over("landed"), Standing::NoEnd]),
        (&[], &[("a", "landed")], 0, Ok(true), [over("landed"), Standing::Runs]),
        (&[], &[("a", "landed")], 2, Ok(false), [over("landed"), unknown(gone)]),
        (
            &[],
            &[("a", "skipped"), ("b", STOPPED)],
            0,
            Ok(false),
            [over("skipped"), over(STOPPED)],
        ),
        (&[], &[("a", STOPPED)], 0, Ok(false), [over(STOPPED), Standing::NotStarted]),
        (&[("a", STOPPED)], &[], 2, Err("ps"), [over(STOPPED), Standing::NotStarted]),
        (
            &[("a", "already landed")],
            &[],
            0,
            Ok(false),
            [over("already landed"), Standing::NoEnd],
        ),
        (
            &[("a", "already landed")],
            &[("b", "landed")],
            0,
            Ok(true),
            [over("already landed"), over("landed")],
        ),
    ];
    for (said, recorded, damaged, runs, want) in cases {
        let got = standings(&steps(said, damaged), recorded, runs);
        let want: Vec<_> = ["a", "b"].map(String::from).into_iter().zip(want).collect();
        assert_eq!(got, want, "{said:?} {recorded:?} {damaged} {runs:?}");
    }
}

/// The step that tries the whole queue is often all that a stopped queue says of its later branches, as on 22 December 2026 and on
/// 2 January 2027. Each name comes once, in the order of the queue.
#[test]
fn a_branch_that_only_the_try_of_the_queue_names_is_there() {
    use landing_events::{STOPPED, Standing, Steps, standings};
    let span = |step: &str, branch: &str| LandingSpan {
        step: step.into(),
        branch: branch.into(),
        start: 0,
        end: Some(1),
        outcome: Some("ok".into()),
        on_run: None,
        detail: None,
    };
    let queue = span("preflight", "fix/a fix/b fix/c");
    let got = |spans: &[LandingSpan], over: &[(&str, &str)], runs| {
        let steps = Steps {
            spans: spans.to_vec(),
            last: Some(1),
            over: over.iter().map(|(b, how)| (b.to_string(), how.to_string())).collect(),
            damaged: 0,
        };
        standings(&steps, &[], Ok(runs))
    };
    let all = |a, b, c| vec![("fix/a".to_string(), a), ("fix/b".to_string(), b), ("fix/c".to_string(), c)];
    let over = |how: &str| Standing::Over(how.into());
    use Standing::{NoEnd, NotStarted, Runs};
    assert_eq!(got(std::slice::from_ref(&queue), &[], true), all(Runs, Runs, Runs));
    assert_eq!(got(std::slice::from_ref(&queue), &[], false), all(NoEnd, NoEnd, NoEnd));
    let stopped = [queue, span("wait", "fix/b"), span("wait", "fix/a")];
    assert_eq!(
        got(&stopped, &[("fix/b", STOPPED), ("fix/a", "landed")], false),
        all(over("landed"), over(STOPPED), NotStarted)
    );
}

/// A landing file that cannot be read is no proof that no landing waited: the timeline says which one it is.
#[test]
fn a_landing_file_that_cannot_be_read_is_named_in_the_timeline() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/green-full-v3");
    let land = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(land.path().join("land-9").join("events.clef")).unwrap();
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    let said = to_trace_json(&collect(&mut client, 9180, Some(land.path()), NOW).unwrap());
    assert!(
        said.contains("whether a landing waited for this run is not known") && said.contains("land-9"),
        "{said}"
    );
}

/// A landing that was ended while it wrote has its steps in the timeline, and beside them that there may have been more.
#[test]
fn a_landing_with_a_torn_line_is_not_drawn_as_whole() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/green-full-v3");
    let land = tempfile::tempdir().unwrap();
    let file = land.path().join("land-9").join("events.clef");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    let whole = concat!(
        r#"{"@t":"2026-12-20T10:00:01Z","Event":"start","EventId":"a","Step":"wait","Branch":"b"}"#,
        "\n",
        r#"{"@t":"2026-12-20T10:00:02Z","Event":"run","Branch":"b","Run":9180}"#,
        "\n"
    );
    let drawn = |text: String| {
        std::fs::write(&file, text).unwrap();
        let mut fake = Fake::from_dir(&dir, "example/paddock");
        let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
        to_trace_json(&collect(&mut client, 9180, Some(land.path()), NOW).unwrap())
    };
    let torn = "whether the landing did more is not known: 1 line of its events cannot be read";
    let said = drawn(format!("{whole}{{\"@t\""));
    assert!(said.contains("wait (b)") && said.contains(torn), "{said}");
    assert!(!drawn(whole.into()).contains("cannot be read"));
}

/// A recorded run through the real reader (`Client` over recorded replies, no network) to the trace file.
#[test]
fn a_recorded_run_goes_through_the_client_to_a_trace_with_every_job_and_step() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/green-full-v3");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    let t = collect(&mut client, 9180, None, NOW).unwrap();
    let jobs: Vec<Value> = serde_json::from_slice::<Value>(&std::fs::read(dir.join("jobs-9180.json")).unwrap()).unwrap()["jobs"]
        .as_array()
        .unwrap()
        .clone();
    for j in &jobs {
        let name = j["name"].as_str().unwrap();
        if j["conclusion"] == "skipped"
            && j["started_at"]
                .as_str()
                .is_none_or(|t| t.starts_with("0001") || t.starts_with("1970"))
        {
            assert_eq!(of(&t, name, "job").len(), 1, "{name}: a skipped job is one point");
            continue;
        }
        assert_eq!(of(&t, name, "queue").len(), 1, "{name}: its wait");
        let steps = j["steps"].as_array().unwrap().len();
        let drawn = of(&t, name, "steps")
            .iter()
            .filter(|s| s.name != "no step covers this time")
            .count();
        assert_eq!(drawn, steps, "{name}: every step is drawn");
    }
    assert!(
        of(&t, "run 9180", "run").iter().all(|s| s.is_measured()),
        "the recorded run has all its times"
    );
    let file = to_trace_json(&t);
    assert!(events(&file).iter().filter(|e| e["ph"] == "X").count() >= jobs.len() * 2);
}

#[test]
fn a_run_the_server_does_not_have_is_an_error_naming_it() {
    let mut fake = Fake::default();
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    let e = collect(&mut client, 5, None, NOW).unwrap_err();
    assert!(e.contains("run 5"), "{e}");
}

/// Epoch microseconds of 2026-11-26T13:34:42Z, 13:34:43Z, 13:34:44Z, 13:35:10Z, 13:36:23Z and 13:49:33Z (recorded run 9180).
const T_42: i64 = 1_795_700_082_000_000;
const T_43: i64 = 1_795_700_083_000_000;
const T_44: i64 = 1_795_700_084_000_000;
const T_1510: i64 = 1_795_700_110_000_000;
const T_3623: i64 = 1_795_700_183_000_000;
const T_4933: i64 = 1_795_700_973_000_000;

fn recorded(name: &str, run: u64) -> Timeline {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(name);
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    collect(&mut client, run, None, NOW).unwrap()
}

/// Exact starts and lengths of the run, one job and one step of the recorded run 9180. The run's own times are written with +08:00,
/// the jobs' with Z: the same instant must be the same number.
#[test]
fn the_run_a_job_and_a_step_have_their_exact_start_and_length_and_zones_agree() {
    let t = recorded("green-full-v3", 9180);
    let g = "run 9180";
    let wait = of(&t, g, "run").into_iter().find(|s| s.name == "created to started").unwrap();
    assert_eq!(
        (wait.start, wait.duration()),
        (T_42, 1_000_000),
        "created 21:34:42+08:00 is 13:34:42Z"
    );
    let running = of(&t, g, "run").into_iter().find(|s| s.name == "running").unwrap();
    assert_eq!(
        (running.start, running.end),
        (T_43, T_4933),
        "started 21:34:43+08:00, ended 21:49:33+08:00"
    );
    let plan = "plan (affected projects)";
    let queue = of(&t, plan, "queue");
    assert_eq!(
        (queue[0].start, queue[0].duration()),
        (T_42, 1_000_000),
        "the job's created and started are Z times"
    );
    let job = of(&t, plan, "job");
    assert_eq!((job[0].start, job[0].end), (T_43, T_3623));
    let checkout = of(&t, plan, "steps")
        .into_iter()
        .find(|s| s.name == "Run actions/checkout@v4")
        .unwrap();
    assert_eq!((checkout.start, checkout.end), (T_44, T_1510));
}

/// A rerun (run 9280, attempt 2): its jobs keep the times of the attempt that ran them, which are before this attempt's created time.
#[test]
fn a_rerun_is_drawn_with_no_wait_and_no_time_that_runs_backwards() {
    let t = recorded("failing-step-rerun", 9280);
    assert!(t.title.contains("(attempt 2)"), "{}", t.title);
    let first = of(&t, "run 9280", "run")
        .into_iter()
        .find(|s| s.name.starts_with("created to"))
        .unwrap();
    assert!(
        !first.is_measured() && first.name == "created to start of this attempt",
        "{first:?}"
    );
    let q = of(&t, "plan (affected projects)", "queue");
    assert!(
        matches!(&q[0].measure, Measure::NotMeasured(r) if r.contains("carried over from an earlier attempt")),
        "{:?}",
        q[0]
    );
    assert!(t.spans.iter().all(|s| s.end >= s.start), "no span runs backwards");
    assert!(
        t.spans
            .iter()
            .filter(|s| s.is_measured() && s.lane == "queue")
            .all(|s| s.duration() < 1_800 * 1_000_000),
        "no measured wait is the false gap of 2200 s that the first attempt left"
    );
}

fn plain(name: &str, status: &str, conclusion: &str, created: Option<i64>, completed: Option<i64>) -> JobTimes {
    JobTimes {
        id: 9,
        name: name.into(),
        status: status.into(),
        conclusion: conclusion.into(),
        created,
        completed,
        ..JobTimes::default()
    }
}

#[test]
fn a_skipped_job_is_a_point_a_cancelled_one_waited_until_it_ended_and_a_queued_one_waits_until_now() {
    let jobs = [
        plain("skip", "completed", "skipped", Some(5_000_000), Some(5_000_000)),
        plain("cancel", "completed", "cancelled", Some(5_000_000), Some(25_000_000)),
        plain("queued", "queued", "", Some(5_000_000), None),
    ];
    let t = tl(&run(), &jobs);
    let skip = &t.spans.iter().find(|s| s.group == "skip").unwrap();
    assert!(skip.is_measured() && skip.duration() == 0 && skip.name == "skipped" && skip.outcome.as_deref() == Some("skipped"));
    let cancel = &t.spans.iter().find(|s| s.group == "cancel").unwrap();
    assert!(
        cancel.is_measured() && cancel.duration() == 20_000_000 && cancel.outcome.as_deref() == Some("cancelled"),
        "{cancel:?}"
    );
    let queued = &t.spans.iter().find(|s| s.group == "queued").unwrap();
    assert!(
        queued.is_measured() && queued.name == "still waiting" && queued.end == NOW && queued.start == 5_000_000,
        "{queued:?}"
    );
    assert!(
        t.spans
            .iter()
            .filter(|s| matches!(s.group.as_str(), "skip" | "cancel" | "queued"))
            .all(|s| s.name != "waiting for a runner"),
        "no job is said to wait for a runner"
    );
}

#[test]
fn a_landing_that_is_not_found_is_one_span_that_says_so_and_the_file_command_prints_it() {
    let t = tl(&run(), &[]);
    let l = of(&t, "landing", "phases");
    assert_eq!(l.len(), 1);
    assert!(matches!(&l[0].measure, Measure::NotMeasured(r) if r == "none in this test"));
    // Through the reader with no landing folder and with an empty one.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/green-full-v3");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    let empty = tempfile::tempdir().unwrap();
    let t = collect(&mut client, 9180, Some(empty.path()), NOW).unwrap();
    let l = of(&t, "landing", "phases");
    assert!(
        matches!(&l[0].measure, Measure::NotMeasured(r) if r.contains("no kept landing event file")),
        "{l:?}"
    );
}

#[test]
fn an_older_event_file_is_found_by_its_wait_step_and_only_the_branch_of_that_run_is_drawn() {
    let line = |t: &str, e: &str, id: &str, step: &str, branch: &str, what: &str| {
        format!(
            r#"{{"@t":"2026-12-20T10:00:{t}.000000Z","Event":"{e}","SpanId":"{id}","Step":"{step}","Branch":"{branch}","What":"{what}"}}"#
        )
    };
    let text = [
        line("00", "start", "x.1", "fetch", "branch-a", "fetch"),
        line("01", "end", "x.1", "fetch", "branch-a", ""),
        line("02", "start", "x.2", "wait", "branch-a", "wait --ci-run 11205"),
        line("03", "end", "x.2", "wait", "branch-a", ""),
        line("04", "start", "x.3", "fetch", "branch-b", "fetch"),
        line("05", "end", "x.3", "fetch", "branch-b", ""),
        line("06", "start", "x.4", "wait", "branch-b", "wait --ci-run 11206"),
        line("07", "end", "x.4", "wait", "branch-b", ""),
    ]
    .join("\n");
    assert_eq!(landing_events::branch_of_run(&text, 11206).as_deref(), Some("branch-b"));
    assert!(
        landing_events::branch_of_run(&text, 1120).is_none(),
        "an id is matched whole, never as a prefix"
    );
    let spans = landing_events::for_run(&text, 11206).spans;
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert!(spans.iter().all(|s| s.branch == "branch-b"));
    // The newer `Run` event names the branch the same way.
    let newer = format!(
        "{text}\n{}",
        r#"{"@t":"2026-12-20T10:00:08.000000Z","Event":"run","Branch":"branch-c","Run":11300}"#
    );
    assert_eq!(landing_events::branch_of_run(&newer, 11300).as_deref(), Some("branch-c"));
}

#[test]
fn the_run_event_is_the_source_and_the_wait_step_only_a_fallback_for_older_files() {
    let wait = |b: &str| {
        format!(r#"{{"@t":"2026-12-20T10:00:01.000000Z","Event":"start","Step":"wait","Branch":"{b}","What":"wait --ci-run 77"}}"#)
    };
    let run = |b: &str| format!(r#"{{"@t":"2026-12-20T10:00:00.000000Z","Event":"run","Branch":"{b}","Run":77}}"#);
    // Both present and disagreeing: the `Run` event wins, whatever the order of the lines.
    let both = format!("{}\n{}", wait("from-what"), run("from-run"));
    assert_eq!(landing_events::branch_of_run(&both, 77).as_deref(), Some("from-run"));
    // An older file has only the wait step.
    assert_eq!(landing_events::branch_of_run(&wait("old"), 77).as_deref(), Some("old"));
    // Neither names this run.
    assert!(landing_events::branch_of_run(&run("x"), 78).is_none());
}
