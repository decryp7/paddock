// ci-runs-reader: a stand-in server answers the run list in these tests; no verdict is read here
use super::*;
use crate::ci_runs::replay::FIRST_RED_SHAPES;
use crate::ci_runs::testutil::Fake;
use crate::http::Http;
use crate::wait::{CiRunProbe, Clock, Outcome, wait_for};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const SIX_REDS: &str = FIRST_RED_SHAPES[0];
const RESTART: &str = FIRST_RED_SHAPES[1];
const REPO: &str = "example/paddock";
const SERVER: &str = "https://gitea.invalid";

// ---- the judgement, as a table ----

fn red_test() -> Facts {
    Facts {
        shows: LogShows::Failure("Job failed".into()),
        fault: Fault::Real,
        follows: false,
        began_without_action: false,
        findings: Findings {
            failed: ["bin a::t".to_string()].into(),
            ..Findings::default()
        },
        blind: None,
        only_tests: Ok(()),
        error: FirstError::Cause("panicked".into()),
    }
}

fn no_tests(error: FirstError) -> Facts {
    Facts {
        findings: Findings::default(),
        error,
        ..red_test()
    }
}

fn flaky() -> Facts {
    Facts {
        findings: Findings {
            flaky: ["bin a::t".to_string()].into(),
            ..Findings::default()
        },
        error: FirstError::Failed("error: test run failed".into()),
        ..red_test()
    }
}

/// What a row expects, without the words.
#[derive(Debug, PartialEq)]
enum Is {
    Real { cause: bool },
    Flaky,
    Infra,
    Unknown { again: bool },
}

fn is(j: &Judgement) -> Is {
    match j {
        Judgement::Real { cause_known, .. } => Is::Real { cause: *cause_known },
        Judgement::Flaky(_) => Is::Flaky,
        Judgement::Infra(_) => Is::Infra,
        Judgement::NotKnown { again, .. } => Is::Unknown { again: *again },
    }
}

#[test]
fn a_job_is_a_real_red_only_with_proof_in_its_own_log() {
    let rows: Vec<(&str, Facts, Is)> = vec![
        ("a test failed both tries", red_test(), Is::Real { cause: true }),
        (
            "a lint names its cause",
            no_tests(FirstError::Cause("error[E0425]".into())),
            Is::Real { cause: true },
        ),
        (
            "a step only says it failed",
            no_tests(FirstError::Failed("failed (exit 1)".into())),
            Is::Real { cause: false },
        ),
        (
            "nothing in the step is an error",
            no_tests(FirstError::NotFound("none".into())),
            Is::Unknown { again: false },
        ),
        ("only flaky tests", flaky(), Is::Flaky),
        (
            "flaky tests and another step",
            Facts {
                only_tests: Err(StepProblem::Other("Clippy".into())),
                error: FirstError::Cause("error: unused".into()),
                ..flaky()
            },
            Is::Real { cause: true },
        ),
        (
            "flaky tests, and which steps failed can't be told",
            Facts {
                only_tests: Err(StepProblem::Unknown("no steps".into())),
                ..flaky()
            },
            Is::Unknown { again: false },
        ),
        (
            "no log",
            Facts {
                shows: LogShows::Missing,
                ..red_test()
            },
            Is::Unknown { again: true },
        ),
        (
            "no log that can be read",
            Facts {
                fault: Fault::LogNotRead,
                ..red_test()
            },
            Is::Unknown { again: true },
        ),
        (
            "a log that stops early",
            Facts {
                shows: LogShows::Unfinished("cut".into()),
                ..red_test()
            },
            Is::Unknown { again: true },
        ),
        (
            "a log without a failure",
            Facts {
                shows: LogShows::Passed,
                ..red_test()
            },
            Is::Unknown { again: false },
        ),
        (
            "a fault of the server",
            Facts {
                fault: Fault::Infra("upload"),
                ..red_test()
            },
            Is::Infra,
        ),
        (
            "a runner that is gone",
            Facts {
                fault: Fault::RunnerLost("r".into()),
                ..red_test()
            },
            Is::Infra,
        ),
        (
            "runners that can't be read",
            Facts {
                fault: Fault::RunnerNotKnown("503".into()),
                ..red_test()
            },
            Is::Unknown { again: true },
        ),
        (
            "it reports another job",
            Facts {
                follows: true,
                ..red_test()
            },
            Is::Infra,
        ),
        (
            "it began without an action",
            Facts {
                began_without_action: true,
                ..red_test()
            },
            Is::Unknown { again: false },
        ),
        (
            "a test that could not look",
            Facts {
                blind: Some("not measured".into()),
                ..no_tests(FirstError::Cause("x".into()))
            },
            Is::Unknown { again: false },
        ),
        (
            "a report that can't be read",
            Facts {
                findings: Findings {
                    broken: Some("cut".into()),
                    ..red_test().findings
                },
                ..red_test()
            },
            Is::Unknown { again: true },
        ),
    ];
    for (name, facts, want) in rows {
        assert_eq!(is(&judge(&facts)), want, "{name}");
    }
}

#[test]
fn what_follows_depends_on_what_the_run_is_for() {
    use Act::{Go, Stop, Tell};
    let real = judge(&red_test());
    let unexplained = judge(&no_tests(FirstError::Failed("failed".into())));
    let flaky = judge(&flaky());
    let infra = judge(&Facts {
        fault: Fault::Infra("upload"),
        ..red_test()
    });
    let unknown = judge(&Facts {
        shows: LogShows::Missing,
        ..red_test()
    });
    // The run's role; a real red, one without a reason, flaky and reached, flaky and not reached, flaky and not known, infra, not known.
    let rows = [
        (Role::Trial, [Tell, Tell, Tell, Go, Go, Go, Go]),
        (Role::Other, [Tell, Tell, Tell, Go, Go, Go, Go]),
        (Role::Landing, [Stop, Go, Go, Go, Go, Go, Go]),
        (Role::Rule54, [Go; 7]),
        (Role::Main, [Go; 7]),
        (Role::Scheduled, [Go; 7]),
    ];
    for (role, want) in rows {
        let got = [
            act(role, &real, None),
            act(role, &unexplained, None),
            act(role, &flaky, Some(true)),
            act(role, &flaky, Some(false)),
            act(role, &flaky, None),
            act(role, &infra, Some(true)),
            act(role, &unknown, Some(true)),
        ];
        assert_eq!(got, want, "{role:?}");
    }
}

// ---- recorded runs, played back as they went ----

/// A server that shows a recorded run as it was at a time: a job that had not ended yet still runs, and its log is not there.
struct AsItWent {
    fake: Fake,
    run: u64,
    at: Rc<Cell<f64>>,
    ends: Vec<(u64, f64)>,
    /// A change to what the run's own answer says, for another role.
    also: Value,
    /// A job whose log the server does not give.
    without_log: Option<u64>,
}

fn ms(v: &Value) -> f64 {
    crate::rfc3339::parse_ms(v.as_str().unwrap_or("")).unwrap_or(0.0)
}

impl Http for AsItWent {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        let mut v = self.fake.get_json(url, token)?;
        let now = self.at.get();
        if url.ends_with(&format!("/runs/{}", self.run)) {
            for (k, to) in self.also.as_object().into_iter().flatten() {
                v[k] = to.clone();
            }
            if self.ends.iter().any(|(_, end)| *end > now) {
                v["status"] = json!("in_progress");
                v["conclusion"] = Value::Null;
            }
        }
        for j in v["jobs"].as_array_mut().into_iter().flatten() {
            if ms(&j["completed_at"]) > now {
                j["status"] = json!("in_progress");
                j["conclusion"] = Value::Null;
                j["completed_at"] = Value::Null;
                j["steps"] = json!([]);
            }
        }
        Ok(v)
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        let of = |id: u64| url.contains(&format!("/jobs/{id}/"));
        if self.ends.iter().any(|(id, end)| of(*id) && *end > self.at.get()) || self.without_log.is_some_and(of) {
            return Err("error: 404".into());
        }
        self.fake.get_text(url, token)
    }
    fn get_bytes(&mut self, url: &str, token: &str, max: u64) -> Result<Vec<u8>, String> {
        self.fake.get_bytes(url, token, max)
    }
}

struct RunClock {
    began: f64,
    at: Rc<Cell<f64>>,
}
impl Clock for RunClock {
    fn elapsed(&self) -> Duration {
        Duration::from_millis((self.at.get() - self.began) as u64)
    }
    fn sleep(&mut self, d: Duration) {
        self.at.set(self.at.get() + d.as_millis() as f64);
    }
    fn now_unix(&self) -> Option<u64> {
        None
    }
}

struct Played {
    outcome: Outcome,
    said: String,
    /// Minutes since the first job began.
    ended: f64,
    /// The run's own length in minutes.
    whole: f64,
}

struct Play {
    also: Value,
    without_log: Option<u64>,
    touched: fn() -> Option<Touched>,
    tells: bool,
}

const AS_RECORDED: Play = Play {
    also: Value::Null,
    without_log: None,
    touched: || Some(Touched::default()),
    tells: true,
};

fn play(shape: &str, run: u64, how: Play) -> Played {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/runs")
        .join(shape);
    let jobs: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("jobs-{run}.json"))).unwrap()).unwrap();
    let jobs = jobs["jobs"].as_array().unwrap();
    let ends: Vec<(u64, f64)> = jobs.iter().map(|j| (j["id"].as_u64().unwrap(), ms(&j["completed_at"]))).collect();
    let began = jobs
        .iter()
        .map(|j| ms(&j["started_at"]))
        .filter(|t| *t > 1e12)
        .fold(f64::MAX, f64::min);
    let last = ends.iter().map(|e| e.1).fold(0.0, f64::max);
    let at = Rc::new(Cell::new(began));
    let mut http = AsItWent {
        fake: Fake::from_dir(&dir, REPO),
        run,
        at: at.clone(),
        ends,
        also: how.also,
        without_log: how.without_log,
    };
    let touched = move |_: &mut Client, _: &RunInfo| (how.touched)();
    let mut teller = Teller::new(&touched);
    let probe = CiRunProbe::new(&mut http, SERVER, REPO, run, "t".into());
    let mut probe = if how.tells { probe.telling(&mut teller) } else { probe };
    let mut said = Vec::new();
    let mut clock = RunClock { began, at: at.clone() };
    let outcome = wait_for(
        &mut probe,
        &mut clock,
        Duration::from_secs(4 * 3600),
        crate::ci_runs::run_test::POLL,
        &mut said,
    );
    Played {
        outcome,
        said: String::from_utf8(said).unwrap(),
        ended: (at.get() - began) / 60_000.0,
        whole: (last - began) / 60_000.0,
    }
}

/// Run 14602: six red jobs, the first ended 16.7 minutes after the run began, the run 43.8.
#[test]
fn a_recorded_trial_is_told_within_a_look_of_its_first_red_job() {
    let p = play(SIX_REDS, 14602, AS_RECORDED);
    let Outcome::Told { detail, .. } = &p.outcome else {
        panic!("{:?}\n{}", p.outcome, p.said)
    };
    for words in [
        "run 14602",
        "paddock-dev (ubuntu-latest, 1/3)",
        "local_sccache::tests::every_lockfile_of_the_repository_has_a_cc_inside_the_documented_range",
        "first error: panicked at src/local_sccache.rs:3844:13: kit/Cargo.lock locks cc",
    ] {
        assert!(detail.contains(words), "{words}: {detail}");
    }
    assert!((16.7..17.05).contains(&p.ended), "told after {} of {} minutes", p.ended, p.whole);
    assert!(p.whole > 43.0, "{}", p.whole);
}

/// A passed test prints its panic too, and a test that ran out of time has none: then the step's own line stays.
#[test]
fn a_failed_test_speaks_for_itself_and_no_other_test_does() {
    let panic = |test: &str, line: u32| {
        format!(
            "    thread '{test}' (7) panicked at src/a.rs:{line}:5:\n    assertion `left == right` failed: the sum\n      left: 1\n     right: 2\n    note: run with `RUST_BACKTRACE=1`\n"
        )
    };
    let log = format!(
        "        PASS [   0.1s] (1/3) bin a::expected\n{}        FAIL [   0.1s] (2/3) bin a::t\n{}        TIMEOUT [   9.1s] (3/3) bin a::slow\n",
        panic("a::expected", 3),
        panic("a::t", 9)
    );
    let of = |tests: &[&str]| own_words(&log, &tests.iter().map(ToString::to_string).collect());
    let said = "panicked at src/a.rs:9:5: assertion `left == right` failed: the sum; left: 1; right: 2";
    assert_eq!(of(&["bin a::t"]).as_deref(), Some(said));
    assert_eq!(of(&["bin a::slow", "bin a::t"]).as_deref(), Some(said));
    assert_eq!(of(&["bin a::slow"]), None);
    let long = log.replace("the sum", &"x".repeat(1000));
    let cut = own_words(&long, &["bin a::t".to_string()].into()).unwrap();
    assert!(cut.chars().count() <= WORDS + 3 && cut.ends_with("..."), "{cut}");
}

/// The jobs `crate` and `kit` go on with their tests after a red Clippy: whoever repairs only the test meets Clippy in the next run.
#[test]
fn an_error_before_the_red_test_is_told_with_it() {
    const JOB: u64 = 98620;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/runs")
        .join(SIX_REDS);
    let clippy = "2026-12-31T00:14:20.1000000Z error: unused variable: `x`\n\
        2026-12-31T00:14:20.1000001Z   --> src/a.rs:3:9\n\
        2026-12-31T00:14:20.2000000Z ##[error]Process completed with exit code 101.\n";
    let log = std::fs::read_to_string(dir.join(format!("log-{JOB}.txt"))).unwrap();
    let tests_begin = log.find("2026-12-31T00:14:31").unwrap();
    let told = |clippy_is_red: bool| {
        let mut fake = Fake::from_dir(&dir, REPO);
        if clippy_is_red {
            fake.log(JOB, &format!("{}{clippy}{}", &log[..tests_begin], &log[tests_begin..]));
        }
        let mut client = Client::new(&mut fake, SERVER, REPO, "t");
        let run = client.run(14602).unwrap().unwrap();
        let mut job = client.all_jobs(14602).unwrap().unwrap().into_iter().find(|j| j.id == JOB).unwrap();
        if clippy_is_red {
            let step = step_log::StepSpan {
                name: "Clippy".into(),
                started: Some("2026-12-31T00:14:20Z".into()),
                completed: Some("2026-12-31T00:14:21Z".into()),
            };
            job.failed_steps.insert(0, step.name.clone());
            job.failed_spans.insert(0, step);
        }
        what(&judge_job(&mut client, &mut infra::Classifier::default(), &run, &job).unwrap())
    };
    let test = "panicked at src/local_sccache.rs:3844:13: kit/Cargo.lock locks cc";
    let both = told(true);
    let first =
        "first error: error: unused variable: `x` at src/a.rs:3:9; then a test panicked at src/local_sccache.rs:3844:13: kit/Cargo.lock";
    assert!(both.contains(first), "{both}");
    assert!(told(false).contains(&format!("first error: {test}")));
}

/// The control: a wait for the run's end is not told, so the time above is the telling's.
#[test]
fn a_wait_for_the_end_of_the_run_is_not_ended_by_a_red_job() {
    let p = play(
        SIX_REDS,
        14602,
        Play {
            tells: false,
            ..AS_RECORDED
        },
    );
    assert!(
        matches!(&p.outcome, Outcome::Failed { detail, .. } if detail == "run 14602 finished: failure"),
        "{:?}",
        p.outcome
    );
    assert!(p.ended >= p.whole, "{} of {}", p.ended, p.whole);
}

/// Run 13801: the server was restarted while it went. Jobs could not get an action, and one test needed a second try.
#[test]
fn a_restart_of_the_server_tells_nothing() {
    let p = play(RESTART, 13801, AS_RECORDED);
    assert!(
        matches!(&p.outcome, Outcome::Failed { detail, .. } if detail.contains("finished")),
        "{:?}\n{}",
        p.outcome,
        p.said
    );
    assert!(p.ended >= p.whole, "{} of {}", p.ended, p.whole);
    for job in ["tools and shared scripts", "crate (windows-latest)", "app spotter (ubuntu-latest)"] {
        assert_eq!(p.said.matches(&format!("job {job:?} failed")).count(), 1, "{job}, once: {}", p.said);
    }
}

/// The same run with a change that reaches the flaky test: that is told, because the trial can't become green any more.
#[test]
fn a_flaky_test_that_the_change_reaches_is_told_in_a_trial() {
    let all = || {
        Some(Touched {
            all: true,
            ..Touched::default()
        })
    };
    let p = play(
        RESTART,
        13801,
        Play {
            touched: all,
            also: json!({"path": "ci.yml@refs/heads/trial/x", "head_branch": "trial/x"}),
            ..AS_RECORDED
        },
    );
    assert!(
        matches!(&p.outcome, Outcome::Told { detail, .. } if detail.contains("a_load_replaced_by_another_navigation_names_it")),
        "{:?}\n{}",
        p.outcome,
        p.said
    );
}

#[test]
fn a_nightly_and_a_push_to_main_go_on_to_their_end() {
    for also in [
        json!({"event": "schedule", "path": "nightly.yml@refs/heads/x", "head_branch": "x"}),
        json!({"event": "push", "path": "ci.yml@refs/heads/main", "head_branch": "main"}),
    ] {
        let p = play(
            SIX_REDS,
            14602,
            Play {
                also: also.clone(),
                ..AS_RECORDED
            },
        );
        assert!(matches!(&p.outcome, Outcome::Failed { .. }), "{also}: {:?}", p.outcome);
    }
}

/// The first red job's log is not there: that job is "not known", said, and the next real red is told.
#[test]
fn a_job_without_a_log_is_not_known_and_ends_nothing() {
    let p = play(
        SIX_REDS,
        14602,
        Play {
            without_log: Some(98620),
            ..AS_RECORDED
        },
    );
    assert!(
        matches!(&p.outcome, Outcome::Told { detail, .. } if detail.contains("crate (ubuntu-latest, 1/3)")),
        "{:?}",
        p.outcome
    );
    assert!(
        p.said
            .contains("job \"paddock-dev (ubuntu-latest, 1/3)\" failed; whether the code is at fault is not known"),
        "{}",
        p.said
    );
}

/// The jobs can't be read at all: the wait says so once and still ends with the run.
#[test]
fn a_job_list_that_cannot_be_read_does_not_break_the_wait() {
    struct NoJobs(u32);
    impl Http for NoJobs {
        fn get_json(&mut self, url: &str, _: &str) -> Result<Value, String> {
            if url.contains("/jobs") {
                return Err("curl: (28) timed out".into());
            }
            self.0 += 1;
            let done = self.0 > 4;
            Ok(
                json!({"id": 7, "event": "workflow_dispatch", "path": "ci.yml@refs/heads/trial/x", "status": if done { "completed" } else { "in_progress" }, "conclusion": if done { "success" } else { "" }}),
            )
        }
    }
    let mut http = NoJobs(0);
    let none = |_: &mut Client, _: &RunInfo| None;
    let mut teller = Teller::new(&none);
    let mut probe = CiRunProbe::new(&mut http, SERVER, REPO, 7, "t".into()).telling(&mut teller);
    let at = Rc::new(Cell::new(0.0));
    let mut said = Vec::new();
    let outcome = wait_for(
        &mut probe,
        &mut RunClock { began: 0.0, at },
        paddock_testkit::HANG_GUARD,
        crate::ci_runs::run_test::POLL,
        &mut said,
    );
    let said = String::from_utf8(said).unwrap();
    assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}\n{said}");
    assert_eq!(said.matches("whether one is red is not known").count(), 1, "{said}");
}

/// Run 15278, which the server forgot (roadmap 2039): whoever waits for it is told once in nine looks, and the wait goes on.
#[test]
fn a_run_that_stands_still_is_said_once_and_the_wait_goes_on() {
    let dir = crate::ci_runs::replay::dir_of("server-forgot-a-job");
    let mut http = Fake::from_dir(&dir, REPO);
    let older = json!({"total_count": 1, "workflow_runs": [{"id": 15278, "path": "ci.yml@refs/heads/x", "event": "workflow_dispatch",
        "status": "in_progress", "created_at": "2027-01-01T04:43:48Z"}]});
    http.json(&format!("{SERVER}/api/v1/repos/{REPO}/actions/runs?limit=50&page=1"), older);
    let none = |_: &mut Client, _: &RunInfo| None;
    let mut teller = Teller::new(&none);
    let mut probe = CiRunProbe::new(&mut http, SERVER, REPO, 15278, "t".into()).telling(&mut teller);
    let at = Rc::new(Cell::new(0.0));
    let mut said = Vec::new();
    let max = crate::ci_runs::run_test::POLL * 8;
    let outcome = wait_for(
        &mut probe,
        &mut RunClock { began: 0.0, at },
        max,
        crate::ci_runs::run_test::POLL,
        &mut said,
    );
    let said = String::from_utf8(said).unwrap();
    assert!(matches!(outcome, Outcome::TimedOut { .. }), "{outcome:?}\n{said}");
    assert_eq!(said.matches("Run 15278 stands still since 04:48 UTC").count(), 1, "{said}");
}
