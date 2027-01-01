// ci-runs-reader: the tests serve an invented run through the one Gitea reader; no pass/fail verdict on a commit
//! `runs log` on one invented run: a red job with a program record, a green one, a cancelled one and a skipped one.

use super::log::{
    Asked, Follow, Landing, Stopped, errors, follow, landing, lines, machines_at_red, programs_of, red_jobs, red_of, warnings_of,
};
use crate::ci_runs::client::Client;
use crate::ci_runs::job_record::{StepsArgs, WriteArgs, steps_for, write_for};
use crate::ci_runs::testutil::{Fake, zip_of_all};
use paddock_cli::outcome::Measured;
use paddock_proc::{ProcessId, StartTime};
use paddock_run::capture::{Keep, RunEnd, RunLog};
use paddock_run::programs::read::RunRecord;
use paddock_run::programs::{
    About, DiskAnswer, End, Event, Host, Hundredths, Id, Judge, Left, Line, Looks, Outcome, Place, Program, Room, Sample, Span, Start,
    Title, Unread, Used, Version, Work,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const SERVER: &str = "https://gitea.invalid";
const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
const RUN: u64 = 7;
/// 2026-12-23T10:00:00Z.
const START: u64 = 1_798_020_000_000_000;

const RED_LOG: &str = "\
2026-12-23T10:00:05.0000000Z ::error::a passing control prints this
2026-12-23T10:00:55.0000000Z ::group::Run cargo build --locked
2026-12-23T10:01:00.0000000Z building
2026-12-23T10:01:30.0000000Z error[E0425]: cannot find value `x` in this scope
a line without a time
2026-12-23T10:02:00.0000000Z ##[error]Process completed with exit code 101.
";

fn job(id: u64, name: &str, conclusion: &str, steps: Value) -> Value {
    let ended = !conclusion.is_empty();
    json!({
        "id": id, "run_id": RUN, "name": name, "runner_id": 3, "runner_name": "a-runner", "conclusion": conclusion,
        "status": if ended { "completed" } else { "in_progress" },
        "started_at": "2026-12-23T10:00:00Z", "completed_at": if ended { json!("2026-12-23T10:02:10Z") } else { Value::Null }, "steps": steps,
    })
}

fn step(name: &str, conclusion: &str, from: &str, to: &str) -> Value {
    let ended = !conclusion.is_empty();
    json!({
        "name": name, "conclusion": conclusion, "status": if ended { "completed" } else { "in_progress" },
        "started_at": format!("2026-12-23T{from}Z"), "completed_at": if ended { json!(format!("2026-12-23T{to}Z")) } else { Value::Null },
    })
}

fn serve(f: &mut Fake, conclusion: &str, jobs: &[Value]) {
    f.json(
        &format!("{API}/runs/{RUN}"),
        json!({
            "id": RUN, "path": "ci.yml@refs/heads/x", "run_attempt": 1, "conclusion": conclusion,
            "status": if conclusion.is_empty() { "in_progress" } else { "completed" },
        }),
    );
    f.json(
        &format!("{API}/runs/{RUN}/jobs?limit=50&page=1"),
        json!({"total_count": jobs.len(), "jobs": jobs}),
    );
}

fn red_run() -> Fake {
    let mut f = Fake::default();
    let red = json!([
        step("Lint", "success", "10:00:01", "10:00:30"),
        step("Build", "failure", "10:00:50", "10:02:01")
    ]);
    let jobs = [
        job(1, "crate (linux)", "failure", red),
        job(2, "docs", "success", json!([step("Check", "success", "10:00:01", "10:00:30")])),
        job(3, "crate (windows)", "cancelled", json!([])),
        job(4, "apps", "skipped", json!([])),
    ];
    serve(&mut f, "failure", &jobs);
    f.log(1, RED_LOG);
    f.log(2, "2026-12-23T10:01:10.0000000Z fine\n");
    let own = json!({
        "version": 1, "job": "crate (linux)", "run": RUN, "attempt": 1, "status": "failure", "steps": [], "ended": "2026-12-23T10:02:01Z",
        "metrics": {"cache_hits": 3, "cache_misses": 1, "oom_kill": 1, "tools": {"cargo": "1.100.0", "node": "v24.0.0"}, "caches": {"npm": "found"}},
    });
    let zip = zip_of_all(
        &[("record.json", own.to_string().as_bytes()), (&file_name(), record(None).as_bytes())],
        true,
    );
    f.artifact(
        &format!("{API}/runs/{RUN}"),
        json!({"id": 90, "name": "job-record-crate-linux-a1", "expired": false}),
    );
    f.zip(&format!("{API}/artifacts/90/zip"), zip);
    f
}

/// The green job "docs" has a record on the list, so that whoever reads it can be seen.
fn docs_sent_a_record(f: &mut Fake) {
    f.artifact(
        &format!("{API}/runs/{RUN}"),
        json!({"id": 91, "name": "job-record-docs-a1", "expired": false}),
    );
}

/// The server's list of failed jobs, of earlier runs: the run, the job's name and its log.
fn earlier(f: &mut Fake, of: &[(u64, &str, &str)]) {
    let steps = json!([step("Build", "failure", "10:00:50", "10:02:01")]);
    let mut jobs = Vec::new();
    for (run, name, log) in of {
        let mut j = job(100 + run, name, "failure", steps.clone());
        j["run_id"] = json!(run);
        j["created_at"] = json!("2026-12-22T10:00:00Z");
        jobs.push(j);
        f.log(100 + run, log);
    }
    f.json(
        &format!("{API}/jobs?status=failure&limit=50&page=1"),
        json!({"total_count": jobs.len(), "jobs": jobs}),
    );
}

fn process(pid: u32) -> ProcessId {
    ProcessId::new(pid, StartTime::from_micros(START + u64::from(pid)))
}

fn step_span() -> Span {
    Span::step(process(10), 1)
}

fn file_name() -> String {
    format!("ci-7-1-crate/programs-{}.clef", step_span().as_str())
}

pub(super) fn end(left: Left, outcome: Outcome, ms: u64, cpu: Result<u64, Unread>) -> End {
    End {
        left,
        outcome,
        duration_ms: ms,
        used: Used {
            cpu_ms: cpu,
            idle_ms: Ok(1500),
            peak_bytes: Ok(2 << 30),
            read_bytes: Ok(0),
            written_bytes: Ok(0),
            output_bytes: Ok(0),
            longest_quiet_ms: Ok(61_000),
            last_sign: Err(Unread::Gone),
        },
        looks: Looks { taken: 5, not_measured: 0 },
        judge: Judge {
            found: Err(Unread::SwitchedOff),
            due: 0,
            looks: 0,
            not_measured: 0,
        },
    }
}

fn about() -> About {
    About {
        session: None,
        purpose: Title::new("landing"),
        repeats: Id::new("ci-6"),
        commit: Version::new(&"5a".repeat(20)),
        host: Some(Host {
            os: Version::new("linux-24.04"),
            cores: Ok(16),
            memory_bytes: Ok(64 << 30),
        }),
    }
}

/// The record of the red job's step: cargo, and two compilers below it, of one of which the processor time was not read. Without the lines
/// from `cut` on, when it is given.
fn record(cut: Option<usize>) -> String {
    let place = Place {
        trace: Id::new("ci-7-1-crate").unwrap(),
        span: step_span(),
        parent: None,
        job: Some(Title::given(Some("crate"))),
        step: Title::given(Some("Build")),
    };
    let start = |name: &str, pid: u32| Start {
        program: Program::of(name, |_| true),
        process: process(pid),
    };
    let mut events = vec![(place.clone(), Event::StepStart(start("cargo", 11), Work::Compile, about()))];
    let below = |pid: u32| place.program(process(pid), &place.span);
    for (pid, ms, cpu, left, outcome) in [
        (12, 4000, Ok(3000), Left::Code(0), Outcome::Ok),
        (13, 72_000, Err(Unread::Gone), Left::Code(1), Outcome::Failed),
    ] {
        events.push((below(pid), Event::ProgramStart(start("rustc", pid))));
        events.push((below(pid), Event::ProgramEnd(end(left, outcome, ms, cpu))));
    }
    for (free, disk, threads, answer) in [
        (9, Ok(40 << 30), Ok(7), Ok(DiskAnswer::NotYet(12_000_000))),
        (3, Err(Unread::NoLook), Err(Unread::Failed), Err(Unread::NoLook)),
    ] {
        let sample = Sample {
            cores_busy: Ok(Hundredths(100)),
            free_bytes: Ok(free << 30),
            pressure: Err(Unread::NotOffered),
            other_cores: Ok(Hundredths(0)),
            disk_free_bytes: disk,
            step_programs: Ok(3),
            step_threads: threads,
            all_programs: Err(Unread::NotOffered),
            all_threads: Ok(900),
            disk_answer: answer,
        };
        events.push((place.clone(), Event::Sample(sample)));
    }
    let told = crate::facts::reuse("node-modules", "aa", Ok(None)).unwrap();
    events.push((place.clone(), Event::Fact(told)));
    events.push((
        place.clone(),
        Event::StepEnd(end(Left::Code(101), Outcome::Failed, 71_000, Ok(65_000))),
    ));
    written(events, cut)
}

/// The lines of a step's record as the launcher writes them, without those from `cut` on.
fn written(events: Vec<(Place, Event)>, cut: Option<usize>) -> String {
    let place = events[0].0.clone();
    let mut room = Room::default();
    let mut text = Vec::new();
    for (place, event) in events {
        let line = Line { at: START, place, event };
        assert!(room.takes(&line, &line.text()));
        text.push(line.text());
    }
    let last = Line {
        at: START,
        place,
        event: room.end(),
    };
    text.push(last.text());
    text.truncate(cut.unwrap_or(text.len()));
    text.join("\n") + "\n"
}

/// A step with these programs: its own pid, their names, pids, parents (0: the step) and processor times in seconds; it used `cpu` seconds.
fn step_of(own: u32, parent: Option<Span>, programs: &[(&str, u32, u32, u64)], cpu: Result<u64, Unread>) -> (String, String) {
    let place = Place {
        trace: Id::new("ci-7-1-crate").unwrap(),
        span: Span::step(process(own), 1),
        parent,
        job: Some(Title::given(Some("crate"))),
        step: Title::given(Some("Build")),
    };
    let start = |name: &str, pid: u32| Start {
        program: Program::of(name, |_| true),
        process: process(pid),
    };
    let mut events = vec![(place.clone(), Event::StepStart(start("cargo", own + 1), Work::Compile, about()))];
    for (name, pid, parent, cpu) in programs {
        let parent = if *parent == 0 {
            place.span.clone()
        } else {
            Span::program(process(*parent))
        };
        let place = place.program(process(*pid), &parent);
        events.push((place.clone(), Event::ProgramStart(start(name, *pid))));
        events.push((place, Event::ProgramEnd(end(Left::Code(0), Outcome::Ok, 1000, Ok(cpu * 1000)))));
    }
    let name = format!("programs-{}.clef", place.span.as_str());
    events.push((
        place,
        Event::StepEnd(end(Left::Code(0), Outcome::Ok, 71_000, cpu.map(|s| s * 1000))),
    ));
    (name, written(events, None))
}

/// The processor time that each step's programs of one name show.
fn processor(files: &[(String, String)]) -> Vec<String> {
    let mut run = RunRecord::default();
    for (name, text) in files {
        run.take(Id::new("ci-7-1-crate").as_ref(), name, || Ok(text.clone().into_bytes()));
    }
    let job = super::programs::view(&run);
    let of = |s: &super::programs::StepView| s.used().map(|(name, n, cpu)| format!("{name} {n:?} {cpu:?}")).collect::<Vec<_>>();
    job.steps.iter().flat_map(of).collect()
}

/// A program that took under a second is left out of those with the most time; one whose time nobody knows is not.
#[test]
fn a_program_that_took_under_a_second_is_not_named() {
    let of = |cpu| {
        let mut run = RunRecord::default();
        let (name, text) = step_of(10, None, &[("node", 20, 0, 0), ("sh", 21, 0, 1)], cpu);
        run.take(Id::new("ci-7-1-crate").as_ref(), &name, || Ok(text.into_bytes()));
        super::load::did(&super::programs::view(&run)).programs
    };
    let Measured::Value(all) = of(Ok(5)) else {
        panic!("the record is whole")
    };
    let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["sh"]);
}

/// A program's time holds what it started, so `node` below `node` is in it already, also with another program between them.
#[test]
fn a_program_below_one_of_its_name_is_not_counted_twice() {
    let nested = [("node", 20, 0, 60), ("sh", 21, 20, 50), ("node", 22, 21, 40), ("node", 23, 0, 5)];
    let all = processor(&[step_of(10, None, &nested, Ok(70))]);
    assert_eq!(all, ["node Value(3) Value(65000)", "sh Value(1) Value(50000)"]);
    let circle = processor(&[step_of(10, None, &[("node", 20, 21, 6), ("sh", 21, 20, 5)], Ok(70))]);
    assert_eq!(
        circle,
        ["node Value(1) Value(0)", "sh Value(1) Value(0)"],
        "a damaged record ends too"
    );
}

/// A background server goes on after the program that started it, and its time is in nobody's then.
#[test]
fn a_program_that_outlived_the_one_of_its_name_makes_the_sum_unknown() {
    let server = [
        ("sccache", 20, 0, 1),
        ("sh", 21, 20, 1),
        ("sccache", 22, 21, 100),
        ("node", 23, 0, 5),
    ];
    let [node, sccache, sh] = &processor(&[step_of(10, None, &server, Ok(200))])[..] else {
        panic!("three names")
    };
    assert!(sccache.contains("Value(2) Not") && sccache.contains("went on after"), "{sccache}");
    assert_eq!([node, sh], ["node Value(1) Value(5000)", "sh Value(1) Value(1000)"]);
    let same = processor(&[step_of(10, None, &[("node", 20, 0, 7), ("node", 21, 20, 7)], Ok(7))]);
    assert_eq!(same, ["node Value(2) Value(7000)"], "all of it is in the first one's");
    // The two were read a moment apart: a tenth of the sum is no moment.
    for (below, expected) in [(109, "node Value(2) Value(100000)"), (110, "Not")] {
        let read = processor(&[step_of(10, None, &[("node", 20, 0, 100), ("node", 21, 20, below)], Ok(200))]);
        assert!(read[0].contains(expected), "{below}: {read:?}");
    }
}

/// More than the step used can't be true: the record then says that a program stood beside the one that started it.
#[test]
fn a_time_above_the_steps_own_is_not_known() {
    let beside = [("cargo", 20, 0, 60), ("cargo", 21, 0, 50), ("sh", 22, 0, 70)];
    let [cargo, sh] = &processor(&[step_of(10, None, &beside, Ok(70))])[..] else {
        panic!("two names")
    };
    assert!(
        cargo.contains("Value(2) Not") && cargo.contains("counts some of them twice"),
        "{cargo}"
    );
    assert_eq!(sh, "sh Value(1) Value(70000)");
    let unread = processor(&[step_of(10, None, &beside, Err(Unread::Failed))]);
    assert_eq!(unread[0], "cargo Value(2) Value(110000)", "there is nothing to compare with");
}

/// What a job's steps used is the system's count at each end; a step inside another is in that one's numbers.
#[test]
fn a_step_inside_another_is_said_to_be_inside() {
    let outer = step_of(10, None, &[], Ok(70));
    let inner = step_of(30, Some(Span::step(process(10), 1)), &[], Ok(40));
    let mut run = RunRecord::default();
    for (name, text) in [outer, inner] {
        run.take(Id::new("ci-7-1-crate").as_ref(), &name, || Ok(text.into_bytes()));
    }
    let job = super::programs::view(&run);
    assert_eq!(job.steps.iter().map(|s| s.inside).collect::<Vec<_>>(), [false, true]);
    let own = super::load::did(&job).own;
    assert_eq!(own, Measured::Value(Some(98)), "70 of 71 s");
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, SERVER, "example/paddock", "t")
}

fn wanted(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

/// A script that begins with an empty line has no line to show.
#[test]
fn a_step_without_a_first_line_shows_no_script() {
    let mut f = red_run();
    let shown = |f: &mut Fake| errors(&mut client(f), RUN, &[]).unwrap().1.contains("its script begins with:");
    assert!(shown(&mut f));
    f.log(1, &RED_LOG.replace("cargo build --locked", ""));
    assert!(!shown(&mut f));
}

/// The server's times are whole seconds, so the lines of the steps before and after stand in a step's own time. The line shown is that of the
/// script that left with a code; without the runner's line about it nobody knows which one that is.
#[test]
fn the_script_shown_is_the_one_that_failed_and_not_a_neighbours() {
    let mut f = red_run();
    let shown = |f: &mut Fake, log: &str| {
        f.log(1, log);
        let text = errors(&mut client(f), RUN, &[]).unwrap().1;
        let mut lines = text.lines().filter_map(|l| l.trim().strip_prefix("its script begins with: "));
        lines.next().map(String::from)
    };
    let log = format!(
        "2026-12-23T10:00:50.0000000Z ::group::Run ./before\n{RED_LOG}\
         2026-12-23T10:02:00.5000000Z ::group::Run ./after\n"
    );
    assert_eq!(shown(&mut f, &log).as_deref(), Some("cargo build --locked"));
    let log = log.replace("##[error]Process completed with exit code 101.", "the runner was stopped");
    assert_eq!(shown(&mut f, &log), None);
}

/// A command can print a group that begins as the runner's does. Only the runner's names its shell.
#[test]
fn the_script_shown_is_the_runners_and_not_a_group_that_the_command_printed() {
    let mut f = red_run();
    let own = "::group::Run cargo build --locked\n2026-12-23T10:00:55.1000000Z cargo build --locked\n2026-12-23T10:00:55.2000000Z shell: bash {0}\n\
        2026-12-23T10:00:55.3000000Z ::endgroup::\n2026-12-23T10:00:56.0000000Z ::group::Run of the tests\n2026-12-23T10:00:57.0000000Z ::endgroup::";
    f.log(1, &RED_LOG.replace("::group::Run cargo build --locked", own));
    let (_, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(text.contains("its script begins with: cargo build --locked"), "{text}");
}

/// Many scripts begin with a comment or with `set`: the command is the first line that does something.
#[test]
fn the_line_shown_is_no_comment_and_no_setting_of_the_shell() {
    let mut f = red_run();
    let script = [
        "::group::Run # Why this step is here.",
        "2026-12-23T10:00:55.1000000Z # Why this step is here.",
        "2026-12-23T10:00:55.2000000Z set -euo pipefail",
        "2026-12-23T10:00:55.3000000Z cargo build --locked",
        "2026-12-23T10:00:55.4000000Z shell: bash {0}",
    ]
    .join("\n");
    f.log(1, &RED_LOG.replace("::group::Run cargo build --locked", &script));
    let text = errors(&mut client(&mut f), RUN, &[]).unwrap().1;
    assert!(text.contains("its script begins with: cargo build --locked"), "{text}");
}

#[test]
fn a_red_run_says_its_step_its_error_and_the_program_that_failed() {
    let mut f = red_run();
    earlier(
        &mut f,
        &[
            (4, "crate (macos)", RED_LOG),
            (5, "crate (linux)", "2026-12-23T10:01:30.0000000Z error[E0001]: another\n"),
            (6, "docs", RED_LOG),
        ],
    );
    let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert_eq!(
        text,
        "run 7: 1 of 4 jobs failed, 1 passed, 0 not measured, 0 not known, 1 cancelled, 1 did not run, 0 not finished\n\
         \n\
         crate (linux): step \"Build\" failed\n\
         \x20 error[E0425]: cannot find value `x` in this scope\n\
         \x20 its script begins with: cargo build --locked\n\
         \x20 Seen before, in 1 of 2 earlier failures of this job that were read, from the last 7 days: run 4, crate (macos).\n\
         \x20 OUT OF MEMORY: the system ended 1 programs of this job\n\
         \x20 Build: failed, exit 101 after 1m11s; longest time without a sign of life 1m01s\n\
         \x20 all of it: ./dev runs log 7 --job \"crate (linux)\"\n\
         \n\
         no test that says it could not look in the 1 whole log that was read; not read: 1 (docs: its log stops before the end of the job)\n\
         not known whether every test could look: docs: its log stops before the end of the job"
    );
    assert_eq!(value["failed"][0]["step"], "Build");
}

/// A log with the time of the invented run before each line.
fn log_of(lines: &[&str]) -> String {
    lines.iter().map(|l| format!("2026-12-23T10:01:00.0000000Z {l}\n")).collect()
}

const TESTS: [&str; 2] = [
    "    Starting 2 tests across 1 binary",
    "     Summary [   0.100s] 2 tests run: 2 passed, 0 skipped",
];
const CLOSING: [&str; 2] = [
    "could not look: shop cart::adds: no gauge here. Next: install one",
    "::warning::not measured: 1 tests (shop cart::adds); such a test counts as passed here",
];
const OVER: &str = "Cleaning up container for job docs";

/// A green run is not "nothing to see" when tests of it looked at nothing, and a log that is cut is no "none".
#[test]
fn a_green_run_names_the_tests_that_could_not_look_and_the_logs_that_do_not_say() {
    let green = |id: u64, name: &str| job(id, name, "success", json!([step("Tests", "success", "10:00:50", "10:02:01")]));
    let mut f = Fake::default();
    serve(&mut f, "success", &[green(1, "crate (linux)"), green(2, "docs"), green(3, "apps")]);
    f.log(1, &log_of(&[&TESTS[..], &CLOSING, &[OVER]].concat()));
    f.log(2, &log_of(&TESTS));
    // The third has no log on the server.
    let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert_eq!(
        text,
        "run 7: 0 of 3 jobs failed, 3 passed, 0 not measured, 0 not known, 0 cancelled, 0 did not run, 0 not finished\n\
         no failed job in the 3 jobs that were read. 1 test could not look. Of 2 jobs it is not known whether every test could look.\n\
         \n\
         crate (linux): 1 test could not look\n\
         \x20 shop cart::adds: no gauge here. Next: install one\n\
         not known whether every test could look: apps: the server has no log of it\n\
         not known whether every test could look: docs: its log stops before the end of its test step"
    );
    assert_eq!(value["tests"][1]["couldNotLook"][0]["test"], "shop cart::adds");
    assert_eq!(
        value["tests"][2]["notKnown"],
        json!(["its log stops before the end of its test step"])
    );
    // A log that the server does not hand out is not one without such a test.
    f.fail(2, "HTTP 502");
    let text = errors(&mut client(&mut f), RUN, &["docs".into()]).unwrap().1;
    assert!(
        text.contains("not known whether every test could look: docs: its log cannot be read: ") && text.contains("HTTP 502"),
        "{text}"
    );
    // The control: a run whose tests all looked says of how much it knows that.
    f.log(1, &log_of(&[TESTS[0], TESTS[1], OVER]));
    let text = errors(&mut client(&mut f), RUN, &["crate".into()]).unwrap().1;
    assert!(
        text.ends_with("\nno test that says it could not look in the 1 whole log that was read"),
        "{text}"
    );
    assert!(text.contains("\nno failed job in the 1 job that was read.\n"), "{text}");
}

/// A run whose jobs were all left out, or that has none, is not one in which nothing failed.
#[test]
fn a_run_without_a_job_that_ran_is_not_called_good() {
    let mut f = Fake::default();
    for jobs in [vec![], vec![job(4, "apps", "skipped", json!([]))]] {
        serve(&mut f, "success", &jobs);
        let text = errors(&mut client(&mut f), RUN, &[]).unwrap().1;
        assert!(
            text.contains("\nnot measured whether there is any failed job: no job was read.\n"),
            "{text}"
        );
    }
}

/// A job that only calls others passes and fails with them: it is none of the jobs that were read (run 12768).
#[test]
fn a_job_that_only_calls_others_is_in_no_count() {
    let mut f = Fake::default();
    let caller = |word: &str| {
        let mut j = job(1, "Dyno", word, json!([]));
        (j["runner_id"], j["runner_name"]) = (json!(0), json!(""));
        j
    };
    let docs = job(2, "docs", "success", json!([step("Check", "success", "10:00:01", "10:00:30")]));
    f.log(2, &log_of(&["fine", OVER]));
    let only = "These jobs only call other jobs, which the run lists by their own names: Dyno";
    for (word, says) in [
        ("success", "not measured whether there is any failed job: no job was read."),
        (
            "failure",
            "not measured whether there is any failed job: no job was read; not read: 1 (Dyno: it only calls other jobs, and has not passed).",
        ),
    ] {
        serve(&mut f, word, &[caller(word), docs.clone()]);
        let (value, text) = errors(&mut client(&mut f), RUN, &["Dyno".into()]).unwrap();
        assert!(
            text.starts_with("run 7: 0 of 0 jobs failed, 0 passed") && text.contains(&format!("\n{says}\n{only}\n")),
            "{text}"
        );
        assert_eq!((&value["jobs"], &value["onlyCallOthers"]), (&json!(0), &json!(["Dyno"])));
        let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
        assert!(
            text.starts_with("run 7: 0 of 1 jobs failed, 1 passed") && !text.contains(only),
            "{text}"
        );
        assert_eq!(value["jobs"], 1);
    }
    // The other one is read, and the red caller is still said: nobody knows here why it is red.
    let text = errors(&mut client(&mut f), RUN, &[]).unwrap().1;
    assert!(
        text.contains("in the 1 job that was read; not read: 1 (Dyno: it only calls other jobs, and has not passed)."),
        "{text}"
    );
}

/// Each way to end that is no pass has its own word. The server knows only "failure" for the first two.
#[test]
fn a_job_that_could_not_look_and_one_with_an_unknown_end_are_not_called_failed() {
    let mut f = Fake::default();
    let red = |id: u64, name: &str, word: &str| job(id, name, word, json!([step("Tests", "failure", "10:00:50", "10:02:01")]));
    let jobs = [red(1, "blind", "failure"), red(2, "red", "failure"), red(3, "odd", "neutral")];
    serve(&mut f, "failure", &jobs);
    let left = "##[error]Process completed with exit code 6.";
    let must = CLOSING[1].replace("::warning::", "::error::");
    f.log(1, &log_of(&[&TESTS[..], &[CLOSING[0], &must, left]].concat()));
    let failed = "        FAIL [   0.010s] (1/2) shop::it cart::pays";
    f.log(2, &log_of(&[TESTS[0], failed, TESTS[1], CLOSING[0], &must, left]));
    f.log(3, &log_of(&["fine", OVER]));
    let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(
        text.starts_with("run 7: 1 of 3 jobs failed, 0 passed, 1 not measured, 1 not known, 0 cancelled"),
        "{text}"
    );
    assert!(
        text.contains("\nblind: not measured, nothing failed: step \"Tests\" says that it could not look\n"),
        "{text}"
    );
    assert!(text.contains("\nred: step \"Tests\" failed\n"), "{text}");
    assert!(
        text.contains("\nodd: how it ended is not known: the server calls it \"neutral\"\n"),
        "{text}"
    );
    let endings = |of: &str| {
        value[of]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["ending"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (endings("failed"), endings("notMeasuredOrNotKnown")),
        (vec![json!("failed")], vec![json!("not measured"), json!("not known")])
    );
    // Alone each of them is no failed run, and no good one; a cancelled job neither.
    let good = |id: u64, name: &str, word: &str| job(id, name, word, json!([step("Tests", word, "10:00:50", "10:02:01")]));
    f.log(4, &log_of(&["fine", OVER]));
    f.log(5, &log_of(&["fine", OVER]));
    let more = [
        good(4, "stopped", "cancelled"),
        good(5, "docs", "success"),
        job(6, "runs", "", json!([])),
    ];
    serve(&mut f, "failure", &[&jobs[..], &more].concat());
    for (of, why) in [
        ("blind", "not measured"),
        ("odd", "not known"),
        ("stopped", "cancelled"),
        ("runs", "not finished"),
    ] {
        let text = errors(&mut client(&mut f), RUN, &[of.into(), "docs".into()]).unwrap().1;
        let says = format!("\nno failed job in the 1 job that was read; not read: 1 ({of}: {why}).");
        assert!(text.contains(&says), "{of}: {text}");
    }
}

/// "Not measured" is said of a job only when every step that failed says it, and when one did.
#[test]
fn a_job_with_one_red_step_or_none_at_all_is_not_taken_for_one_that_could_not_look() {
    let mut f = Fake::default();
    let blind = step("Tests", "failure", "10:00:50", "10:02:01");
    let two = json!([blind, step("Audit", "failure", "10:02:02", "10:02:09")]);
    serve(
        &mut f,
        "failure",
        &[job(1, "two", "failure", two), job(2, "none", "failure", json!([]))],
    );
    let left = "##[error]Process completed with exit code 6.";
    let must = CLOSING[1].replace("::warning::", "::error::");
    let log = log_of(&[&TESTS[..], &[CLOSING[0], &must, left]].concat());
    let audit = "2026-12-23T10:02:03.0000000Z error: a hole\n2026-12-23T10:02:04.0000000Z ##[error]Process completed with exit code 1.\n";
    f.log(1, &format!("{log}{audit}"));
    f.log(2, &log);
    let text = errors(&mut client(&mut f), RUN, &[]).unwrap().1;
    assert!(text.starts_with("run 7: 2 of 2 jobs failed, 0 passed, 0 not measured"), "{text}");
}

/// Real runs, as the server answered: tests that could not look in a green one and in a red one, and a green one whose log is cut.
#[test]
fn recorded_runs_say_not_measured_and_not_known() {
    use crate::ci_runs::replay::{GREEN_BLIND_SHAPE, RUN_TEST_BLIND_SHAPE, dir_of};
    let of = |shape: &str, run: u64| {
        let mut f = Fake::from_dir(&dir_of(shape), "example/paddock");
        errors(&mut client(&mut f), run, &[]).unwrap().1
    };
    let text = of(GREEN_BLIND_SHAPE, 12730);
    assert!(
        text.starts_with("run 12730: 0 of 20 jobs failed, 19 passed, 0 not measured"),
        "{text}"
    );
    assert!(
        text.contains("\nno failed job in the 19 jobs that were read. 17 tests could not look.\n"),
        "{text}"
    );
    let jobs: Vec<&str> = text
        .lines()
        .filter(|l| l.ends_with(" could not look") && !l.starts_with(' '))
        .collect();
    let want = [
        "crate (ubuntu-latest, 2/3): 15 tests could not look",
        "crate (ubuntu-latest, 3/3): 1 test could not look",
        "paddock-dev (macos-latest): 1 test could not look",
    ];
    assert_eq!(jobs, want);
    let why = "\n  paddock-run shim::a_front_that_gets_no_helper_leaves_a_line_too: root is under no limit of processes. Next: ";
    assert!(text.contains(why) && !text.contains("its reason is not in the log"), "{text}");
    let text = of(RUN_TEST_BLIND_SHAPE, 12634);
    assert!(
        text.starts_with("run 12634: 0 of 1 jobs failed, 0 passed, 1 not measured"),
        "{text}"
    );
    assert!(
        text.contains("; not read: 1 (run-test (ubuntu-latest): not measured). 2 tests could not look.\n"),
        "{text}"
    );
    assert!(
        text.contains("::eviction_passes_by_an_entry_that_cannot_be_removed: root may remove it (next: run it as another user)"),
        "{text}"
    );
    let text = of("cut-log-success", 9510);
    assert!(
        text.contains("not known whether every test could look: crate (ubuntu-latest, 2/3): its log stops before the end of its test step"),
        "{text}"
    );
}

/// A line without a time of day would place the test in 1970, where no machine has a reading.
#[test]
fn a_failed_try_without_a_time_of_day_is_looked_up_at_no_machine() {
    let test = "shop cart::adds";
    let line = format!("        FAIL [   2.000s] (1/1) {test}");
    let failed = std::collections::BTreeSet::from([test.to_string()]);
    let red = |log: &str| super::log::red_tests(log, &failed, &Default::default()).len();
    assert_eq!(red(&format!("2026-12-26T09:16:44.0000000Z {line}\n")), 1);
    assert_eq!(red(&format!("{line}\n")), 0);
    // nextest names it again behind its sum; that is no try.
    let again = format!("2026-12-26T09:16:44.0000000Z {line}\n2026-12-26T09:20:00.0000000Z {line}\n");
    assert_eq!(red(&again), 1);
}

/// The shape of run 12822: a check named eight places, and the view showed two as if there were no more.
#[test]
fn what_a_failed_test_said_is_not_cut_without_a_word() {
    let mut f = red_run();
    let said = |places: usize| {
        let mut lines = vec![
            "thread 'views::none' (7) panicked at tests/it/views.rs:9:5:".to_string(),
            "say it another way:".into(),
        ];
        lines.extend((1..=places).map(|n| format!("src/{n}.rs: \"nothing\"")));
        lines.push("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace".into());
        let first = "    Starting 1 test across 1 binary\n        FAIL [   0.100s] (1/1) shop::it views::none";
        let last = "     Summary [   0.100s] 1 test run: 0 passed, 1 failed, 0 skipped";
        format!("{first}\n{}\n{last}", lines.join("\n"))
    };
    let mut text = |places| {
        let log: Vec<String> = said(places).lines().map(String::from).collect();
        f.log(1, &log_of(&log.iter().map(String::as_str).collect::<Vec<_>>()));
        errors(&mut client(&mut f), RUN, &[]).unwrap().1
    };
    let eight = text(8);
    assert!(
        eight.contains("    src/2.rs: \"nothing\"\n    (and 6 more lines of its message)\n"),
        "{eight}"
    );
    assert!(!text(2).contains("of its message"));
}

/// Two programs can have a test of the same name, and each shows its own words.
#[test]
fn a_tests_words_are_found_by_its_program_too() {
    let mut f = red_run();
    let one = |program: &str, words: &str| {
        [
            format!("        FAIL [   0.100s] (1/2) {program} views::none"),
            "    thread 'views::none' (7) panicked at src/views.rs:9:5:".into(),
            format!("    {words}"),
        ]
    };
    let lines = [
        vec!["    Starting 2 tests across 2 binaries".to_string()],
        one("shop", "the first").into(),
        one("shop::it", "the second").into(),
    ];
    let lines: Vec<String> = lines.concat();
    let lines: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .chain(["     Summary [   0.100s] 2 tests run: 0 passed, 2 failed, 0 skipped"])
        .collect();
    f.log(1, &log_of(&lines));
    let text = errors(&mut client(&mut f), RUN, &[]).unwrap().1;
    for (program, words) in [("shop", "the first"), ("shop::it", "the second")] {
        let want = format!("  failed test: {program} views::none\n    src/views.rs:9:5:\n    {words}\n");
        assert!(text.contains(&want), "{text}");
    }
}

/// The lines of run 11815, the paths shortened.
#[test]
fn a_test_that_passed_at_its_second_try_is_named_with_what_it_said() {
    let mut f = red_run();
    let log = [
        "────────────",
        " Nextest run ID 0 with nextest profile: ci",
        "    Starting 2 tests across 1 binary",
        "  TRY 1 FAIL [   5.591s] (─────────) shop::it network::a_refused_connection",
        "    thread 'network::a_refused_connection' (23320) panicked at tests/it/network.rs:506:5:",
        "    127.0.0.1 did not answer in time. Check the server and port, then try again.",
        "    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
        "        PASS [   0.817s] (1/2) shop::it network::another",
        "  TRY 2 PASS [   2.435s] (2/2) shop::it network::a_refused_connection",
        "────────────",
        "     Summary [   9.000s] 2 tests run: 2 passed (1 flaky), 0 skipped",
        " FLKY-FL 2/2 [   2.435s] (2/2) shop::it network::a_refused_connection",
        "error: test run failed",
        "##[error]Process completed with exit code 100.",
    ]
    .map(|l| format!("2026-12-23T10:01:00.0000000Z {l}\n"))
    .concat();
    f.log(1, &log);
    docs_sent_a_record(&mut f);
    let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    let want = "\
        \x20 flaky test: shop::it network::a_refused_connection\n\
        \x20   tests/it/network.rs:506:5:\n\
        \x20   127.0.0.1 did not answer in time. Check the server and port, then try again.\n\
        \x20 the machines from 10:00:54 to 10:01:00 UTC, while the test ran and failed:\n\
        \x20   a-runner (this job): not measured: there is no reading of it; a step of it without a reading for 1m11s\n\
        \x20   not known of 1 jobs that ran then: docs: its record is gone from the server\n\
        \x20 OUT OF MEMORY: the system ended 1 programs of this job\n\
        \x20 Build: failed";
    assert!(text.contains(want), "{text}");
    assert_eq!(value["failed"][0]["flakyTests"], json!(["shop::it network::a_refused_connection"]));
    assert_eq!(
        value["failed"][0]["machines"][0]["tests"],
        json!(["shop::it network::a_refused_connection"])
    );
    assert_eq!(value["failed"][0]["failedTests"], json!([]));
    assert!(
        f.requested().iter().any(|url| url.contains("/artifacts/91/")),
        "the control of the test below"
    );
}

/// Whoever asks for the machines and has not read the records before is told so.
#[test]
fn a_record_that_nobody_read_is_named_beside_the_machines() {
    let mut f = red_run();
    let log = [
        "    Starting 1 test across 1 binary",
        "        FAIL [   2.000s] (1/1) shop::it cart::pays",
        "     Summary [   2.000s] 1 test run: 0 passed, 1 failed, 0 skipped",
        "error: test run failed",
        "##[error]Process completed with exit code 100.",
    ]
    .map(|l| format!("2026-12-23T10:01:00.0000000Z {l}\n"))
    .concat();
    f.log(1, &log);
    let mut c = client(&mut f);
    let jobs = c.all_jobs(RUN).unwrap().unwrap();
    let mut asked = Asked::of(&mut c, RUN, jobs, BTreeMap::new(), &[], None, None).unwrap();
    let at = |asked: &Asked| format!("{:?}", machines_at_red(asked, &red_of(asked).red));
    assert!(at(&asked).contains("docs: its record was not read"), "{}", at(&asked));
    asked.read_records(&mut c, &BTreeSet::from([2]));
    assert!(at(&asked).contains("docs: it sent no record"), "{}", at(&asked));
}

/// Every record of the run is read for the machines, which takes seconds, so only when a test failed.
#[test]
fn without_a_failed_test_no_record_is_read_for_the_machines() {
    let mut f = red_run();
    docs_sent_a_record(&mut f);
    errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(
        !f.requested().iter().any(|url| url.contains("/artifacts/91/")),
        "{:?}",
        f.requested()
    );
}

/// Run 12029: the view said "names neither a failed test nor an error" over a log that names two failed tests (24 of the 46 newest red runs
/// of a branch, 25 December 2026).
#[test]
fn the_failed_tests_of_a_recorded_stress_run_are_named_with_what_they_said() {
    use crate::ci_runs::replay::{RUN_TEST_RED_SHAPE, dir_of};
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_RED_SHAPE), "example/paddock");
    let (value, text) = errors(&mut client(&mut f), 12029, &[]).unwrap();
    for test in ["a_guarded", "an_unguarded"] {
        let want = format!(
            "  failed test: paddock-proc guardian::unix::tests::{test}_step_that_keeps_starting_programs_is_ended_whole\n    \
             paddock-proc/src/testchild.rs:231:9:\n    assertion `left == right` failed: round 6: over before its end, which shows nothing\n"
        );
        assert!(text.contains(&want), "{text}");
    }
    assert_eq!(value["failed"][0]["testsNotMeasured"], Value::Null);
    // The step before it ran in the same second; the server gives no finer time.
    assert!(!text.contains("its script begins with: ./.gitea/actions/host-tools"), "{text}");
    assert!(
        !text.contains("names neither") && !text.contains("not measured as a whole"),
        "{text}"
    );
}

/// The page names the round in which the first test failed.
#[test]
fn the_round_of_the_first_failed_test_is_read_from_its_line() {
    let round = |line: &str| {
        let mut f = red_run();
        let log = [
            "        PASS [   2.000s] [ 1/20] (1/1) shop::it cart::pays",
            line,
            "error: test run failed",
        ];
        f.log(1, &log.map(|l| format!("2026-12-23T10:01:00.0000000Z {l}\n")).concat());
        let red = super::log::red_jobs(&mut client(&mut f), RUN, &[], None).unwrap().red;
        red[0].round
    };
    assert_eq!(
        round("        FAIL [   2.000s] [ 3/20] (1/1) shop::it cart::pays"),
        Some((3, Some(20)))
    );
    assert_eq!(round("        FAIL [   2.000s] [3] (1/1) shop::it cart::pays"), Some((3, None)));
    assert_eq!(round("        FAIL [   2.000s] (1/1) shop::it cart::pays"), None);
}

/// A run that stops at its first failure is not read whole: what failed until then is named, and that it may not be all.
#[test]
fn a_test_run_that_was_cut_short_names_what_failed_and_says_why_it_may_not_be_all() {
    let mut f = red_run();
    let log = [
        "    Starting 3 tests across 1 binary",
        "        FAIL [   0.010s] (1/3) shop::it cart::adds",
        "  Cancelling due to test failure",
        "     Summary [   0.100s] 1/3 tests run: 0 passed, 1 failed, 0 skipped",
        "warning: 2/3 tests were not run due to test failure",
        "error: test run failed",
        "##[error]Process completed with exit code 100.",
    ]
    .map(|l| format!("2026-12-23T10:01:00.0000000Z {l}\n"))
    .concat();
    f.log(1, &log);
    let (value, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    let why = "a nextest run stopped before every test ran (Cancelling due to test failure)";
    let want = format!("  failed test: shop::it cart::adds\n  its tests are not measured as a whole, more may have failed: {why}\n");
    assert!(text.contains(&want), "{text}");
    assert_eq!(value["failed"][0]["testsNotMeasured"], why);
}

/// "Nothing found" is not an answer to "why is it red?": the view says so and where the log is.
#[test]
fn a_red_job_whose_log_names_no_cause_says_that_and_where_its_log_is() {
    let mut f = red_run();
    let mut red = job(
        1,
        "crate (linux)",
        "failure",
        json!([step("Build", "failure", "10:00:50", "10:02:01")]),
    );
    red["html_url"] = json!("https://gitea.invalid/example/paddock/actions/runs/7/jobs/1");
    serve(&mut f, "failure", &[red]);
    let of = |f: &mut Fake, log: &str| {
        f.log(1, log);
        errors(&mut client(f), RUN, &[]).unwrap().1
    };
    let text = of(
        &mut f,
        "2026-12-23T10:01:00.0000000Z error: test run failed\n2026-12-23T10:02:00.0000000Z ##[error]Process completed with exit code 100.\n",
    );
    let want = "  why it is red is not measured: its log names neither a failed test nor an error that says why. \
                Read it: https://gitea.invalid/example/paddock/actions/runs/7/jobs/1\n";
    assert!(text.contains(want), "{text}");
    assert!(!of(&mut f, RED_LOG).contains("why it is red is not measured"));
    // A program hears whether the reason is a line known as an error.
    let mut known = |log: &str| {
        f.log(1, log);
        errors(&mut client(&mut f), RUN, &[]).unwrap().0["failed"][0]["errorFound"].clone()
    };
    assert_eq!(known(RED_LOG), true);
    assert_eq!(known("2026-12-23T10:01:00.0000000Z error: test run failed\n"), true);
    assert_eq!(known("2026-12-23T10:01:00.0000000Z fine\n"), false);
    // The last line is no reason either, and nobody looks for the same line in earlier runs.
    let last = "2026-12-23T10:01:00.0000000Z warning: `x` (manifest) generated 1 warning\n2026-12-23T10:02:00.0000000Z ##[error]Process completed with exit code 101.\n";
    earlier(&mut f, &[(5, "crate (linux)", last)]);
    let text = of(&mut f, last);
    let says = "\n  no error found; it ended with: warning: `x` (manifest) generated 1 warning (step \"Build\" exited with code 101)\n";
    assert!(
        text.contains(says) && text.contains(want) && !text.contains("Seen before"),
        "{text}"
    );
}

#[test]
fn what_cannot_be_read_of_a_red_job_is_not_measured_and_never_left_out() {
    let mut f = red_run();
    f.forget_log(1);
    f.json(
        &format!("{API}/runs/{RUN}/artifacts?limit=50&page=1"),
        json!({"total_count": 0, "artifacts": []}),
    );
    let (_, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(text.contains("not measured: the server has no log of it"), "{text}");
    assert!(
        text.contains("its programs are not measured: it sent no record, and the server has no log of it"),
        "{text}"
    );
    assert!(
        errors(&mut client(&mut Fake::default()), RUN, &[])
            .unwrap_err()
            .contains("no such run")
    );
}

#[test]
fn the_programs_of_a_step_stand_under_it_by_name() {
    let mut f = red_run();
    let (value, text) = programs_of(&mut client(&mut f), RUN, &wanted(&["crate"])).unwrap();
    let want = "crate (linux)\n\
        \x20 OUT OF MEMORY: the system ended 1 programs of this job\n\
        \x20 for: landing; commit 5a5a5a5a5a; repeats ci-6; on linux-24.04, processors 16, memory 64.0 GiB\n\
        \x20 tools: cargo 1.100.0, node v24.0.0\n\
        \x20 caches of the CI's server and of the machine: npm found\n\
        \x20 compile cache: 3 of 4 compiler calls answered\n\
        \x20 Build (compile): 1m11s, failed, exit 101; processor 1m05s, idle 1.5s, most memory 2.0 GiB\n\
        \x20   node-modules: 1 of 1 reused\n\
        \x20   least memory free 3.0 GiB, least disk free 40.0 GiB (not measured in 1 of 2 readings); longest answer of the record's disk none after 12.0s (not measured in 1 of 2 readings); at most: programs 3, their threads 7 (not measured in 1 of 2 readings), threads of the machine 900\n\
        \x20   rustc x2, 1 failed: longest 1m11s, processor not measured: gone before a look, most memory 2.0 GiB\n\
        crate (windows)\n\
        \x20 not measured: it sent no record, and the server has no log of it\n";
    assert!(text.starts_with(want), "{text}");
    assert!(text.contains("Not run, left out by the plan or by a condition: apps\n"), "{text}");
    assert_eq!(value["jobs"][0]["programs"]["steps"][0]["programs"][0]["count"], 2);
}

/// The server takes no artifact from a cancelled job, so its last step prints the steps into the log.
#[test]
fn the_steps_of_a_cancelled_job_are_read_from_its_log() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join(file_name());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, record(None)).unwrap();
    let env = |name: &str| match name {
        "GITHUB_RUN_ID" => Some("7".to_string()),
        "GITHUB_JOB" => Some("crate".to_string()),
        _ => None,
    };
    let said = |status: &str| {
        let args = WriteArgs {
            job_name: "crate (windows)".into(),
            status: status.into(),
            steps: "{}".into(),
            dir: d.path().to_path_buf(),
            run: RUN,
            attempt: 1,
            output: None,
        };
        write_for(&args, None, &env).unwrap().text
    };
    let uploaded = said("failure");
    let uploaded: Vec<&str> = uploaded.lines().collect();
    assert_eq!(uploaded.len(), 2, "its record is uploaded, so no step is printed: {uploaded:?}");
    assert!(uploaded[1].starts_with("job end: whole"), "{uploaded:?}");
    let printed = said("cancelled");
    let steps = StepsArgs {
        dir: d.path().to_path_buf(),
    };
    assert!(
        printed.ends_with(&steps_for(&steps, &env).text),
        "an upload that failed prints the same"
    );
    let stamped = |text: &str| -> String { text.lines().map(|l| format!("2026-12-23T10:02:00.0000000Z {l}\n")).collect() };
    let begins = "::group::Run ./.gitea/actions/job-record\n";
    let log = stamped(&format!("{begins}{printed}"));
    assert!(!log.contains("rustc"), "{log}");
    let mut f = red_run();
    f.json(
        &format!("{API}/runs/{RUN}/jobs?limit=50&page=1"),
        json!({"total_count": 1, "jobs": [job(
            3,
            "crate (windows)",
            "cancelled",
            json!([step("Run ./.gitea/actions/job-record", "success", "10:02:00", "10:02:01")]),
        )]}),
    );
    f.log(3, &log);
    let (_, text) = programs_of(&mut client(&mut f), RUN, &wanted(&["crate (windows)"])).unwrap();
    let want = "crate (windows)\n\
        \x20 for: landing; commit 5a5a5a5a5a; repeats ci-6; on linux-24.04, processors 16, memory 64.0 GiB\n\
        \x20 Build (compile): 1m11s, failed, exit 101; processor 1m05s, idle 1.5s, most memory 2.0 GiB\n\
        \x20   its programs are not measured, the record is not whole: its record did not arrive, only its steps, through its log\n";
    assert!(text.starts_with(want), "{text}");
    let twice =
        "not measured whether there is any recorded result or step: no job record was read; not read: 1 (crate (windows): only its steps)";
    assert!(text.contains(twice), "{text}");
    // What any program can print is no record: outside the part of the record step, of another run or job, or of two jobs at once.
    let first = printed.lines().next().unwrap();
    let build = printed.replace("\"Build\"", "\"Made up\"");
    for (log, why) in [
        (format!("{begins}{first}\n"), "its log names no recorded step"),
        (printed.clone(), "its log does not hold the part of its record step"),
        (format!("{begins}{build}{begins}"), "its record step wrote no record"),
        (
            format!("{begins}{}", printed.replace("job-record-crate-windows-a1", "job-record-docs-a1")),
            "its log names the record of another job",
        ),
        (
            format!(
                "{begins}{}",
                printed.replace("job-record-crate-windows-a1", "job-record-crate-windows-a2")
            ),
            "its log names the record of another job",
        ),
        (
            format!("{begins}{}", printed.replace("ci-7-1-crate", "ci-8-1-crate")),
            "its log names steps of ci-8-1-crate, which is not this run",
        ),
        (
            format!("{begins}{printed}{}", printed.replace("ci-7-1-crate", "ci-7-1-docs")),
            "its log names steps of more than one job",
        ),
    ] {
        f.log(3, &stamped(&log));
        let text = programs_of(&mut client(&mut f), RUN, &wanted(&["crate (windows)"])).unwrap_err();
        assert!(text.contains(&format!("it sent no record, and {why}")), "{why}: {text}");
    }
    // A step the server lists as skipped wrote nothing, whatever the log says.
    f.json(
        &format!("{API}/runs/{RUN}/jobs?limit=50&page=1"),
        json!({"total_count": 1, "jobs": [job(
            3,
            "crate (windows)",
            "cancelled",
            json!([step("Run ./.gitea/actions/job-record", "skipped", "10:02:00", "10:02:00")]),
        )]}),
    );
    f.log(3, &log);
    let text = programs_of(&mut client(&mut f), RUN, &wanted(&["crate (windows)"])).unwrap_err();
    assert!(text.contains("its record step did not run"), "{text}");
}

/// A step that is not recorded is work nobody saw: its job is not counted as looked through, with other steps or with none.
#[test]
fn a_job_with_a_step_that_is_not_recorded_does_not_count_as_wholly_read() {
    let note: (&str, &[u8]) = ("ci-7-1-crate/unrecorded-7-9.txt", b"Test the parts: no thread");
    let whole = record(None);
    for files in [
        vec![(file_name(), whole.as_bytes().to_vec()), (note.0.into(), note.1.to_vec())],
        vec![(note.0.into(), note.1.to_vec())],
    ] {
        let mut f = red_run();
        let files: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (n.as_str(), c.as_slice())).collect();
        f.zip(&format!("{API}/artifacts/90/zip"), zip_of_all(&files, false));
        let (_, text) = programs_of(&mut client(&mut f), RUN, &wanted(&["crate (linux)"])).unwrap();
        assert!(text.contains("crate (linux): only its steps"), "{text}");
    }
}

/// Why a run is red is asked of the records too: a step nobody has a record of may be the one that failed.
#[test]
fn a_failed_job_with_a_step_that_is_not_recorded_says_so_where_its_failure_is_shown() {
    let mut f = red_run();
    let whole = record(None);
    let note: &[u8] = b"Test the parts: no thread";
    f.zip(
        &format!("{API}/artifacts/90/zip"),
        zip_of_all(
            &[(&file_name(), whole.as_bytes()), ("ci-7-1-crate/unrecorded-7-9.txt", note)],
            false,
        ),
    );
    let (_, text) = errors(&mut client(&mut f), RUN, &wanted(&["crate (linux)"])).unwrap();
    assert!(
        text.contains("not measured: a step is not recorded: Test the parts: no thread"),
        "{text}"
    );
}

/// Every kind of gap against every total: a total is a number, or it is not measured; never a number that leaves something out.
#[test]
fn no_total_is_a_number_when_a_gap_reaches_it() {
    use super::{programs, reused};
    use crate::facts;
    use paddock_cli::outcome::Measured;
    use paddock_run::programs::MissReason;
    use paddock_run::programs::read::{RunRecord, StepRecord, read_step};

    let step = || {
        let mut step = read_step(&Id::new("ci-7-1-crate").unwrap(), &step_span(), record(None).as_bytes()).unwrap();
        for line in &mut step.lines {
            if let Event::ProgramEnd(end) = &mut line.event {
                (end.used.cpu_ms, end.used.peak_bytes) = (Ok(10), Ok(1 << 20));
            }
        }
        let mut reuse = step.lines[0].clone();
        reuse.event = Event::Fact(facts::reuse("tree", "aa", Err(MissReason::NoRecord)).unwrap());
        step.lines.push(reuse);
        step
    };
    let unread_end = || {
        let mut step = step();
        let first = step.lines.iter_mut().find_map(|l| match &mut l.event {
            Event::ProgramEnd(end) => Some(end),
            _ => None,
        });
        first.unwrap().left = Left::Unread(Unread::Failed);
        step
    };
    // compile time, work done twice; then of the program group: count, longest, processor time, memory. `true` is a number.
    let none = Vec::new;
    let cut = StepRecord {
        why: Some("cut".into()),
        ..step()
    };
    let dropped = StepRecord { dropped: 1, ..step() };
    let table = [
        (
            "nothing is missing",
            RunRecord::new(vec![step()], none()),
            [true, true],
            Some([true, true, true, true]),
        ),
        (
            "a step is not recorded",
            RunRecord::new(vec![step()], vec!["a step".into()]),
            [false, true],
            Some([true, true, true, true]),
        ),
        // A record that is not whole lists no programs at all.
        ("the record is cut", RunRecord::new(vec![cut], none()), [false, true], None),
        (
            "a line was left out",
            RunRecord::new(vec![dropped], none()),
            [false, true],
            Some([false, false, false, false]),
        ),
        (
            "a program's end was not read",
            RunRecord::new(vec![unread_end()], none()),
            [true, true],
            Some([true, false, false, false]),
        ),
    ];
    for (name, run, [compiles, twice], group) in table {
        let job = programs::view(&run);
        assert_eq!(matches!(job.compile_ms(), Measured::Value(_)), compiles, "{name}: compile time");
        assert_eq!(job.whole(), compiles, "{name}: whole");
        let again = reused::again(&[("a", &job), ("b", &job)]);
        assert_eq!(matches!(again[0].ms, Some(Measured::Value(_))), twice, "{name}: done twice");
        let programs = job.json()["steps"][0]["programs"].clone();
        let numbers = programs
            .as_array()
            .unwrap()
            .first()
            .map(|g| ["count", "longestMs", "cpuMs", "peakBytes"].map(|k| g[k].is_u64()));
        assert_eq!(numbers, group, "{name}: {programs}");
    }
}

/// A step whose longest quiet time could not be read had none at all in the answer.
#[test]
fn a_quiet_time_that_was_not_read_is_named_beside_the_end_of_its_step() {
    let mut f = red_run();
    let unread = record(None).replace(
        r#""LongestQuietMs":61000"#,
        r#""LongestQuietMs":null,"LongestQuietMsWhy":"gone before a look""#,
    );
    assert_ne!(unread, record(None));
    let zip = zip_of_all(&[(&file_name(), unread.as_bytes())], false);
    f.zip(&format!("{API}/artifacts/90/zip"), zip);
    let (_, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(
        text.contains("its longest time without a sign of life is not measured (gone before a look)"),
        "{text}"
    );
}

#[test]
fn a_record_that_is_cut_shows_its_step_and_no_program() {
    let mut f = red_run();
    let zip = zip_of_all(&[(&file_name(), record(Some(6)).as_bytes())], false);
    f.zip(&format!("{API}/artifacts/90/zip"), zip);
    let (_, text) = programs_of(&mut client(&mut f), RUN, &wanted(&["crate (linux)"])).unwrap();
    assert!(text.contains("Build (compile): its end is not in the record"), "{text}");
    assert!(text.contains("its programs are not measured, the record is not whole"), "{text}");
    assert!(!text.contains("rustc x"), "{text}");
}

#[test]
fn all_lines_stand_in_the_order_of_time_with_the_landings_steps_between_them() {
    let mut f = red_run();
    let events = [
        r#"{"@t":"2026-12-23T09:59:00Z","SessionId":"land-1","Event":"start","EventId":"a","Step":"wait","Branch":"x"}"#,
        r#"{"@t":"2026-12-23T09:59:01Z","Event":"run","Run":7,"Branch":"x"}"#,
        r#"{"@t":"2026-12-23T10:01:20Z","Event":"end","EventId":"a","Step":"wait","Branch":"x","Outcome":"ok"}"#,
    ]
    .join("\n");
    let runs = tempfile::tempdir().unwrap();
    let log = RunLog::create(
        "land-1",
        runs.path(),
        &"pre-push-5".into(),
        "20261223T095910.000Z",
        &"sh".into(),
        Keep::Off,
    )
    .unwrap();
    log.finish(
        &Default::default(),
        &RunEnd {
            exit: 3,
            seconds: 80.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        },
    );
    let own = paddock_run::launch::local_file_of(
        &paddock_run::capture::record_of(log.path()),
        &Id::new("land-1").unwrap(),
        &step_span(),
    );
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(
        own,
        "{\"Event\":\"command\",\"Command\":\"cargo test\",\"Again\":\"cargo test\",\"Folder\":\"/w/it's\"}\n",
    )
    .unwrap();
    let around = Landing {
        events: &events,
        runs: runs.path(),
    };
    let all = lines(&mut client(&mut f), RUN, &[], Ok(Some(&around))).unwrap();
    let begins = format!("09:59:10 local | pre-push-5 begins: {}", log.path().display());
    let want = [
        "09:59:00 landing | wait begins",
        &begins,
        r"09:59:10 local | pre-push-5 again: (cd '/w/it'\''s' && cargo test)",
        "10:00:00 crate (windows) | not measured: the server has no log of it",
        "10:00:05 crate (linux) | ::error::a passing control prints this",
        "10:00:30 local | pre-push-5: exit 3 after 1m20s",
        "10:00:55 crate (linux) | ::group::Run cargo build --locked",
        "10:01:00 crate (linux) | building",
        "10:01:10 docs | fine",
        "10:01:20 landing | wait: ok after 2m20s",
        "10:01:30 crate (linux) | error[E0425]: cannot find value `x` in this scope",
        "10:01:30 crate (linux) | a line without a time",
        "10:02:00 crate (linux) | ##[error]Process completed with exit code 101.",
    ];
    assert_eq!(all, want);
    let one = lines(&mut client(&mut f), RUN, &wanted(&["docs"]), Ok(Some(&around))).unwrap();
    assert_eq!(one, ["10:01:10 docs | fine"], "one job alone, without the landing");
    let unsure = lines(&mut client(&mut f), RUN, &[], Err("land-9 cannot be read")).unwrap();
    let first = "landing | whether one waited for this run is not known: land-9 cannot be read";
    assert!(unsure[0].ends_with(first), "{unsure:?}");
    let named = "09:59:01 landing | its CI run is 7: ./dev runs log 7".to_string();
    assert_eq!(landing(&around)[1..3], [named, begins]);
}

/// A landing that stopped, or still is, before any CI run.
#[test]
fn a_landing_alone_shows_its_steps_and_what_runs_on_this_machine() {
    let events = r#"{"@t":"2026-12-23T09:59:00Z","SessionId":"land-1","Event":"start","EventId":"a","Step":"push-check","Branch":"x"}"#;
    let runs = tempfile::tempdir().unwrap();
    let of = |runs: &std::path::Path| landing(&Landing { events, runs });
    let first = "09:59:00 landing | push-check begins";
    assert_eq!(
        of(runs.path()),
        [
            first,
            "09:59:00 local | no command with the id land-1 in the 1 folder of run logs of this machine that was read"
        ]
    );
    let log = RunLog::create(
        "land-1",
        runs.path(),
        &"pre-push-5".into(),
        "20261223T100000.000Z",
        &"sh".into(),
        Keep::Off,
    )
    .unwrap();
    let going = "10:00:00 local | pre-push-5: no end written (it still runs, or was killed)";
    let begins = format!("10:00:00 local | pre-push-5 begins: {}", log.path().display());
    assert_eq!(of(runs.path()), [first, &begins, going]);
    let none = of(&runs.path().join("none"));
    assert!(none[1].starts_with("09:59:00 local | not measured: "), "{none:?}");
    // What the event file cannot say is said: more steps, and which commands were its own.
    let torn = format!("{events}\n{{\"@t\"");
    let said = landing(&Landing {
        events: &torn,
        runs: runs.path(),
    });
    let not_known = "09:59:00 landing | whether the landing did more is not known: 1 line of its events cannot be read";
    assert_eq!(said, [not_known, first, &begins, going]);
    // Without one step nobody knows its time, so no commands are looked for at a time that is not its own.
    let said = landing(&Landing {
        events: "{\"@t\"",
        runs: runs.path(),
    });
    assert!(
        said.len() == 2 && said[1].contains("which commands on this machine belong to it is not known"),
        "{said:?}"
    );
    let nameless = events.replace("SessionId", "Session");
    let said = landing(&Landing {
        events: &nameless,
        runs: runs.path(),
    });
    assert_eq!(
        said,
        [first, "09:59:00 local | not measured: the landing's events do not name its id"]
    );
}

#[test]
fn a_job_nobody_has_is_refused_with_the_names_there_are() {
    let e = lines(&mut client(&mut red_run()), RUN, &wanted(&["crat (linux)"]), Ok(None)).unwrap_err();
    assert!(e.contains("\"crat (linux)\"") && e.contains("crate (linux); docs"), "{e}");
    // A whole name is that job alone; a part of a name is every job that has it.
    let mut f = Fake::default();
    let docs = |id: u64, name: &str| job(id, name, "success", json!([]));
    serve(&mut f, "success", &[docs(1, "docs"), docs(2, "docs (again)")]);
    let mut of = |name: &str| lines(&mut client(&mut f), RUN, &wanted(&[name]), Ok(None)).unwrap().len();
    assert_eq!((of("docs"), of("Docs"), of("AGAIN")), (1, 2, 1));
}

#[test]
fn a_running_job_is_followed_line_by_line_and_a_job_that_was_over_only_by_its_end() {
    let running = |steps: Value| job(1, "crate", "", steps);
    let done = job(2, "docs", "success", json!([]));
    let mut f = Fake::default();
    let mut run = Follow::new(RUN, &[]);
    let line = |n: u32| format!("2026-12-23T10:00:{n:02}.0000000Z line {n}\n");
    let log = |to: u32| (1..=to).map(line).collect::<String>();
    serve(&mut f, "", &[running(json!([step("Build", "", "10:00:01", "")])), done.clone()]);
    f.log(1, &log(12));
    let (first, over) = run.turn(&mut client(&mut f)).unwrap();
    assert!(!over);
    assert_eq!(first[0], "10:02:10 docs | job ended: success after 2m10s");
    assert_eq!(first[1], "10:00:01 crate | step: Build");
    assert_eq!(first[2], "10:00:03 crate | line 3", "the last ten lines of what was there");
    assert_eq!(first.len(), 12);
    f.log(1, &log(14));
    let (next, _) = run.turn(&mut client(&mut f)).unwrap();
    assert_eq!(next, ["10:00:13 crate | line 13", "10:00:14 crate | line 14"], "only what is new");
    serve(&mut f, "failure", &[job(1, "crate", "failure", json!([])), done]);
    f.log(1, &log(15));
    let (last, over) = run.turn(&mut client(&mut f)).unwrap();
    assert!(over);
    assert_eq!(
        last,
        ["10:00:15 crate | line 15", "10:02:10 crate | job ended: failure after 2m10s"]
    );
    // A job that ended while it was followed, and of which the server has no log: that is said, not left out.
    let mut run = Follow::new(RUN, &[]);
    let going = [running(json!([step("Build", "", "10:00:01", "")]))];
    serve(&mut f, "", &going);
    f.forget_log(1);
    assert_eq!(run.turn(&mut client(&mut f)).unwrap().0, ["10:00:01 crate | step: Build"]);
    serve(&mut f, "failure", &[job(1, "crate", "failure", json!([]))]);
    let (last, _) = run.turn(&mut client(&mut f)).unwrap();
    assert!(
        last.contains(&"crate | not measured: it ended and the server has no log of it".to_string()),
        "{last:?}"
    );
}

#[test]
fn following_ends_with_the_run_the_time_or_the_reader_and_not_with_a_server_that_is_away() {
    let mut f = Fake::default();
    f.error(&format!("{API}/runs/{RUN}"), "HTTP 502");
    let mut said = Vec::new();
    let mut turns = 0;
    let mut pause = || {
        turns += 1;
        turns < 3
    };
    let how = follow(&mut client(&mut f), Follow::new(RUN, &[]), &mut pause, &mut |l| {
        said.push(l.to_string());
        true
    });
    assert_eq!((how, said.len()), (Stopped::Time, 3), "{said:?}");
    let mut f = red_run();
    let mut c = client(&mut f);
    assert_eq!(
        follow(&mut c, Follow::new(RUN, &[]), &mut || panic!("it is over"), &mut |_| true),
        Stopped::Over
    );
    assert_eq!(follow(&mut c, Follow::new(RUN, &[]), &mut || true, &mut |_| false), Stopped::Reader);
}

#[test]
fn a_run_says_its_warnings_once_the_dead_helper_first_with_what_compiling_cost() {
    let mut f = red_run();
    let at = "2026-12-23T10:00:05.0000000Z";
    f.log(
        1,
        &format!("{at} echo \"::warning::a script's own text\"\n{at} ::warning::slot 3 is busy\n{at} ::warning::the build runs without the compile cache.\n"),
    );
    f.log(
        2,
        &format!("{at} ::warning file=a.rs,line=1::slot 14 is busy\n{at} ::warning::src/a.rs:12: a check found this\n{at} ::warning::slot 9 is busy\n"),
    );
    f.forget_log(3);
    let helpers = ["without the compile cache".to_string()];
    let (value, text) = warnings_of(&mut client(&mut f), RUN, &[], &helpers).unwrap();
    assert_eq!(
        text,
        "2 different warnings in the 2 logs that were read; not read: 1 (crate (windows): the server has no log of it):\n\
         \x20 HELPER NOT LIVE: the build runs without the compile cache., in crate (linux); the compile steps of these jobs took 1m11s\n\
         \x20 slot 3 is busy (3 times, also with other numbers), in crate (linux), docs\n\
         \x20 and 1 warning about places in the code, in docs"
    );
    // A job whose record does not say what it compiled is named beside the sum of the others; no log read is no "no warning".
    f.log(2, &format!("{at} ::warning::the build runs without the compile cache.\n"));
    let (_, text) = warnings_of(&mut client(&mut f), RUN, &[], &helpers).unwrap();
    assert!(
        text.contains("the compile steps of these jobs took 1m11s; not read: 1 (docs: it sent no record, and its record step did not run)"),
        "{text}"
    );
    f.log(1, "fine\n");
    f.log(2, "fine\n");
    let (_, text) = warnings_of(&mut client(&mut f), RUN, &[], &helpers).unwrap();
    assert!(
        text.starts_with("no `::warning` line in the 2 logs that were read; not read: 1 (crate"),
        "{text}"
    );
    f.forget_log(1);
    f.forget_log(2);
    let (_, text) = warnings_of(&mut client(&mut f), RUN, &[], &helpers).unwrap();
    assert!(
        text.starts_with("not measured whether there is any `::warning` line: no log was read"),
        "{text}"
    );
    assert_eq!(value["warnings"][0]["helper"], true);
}

/// The words by which `runs log --warnings` knows a helper that is out, against the lines that say so, each read from the file that writes it.
#[test]
fn every_line_that_says_a_helper_is_out_is_known_as_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
    let file: toml::Table = read("docs/runs.toml").parse().unwrap();
    let helpers: Vec<String> = file["warnings"]["helpers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap().to_lowercase())
        .collect();
    for (file, says) in [
        (
            "tools/paddock-dev/src/ci_setup_rust.rs",
            "the compile cache lives and dies with the job",
        ),
        ("tools/paddock-dev/src/ci_setup_rust.rs", "the build runs without the compile cache"),
        (
            "tools/paddock-dev/src/ci_host/sccache_stats.rs",
            "the S3 timeout guard cut or refused requests",
        ),
        ("tools/paddock-dev/src/ci_host/sccache_stats.rs", "S3 writes refused"),
        ("conformance/ci/dev-tool-cache.sh", "Actions cache service ${url} did not answer"),
    ] {
        let text = read(file);
        let lines: Vec<&str> = text.lines().filter(|l| l.contains(says)).collect();
        assert!(!lines.is_empty(), "{file} no longer says \"{says}\"");
        assert!(
            !lines.iter().any(|l| l.contains("::notice::")),
            "{file}: a helper that is out is a warning"
        );
        let (found, _) = super::warnings::collect([("crate", vec![format!("::warning::{says}")])], &helpers);
        assert!(found[0].helper, "{says} is not in [warnings] helpers of docs/runs.toml");
    }
}

/// Such a warning names its cause in the line below it; alone it is half a sentence.
#[test]
fn a_warning_that_ends_with_a_colon_goes_on_in_the_next_line() {
    let of = |log: &str| super::warnings::lines(log);
    assert_eq!(
        of("::warning::the last 1:\n  no answer \nmore"),
        ["::warning::the last 1: no answer …"]
    );
    assert_eq!(of("::warning::whole\nnext"), ["::warning::whole"]);
    assert_eq!(
        of("::warning::a:\n::warning::b"),
        ["::warning::a:", "::warning::b"],
        "each warning is its own"
    );
    assert_eq!(of("::warning::a:"), ["::warning::a:"], "the log ends there");
    for command in ["::error::b", "::group::b", "##[error]Process completed with exit code 1."] {
        let log = format!("::warning::a:\n{command}");
        assert_eq!(of(&log), ["::warning::a:"], "{command} is for the runner");
    }
}

/// What would end a command goes to the runner as a code, and a person reads the sign.
#[test]
fn a_warning_is_read_as_it_was_meant() {
    let collect = |of: &[(&'static str, &[&str])]| {
        let logs = of
            .iter()
            .map(|(job, l)| (*job, l.iter().map(|l| format!("::warning::{l}")).collect()));
        super::warnings::collect(logs, &[]).0
    };
    let [one] = &collect(&[("a", &["72%25 used,%0Awhich is%0D%0Amuch; %250A"])])[..] else {
        panic!("one warning")
    };
    assert_eq!(one.text, "72% used, which is  much; %0A");
    for (of, differs) in [
        ([("a", &["load 63 on 14"][..]), ("b", &["load 63 on 14"])], false),
        ([("a", &["load 63 on 14"]), ("b", &["load 80 on 30"])], true),
    ] {
        let all = collect(&of);
        assert_eq!((all.len(), all[0].times, all[0].differs), (1, 2, differs));
        let looked = crate::looked::Looked::at(of, "log", "logs");
        let text = super::warnings::text(&all, &Default::default(), &BTreeMap::new(), &looked).join("\n");
        let want = if differs {
            "(2 times, also with other numbers)"
        } else {
            "(2 times)"
        };
        assert!(text.contains(want), "{text}");
    }
}

/// The launcher gives a step's programs a file for what they reused, and a step that runs tests would get invented facts from them. Cargo and
/// nextest take the variable from the root `.cargo/config.toml`; without that entry this test is red.
#[test]
fn a_test_run_has_no_file_to_tell_facts_to() {
    assert_eq!(std::env::var("DEVKIT_FACTS_FILE").as_deref(), Ok(""));
}

/// Two lists speak of the same programs: `[kinds]` of docs/runs.toml, whose starts are recorded, and `run`'s list of those whose arguments
/// may be kept. A program that is recorded by name shows its command too, but for a shell, whose arguments are a program of their own.
#[test]
fn the_arguments_of_every_recorded_tool_but_a_shell_may_be_kept() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/runs.toml");
    let file: toml::Table = std::fs::read_to_string(file).unwrap().parse().unwrap();
    let known: Vec<&str> = paddock_run::safe::known_tools().collect();
    let kinds = file["kinds"].as_table().unwrap().values().flat_map(|l| l.as_array().unwrap());
    let missing: Vec<&str> = kinds.map(|p| p.as_str().unwrap()).filter(|p| !known.contains(p)).collect();
    assert_eq!(missing, ["bash", "pwsh"]);
}

/// Another reader takes the same facts typed, and the machine's fault with them: a list of runners that cannot be read excuses nothing.
#[test]
fn a_red_job_carries_whether_the_machine_was_at_fault() {
    use crate::ci_runs::infra::Fault;
    use crate::ci_runs::replay::dir_of;
    const RUNNERS: &str = "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1";
    let faults = |f: &mut Fake, run| -> Vec<_> {
        let run = red_jobs(&mut client(f), run, &[], None).unwrap();
        run.red.into_iter().map(|j| j.fault).collect()
    };
    let mut own = red_run().with(RUNNERS, json!({"total_count": 0, "runners": []}));
    assert_eq!(faults(&mut own, RUN), [Ok(Fault::Real)]);
    let mut f = Fake::from_dir(&dir_of("runner-lost"), "example/paddock");
    let lost = faults(&mut f, 10237);
    assert!(lost.iter().any(|f| matches!(f, Ok(Fault::RunnerLost(_)))), "{lost:?}");
    f.remove_json(RUNNERS);
    f.error(RUNNERS, "HTTP 502");
    let unread = faults(&mut f, 10237);
    assert!(
        unread
            .iter()
            .any(|f| matches!(f, Ok(Fault::RunnerNotKnown(why)) if why.contains("502"))),
        "{unread:?}"
    );
}

/// The red job of a long run can stand on the second page of its jobs. When that page has no list, "none is red" would be a guess.
#[test]
fn a_run_whose_second_page_of_jobs_is_missing_is_not_called_one_without_a_red_job() {
    let mut f = red_run();
    let page = |n| format!("{API}/runs/{RUN}/jobs?limit=50&page={n}");
    let green: Vec<Value> = (101..=150).map(|id| job(id, &format!("job {id}"), "success", json!([]))).collect();
    let red = job(
        1,
        "crate (linux)",
        "failure",
        json!([step("Build", "failure", "10:00:50", "10:02:01")]),
    );
    f.json(&page(1), json!({"total_count": 51, "jobs": green}));
    f.json(&page(2), json!({"total_count": 51, "jobs": [red]}));
    let of = red_jobs(&mut client(&mut f), RUN, &[], None).unwrap();
    assert_eq!(of.red.len(), 1, "{of:?}");
    f.json(&page(2), json!({"total_count": 51}));
    let why = red_jobs(&mut client(&mut f), RUN, &[], None).unwrap_err();
    assert!(why.ends_with("never as a whole: page 2 holds no list"), "{why}");
}

/// Twenty runs are read for one page: the caller has the list of failed jobs already, and gives the same answer without asking again.
#[test]
fn a_list_of_failed_jobs_that_is_there_already_is_not_asked_for_again() {
    let list = format!("{API}/jobs?status=failure&limit=50&page=1");
    let mut f = red_run();
    earlier(&mut f, &[(6, "crate (windows)", RED_LOG)]);
    let asked = red_jobs(&mut client(&mut f), RUN, &[], None).unwrap();
    assert!(
        asked.red[0].seen_before.as_ref().unwrap().contains(": run 6, crate (windows)"),
        "{asked:?}"
    );
    let day = |d| (crate::rfc3339::parse_ms(&format!("2026-12-{d}T00:00:00Z")).unwrap() * 1000.0) as i64;
    let mut all = client(&mut f).failed_jobs_between(day("01"), day("24")).unwrap();
    // One from before the days that are looked at.
    let mut old = all[0].clone();
    (old.run, old.times.id, old.times.created) = (5, 105, Some(day("10")));
    f.log(105, RED_LOG);
    all.push(old);
    f.remove_json(&list);
    let given = red_jobs(&mut client(&mut f), RUN, &[], Some(&Ok(all))).unwrap();
    assert_eq!(given, asked);
    let not = red_jobs(&mut client(&mut f), RUN, &[], Some(&Err("HTTP 502".into()))).unwrap();
    assert_eq!(not.red[0].seen_before, Err("HTTP 502".into()));
}

/// The logs with the reason are read by then, so a server that no longer answers takes only the programs from the view.
#[test]
fn a_list_of_what_the_run_sent_that_cannot_be_read_leaves_the_reasons_in_the_view() {
    let mut f = red_run();
    f.error(&format!("{API}/runs/{RUN}/artifacts?limit=50&page=1"), "HTTP 502");
    let (_, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(text.contains("cannot find value `x` in this scope"), "{text}");
    let not = "not measured: the list of what the run sent cannot be read: HTTP 502";
    assert!(text.contains(&format!("  its programs are {not}")), "{text}");
    // Asked for nothing but the programs, there is no answer: a script reads the exit code.
    let why = programs_of(&mut client(&mut f), RUN, &[]).unwrap_err();
    assert!(
        why.starts_with("not measured whether there is any program: no job record was read; not read: 3 (crate"),
        "{why}"
    );
    assert_eq!(
        why.matches("the list of what the run sent cannot be read: HTTP 502").count(),
        3,
        "{why}"
    );
    // What compiling cost without a helper has its reason too.
    f.log(
        1,
        "2026-12-23T10:00:05.0000000Z ::warning::the build runs without the compile cache.\n",
    );
    let (value, text) = warnings_of(&mut client(&mut f), RUN, &[], &["without the compile cache".into()]).unwrap();
    let why = "crate (linux): the list of what the run sent cannot be read: HTTP 502";
    assert!(text.contains(why), "{text}");
    assert!(
        value["notMeasured"]
            .to_string()
            .contains("crate (linux): what it compiled: the list"),
        "{value}"
    );
}

/// The attempt is asked only for a job whose record is not on the list.
#[test]
fn a_run_that_does_not_say_its_attempt_still_shows_the_records_on_the_list() {
    let mut f = red_run();
    let of_run = format!("{API}/runs/{RUN}");
    f.remove_json(&of_run);
    f.error(&of_run, "HTTP 502");
    let (_, text) = programs_of(&mut client(&mut f), RUN, &["linux".into(), "docs".into()]).unwrap();
    let not = "  not measured: it sent no record, and which attempt the run is at cannot be read: HTTP 502";
    assert_eq!(text.matches(not).count(), 1, "only the job without a record on the list: {text}");
    let (_, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
    assert!(
        text.contains("cannot find value `x` in this scope") && !text.contains("HTTP 502"),
        "{text}"
    );
}

/// Without its log nobody knows a failed test of the job, and "no failed test" would be a guess.
#[test]
fn a_red_job_without_its_log_says_that_its_tests_are_not_known() {
    let mut f = red_run();
    for lost in [None, Some("HTTP 502")] {
        match lost {
            None => f.forget_log(1),
            Some(e) => f.fail(1, e),
        }
        let red = red_jobs(&mut client(&mut f), RUN, &[], None).unwrap().red;
        let why = red[0].tests_cut.as_deref().unwrap_or_default();
        let want = lost.map_or("the server has no log of it".into(), |e| format!("its log cannot be read: {e}"));
        assert!(red[0].id == 1 && red[0].failed.is_empty() && why == want, "{red:?}");
        let (said, text) = errors(&mut client(&mut f), RUN, &[]).unwrap();
        assert!(
            text.contains(&format!("more may have failed: {want}")) && said["failed"][0]["testsNotMeasured"] == json!(want),
            "{said} {text}"
        );
    }
}
