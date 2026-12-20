//! Tests of the run timeline: the core names nothing outside itself, the trace file has the documented shape, every phase without
//! data is drawn as "not measured" with its length, and a recorded run goes through the real reader to a file.

use super::adapt_ci::{collect, timeline};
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
    for (file, text) in [("model.rs", include_str!("model.rs")), ("trace.rs", include_str!("trace.rs"))] {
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
    t2.push(Span::measured("g", "l", "n", 0, 1).with_source("shim").with_parent("step"));
    let x2 = events(&to_trace_json(&t2)).into_iter().find(|e| e["ph"] == "X").unwrap();
    assert_eq!(
        (x2["args"]["source"].as_str(), x2["args"]["parent"].as_str()),
        (Some("shim"), Some("step"))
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

fn of<'a>(t: &'a Timeline, group: &str, lane: &str) -> Vec<&'a Span> {
    t.spans.iter().filter(|s| s.group == group && s.lane == lane).collect()
}

#[test]
fn a_job_without_a_created_time_has_its_queue_drawn_as_not_measured_with_a_length() {
    let t = timeline(
        &run(),
        &[job(None, vec![step("a", Some(20_000_000), Some(60_000_000), "success")])],
        None,
    );
    let q = of(&t, "build", "queue");
    assert_eq!(q.len(), 1);
    assert!(
        matches!(&q[0].measure, Measure::NotMeasured(r) if r.contains("no created time")),
        "{:?}",
        q[0]
    );
    assert_eq!(q[0].duration(), 10_000_000, "from the run's start to the job's start");
    // Control: with a created time the same phase is measured.
    let t = timeline(&run(), &[job(Some(12_000_000), vec![])], None);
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
    let t = timeline(&run(), &[job(Some(12_000_000), steps)], None);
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
    let t = timeline(&run(), &[job(Some(12_000_000), steps)], None);
    let s = of(&t, "build", "steps");
    assert!(s[0].is_measured() && s[0].duration() == 0 && s[0].outcome.as_deref() == Some("skipped"));
    assert!(s.iter().all(|x| x.is_measured()), "a 1 s hand-over is not drawn: {s:?}");
}

#[test]
fn a_run_with_no_created_time_draws_its_first_phase_as_not_measured() {
    let mut r = run();
    r.created = None;
    let t = timeline(&r, &[], None);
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
        },
        LandingSpan {
            step: "wait".into(),
            branch: "b".into(),
            start: 5,
            end: None,
            outcome: None,
        },
    ];
    let t = timeline(&run(), &[], Some((&spans, Some(40))));
    let l = of(&t, "landing", "phases");
    assert!(l[0].is_measured() && l[0].outcome.as_deref() == Some("ok"));
    assert!(!l[1].is_measured() && l[1].end == 40, "{:?}", l[1]);
}

#[test]
fn an_event_file_gives_its_steps_and_is_found_by_the_run_it_waited_on() {
    let text = [
        r#"{"@t":"2026-12-20T10:00:00.000000Z","Event":"start","EventId":"x.1","Step":"dispatch","Branch":"b"}"#,
        r#"{"@t":"2026-12-20T10:00:02.000000Z","Event":"end","EventId":"x.1","Step":"dispatch","Outcome":"ok"}"#,
        r#"{"@t":"2026-12-20T10:00:03.000000Z","Event":"run","Branch":"b","Run":11206}"#,
        r#"{"@t":"2026-12-20T10:00:04.000000Z","Event":"start","EventId":"x.2","Step":"wait","Branch":"b"}"#,
        "not json",
    ]
    .join("\n");
    let (spans, last) = landing_events::parse(&text);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].end.unwrap() - spans[0].start, 2_000_000);
    assert!(spans[1].end.is_none());
    assert_eq!(last, Some(spans[1].start));
    assert!(landing_events::names_run(&text, 11206) && !landing_events::names_run(&text, 11207));
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("land-1")).unwrap();
    std::fs::write(dir.path().join("land-1").join("events.clef"), &text).unwrap();
    assert!(landing_events::find(dir.path(), 11206).is_some());
    assert!(landing_events::find(dir.path(), 5).is_none());
}

/// A recorded run through the real reader (`Client` over recorded replies, no network) to the trace file.
#[test]
fn a_recorded_run_goes_through_the_client_to_a_trace_with_every_job_and_step() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/green-full-v3");
    let mut fake = Fake::from_dir(&dir, "example/paddock");
    let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
    let t = collect(&mut client, 9180, None).unwrap();
    let jobs: Vec<Value> = serde_json::from_slice::<Value>(&std::fs::read(dir.join("jobs-9180.json")).unwrap()).unwrap()["jobs"]
        .as_array()
        .unwrap()
        .clone();
    for j in &jobs {
        let name = j["name"].as_str().unwrap();
        assert_eq!(of(&t, name, "queue").len(), 1, "{name}: its wait for a runner");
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
    let e = collect(&mut client, 5, None).unwrap_err();
    assert!(e.contains("run 5"), "{e}");
}
