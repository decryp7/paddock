// ci-runs-reader: the tests serve a recorded run and pages of our own writer; no pass/fail verdict on a commit
//! The runs beside each other are invented, their pages are what [`report_file::write`] makes of them. The server's list holds the recorded run
//! 13480 under other numbers.

use super::compare::{Against, BACK, Comparison, LEAST, Said, of, read};
use super::earlier_pages::EarlierPages;
use super::page::sample;
use super::read_tests::{PASSED, SERVER, server};
use super::report::{Asked, Counted, Job, JobAt, Kind, Outcome, Report, Time, TimePart};
use super::report_file;
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::testutil::Fake;
use crate::shown::Known;
use paddock_run::mask::Secrets;
use serde_json::{Value, json};
use std::path::Path;

const S: i64 = 1_000_000;

fn beside(own: &Report, all: &[Report]) -> Known<Comparison> {
    of(own, &Ok(all.to_vec()), &Secrets::default())
}

/// A job that passed: it was made at 0, waited `waited` seconds and took `took`.
fn job(name: &'static str, waited: i64, took: i64, tests: Option<u64>) -> Job {
    Job {
        created: Ok(0),
        started: Ok(Some(waited * S)),
        ended: Ok(Some((waited + took) * S)),
        tests: Ok(tests.map(counted)),
        ..sample::job(name, Outcome::Passed)
    }
}

fn counted(ran: u64) -> Counted {
    Counted { ran, left_out: 0 }
}

fn run(id: u64, jobs: Vec<Job>) -> Report {
    let mut r = sample::report(jobs);
    (r.run.id, r.run.created) = (id, Ok(0));
    r.run.workflow = "ci.yml".into();
    r
}

/// Earlier runs of one job of 100 tests that took so many seconds.
fn took(all: &[i64]) -> Vec<Report> {
    let one = |(n, took): (usize, &i64)| run(100 - n as u64, vec![job("a", 5, *took, Some(100))]);
    all.iter().enumerate().map(one).collect()
}

fn why<T: std::fmt::Debug>(it: Known<T>) -> String {
    it.unwrap_err().as_str().to_string()
}

/// Why the job `name` is compared with nothing.
fn not(c: &Comparison, name: &str) -> String {
    let (_, why) = c
        .not
        .iter()
        .find(|(job, _)| job.as_str() == name)
        .unwrap_or_else(|| panic!("{c:?}"));
    why.as_str().to_string()
}

#[test]
fn a_time_is_shorter_or_longer_only_clearly_outside_of_all_the_earlier_ones() {
    use Said::{AsUsual, Faster, Slower};
    let of = |here: i64, earlier: &[i64]| {
        let c = beside(&run(200, vec![job("a", 5, here, Some(100))]), &took(earlier)).unwrap();
        let a = c.jobs[0].held.took;
        let whole = c.run.unwrap();
        assert_eq!(whole.said(), Some(whole.took.said()), "every job is counted");
        let whole = whole.took;
        assert_eq!(whole.here, (here + 5) * S, "the run has the wait too");
        assert_eq!(whole.of, a.of, "the run stands beside as many");
        (a.said(), a.longer() / S, a.of)
    };
    for (here, earlier, said) in [
        // The middle one is 200: 25 % of it are 50 s.
        (200, &[180, 200, 220][..], (AsUsual, 0, 3)),
        (249, &[180, 200, 220], (AsUsual, 49, 3)),
        (250, &[180, 200, 220], (Slower, 50, 3)),
        (151, &[180, 200, 220], (AsUsual, -49, 3)),
        (150, &[180, 200, 220], (Faster, -50, 3)),
        // Far from the middle one, but one of the others took as long.
        (300, &[180, 200, 300], (AsUsual, 100, 3)),
        (100, &[100, 200, 220], (AsUsual, -100, 3)),
        // Of a short job 25 % are nothing: 30 s at least.
        (39, &[10, 10, 10], (AsUsual, 29, 3)),
        (40, &[10, 10, 10], (Slower, 30, 3)),
        // The middle of four lies between two.
        (300, &[100, 120, 140, 160], (Slower, 170, 4)),
    ] {
        assert_eq!(of(here, earlier), said, "{here} beside {earlier:?}");
    }
    // The newest five count, not the sixth.
    assert_eq!(of(300, &[200, 200, 200, 200, 200, 300]), (Slower, 100, BACK));
}

#[test]
fn fewer_than_three_of_the_same_work_are_no_comparison() {
    let own = run(200, vec![job("a", 5, 90, Some(100))]);
    let says = |n| why(beside(&own, &took(&[60; 5][..n])));
    assert_eq!(
        says(0),
        "no earlier run of the whole work kept a page, and 3 are needed to say what is usual"
    );
    assert_eq!(
        says(1),
        "only 1 earlier run of the whole work kept a page, and 3 are needed to say what is usual"
    );
    assert_eq!(
        says(LEAST - 1),
        "only 2 earlier runs of the whole work kept a page, and 3 are needed to say what is usual"
    );
    assert_eq!(beside(&own, &took(&[60; LEAST])).unwrap().runs, [100, 99, 98]);
}

#[test]
fn a_run_for_a_part_of_the_work_or_a_stopped_one_is_compared_with_nothing_and_stands_beside_none() {
    type Change = fn(&mut Report);
    let odd: [(&str, Change); 4] = [
        ("it was started for a part of the work", |r| {
            r.run.asked = Asked::FailedOf(7);
        }),
        ("a person chose which tests it ran", |r| r.run.workflow = "run-test.yml".into()),
        ("it was stopped, or it is not over", |r| r.jobs[0].outcome = Outcome::Cancelled),
        ("it was stopped, or it is not over", |r| r.jobs[0].outcome = Outcome::Open),
    ];
    for (says, make) in odd {
        let mut own = run(200, vec![job("a", 5, 90, None)]);
        make(&mut own);
        assert_eq!(why(beside(&own, &took(&[60; 5]))), says);
        let mut all = took(&[60; LEAST]);
        make(&mut all[0]);
        let own = run(200, vec![job("a", 5, 90, None)]);
        assert!(why(beside(&own, &all)).starts_with("only 2 earlier runs"), "{says}");
    }
}

#[test]
fn a_job_is_compared_only_with_about_as_many_tests_and_only_when_it_passed() {
    let with = |own: Job, tests: [Option<u64>; 3]| {
        let all: Vec<Report> = tests.into_iter().map(|t| run(1, vec![job("a", 5, 60, t)])).collect();
        beside(&run(200, vec![own]), &all).unwrap()
    };
    let own = |tests| job("a", 5, 90, tests);
    for (tests, earlier, fits) in [
        (Some(1000), [Some(1000), Some(900), Some(1111)], true),
        (Some(1000), [Some(1000), Some(899), Some(1000)], false),
        (Some(1000), [Some(1000), Some(1112), Some(1000)], false),
        // One counts no tests: it did something else, or its count was not found.
        (Some(1000), [Some(1000), None, Some(1000)], false),
        (None, [None, None, None], true),
        (None, [None, Some(5), None], false),
    ] {
        let c = with(own(tests), earlier);
        assert_eq!(
            (c.jobs.len(), c.not.len()),
            (usize::from(fits), usize::from(!fits)),
            "{tests:?} {earlier:?}"
        );
        assert_eq!(c.jobs.first().map(|p| p.tests), fits.then_some(tests));
        assert_eq!(c.run.is_ok(), fits, "the whole run is held to the same");
    }
    let c = with(own(Some(50)), [Some(1000), Some(899), None]);
    assert_eq!(not(&c, "a"), "it ran 50 tests here, and 899 to 1000 before");

    let mut failed = own(None);
    failed.outcome = Outcome::Failed;
    let c = with(failed, [None; 3]);
    assert_eq!(
        (not(&c, "a").as_str(), why(c.run)),
        ("it did not pass", "not every job passed".into())
    );

    let mut unread = own(None);
    unread.tests = Err("its log ends before the count".into());
    assert_eq!(not(&with(unread, [None; 3]), "a"), "its log ends before the count");
}

/// The page of an older version of the tool has no numbers of tests.
#[test]
fn earlier_runs_whose_tests_nobody_counted_are_no_runs_of_other_work() {
    let own = run(200, vec![job("a", 5, 60, Some(100))]);
    let mut all = took(&[60; LEAST]);
    all[1].jobs[0].tests = Err("not in this report".into());
    let c = beside(&own, &all).unwrap();
    let says = "not enough earlier runs can be used: how many tests an earlier run ran is not known: not in this report";
    assert_eq!((not(&c, "a").as_str(), why(c.run).as_str()), (says, says));
    // Here they would not be enough with it either: one did other work.
    all[0].jobs[0].tests = Ok(Some(counted(5)));
    let c = beside(&own, &all).unwrap();
    assert_eq!(not(&c, "a"), "it ran 100 tests here, and 5 to 100 before");
    assert!(why(c.run).starts_with("only 1 earlier run did the same work"));
    // With enough of them that are counted it doesn't matter.
    let mut all = took(&[60; LEAST + 1]);
    all[1].jobs[0].tests = Err("not in this report".into());
    let c = beside(&own, &all).unwrap();
    assert_eq!((c.jobs[0].held.took.of, c.run.unwrap().took.of), (LEAST, LEAST));
}

/// The build of the tool takes 7 minutes, or no time when it was built already: the job is the same, and no number tells the two apart.
#[test]
fn a_job_whose_work_nothing_counts_is_never_faster_and_leaves_open_why_its_run_was() {
    let of = |id, build, tests| run(id, vec![job("build", 5, build, None), job("a", 5, tests, Some(100))]);
    let all = [of(3, 420, 60), of(2, 430, 60), of(1, 440, 60)];
    let c = beside(&of(200, 20, 60), &all).unwrap();
    let build = c.jobs.iter().find(|p| p.job.as_str() == "build").unwrap();
    assert_eq!(
        (build.held.took.said(), build.held.said(), build.held.is_odd()),
        (Said::Faster, None, false)
    );
    let whole = c.run.unwrap();
    assert_eq!((whole.took.said(), whole.said()), (Said::Faster, None));
    let says = "build took another time than usual, and nothing counts its work";
    assert_eq!(whole.unsure.unwrap().as_str(), says);

    // It took its usual time, so the counted one says why the run was longer.
    let c = beside(&of(200, 430, 600), &all).unwrap();
    assert_eq!(c.run.unwrap().said(), Some(Said::Slower));
    assert_eq!(c.jobs.iter().filter(|p| p.held.is_odd()).count(), 1);
}

/// `ui` needs the plan, and while the plan works `ui` waits for no machine.
#[test]
fn a_job_waits_for_a_machine_only_from_the_moment_when_one_could_have_taken_it() {
    let of = |id, plan: i64, waited: i64| {
        let mut ui = job("ui", plan + waited, 60, None);
        ui.needs = Ok(vec![JobAt(0)]);
        run(id, vec![job("plan", 0, plan, None), ui])
    };
    let all = [of(3, 10, 2), of(2, 10, 3), of(1, 10, 4)];
    let ui = |own: &Report| {
        let c = beside(own, &all).unwrap();
        let ui = c.jobs.iter().find(|p| p.job.as_str() == "ui").unwrap().held.clone();
        ui.waited.unwrap()
    };
    let late = ui(&of(200, 600, 3));
    assert_eq!((late.here, late.middle, late.said()), (3 * S, 3 * S, Said::AsUsual));
    assert_eq!(ui(&of(200, 10, 600)).said(), Said::Slower);
}

#[test]
fn a_run_of_other_jobs_has_no_length_to_compare_and_its_jobs_have() {
    let two = |id, second| run(id, vec![job("a", 5, 60, None), job(second, 5, 70, None)]);
    let all = [two(3, "b"), two(2, "b"), two(1, "c")];
    let c = beside(&two(200, "b"), &all).unwrap();
    let names: Vec<_> = c.jobs.iter().map(|p| p.job.as_str()).collect();
    assert_eq!(names, ["a"]);
    assert!(not(&c, "b").starts_with("only 2 earlier runs"));
    assert!(why(c.run).starts_with("only 2 earlier runs"));

    // One more job in an earlier run makes that one longer, and all of this run's jobs are in it.
    let mut more = two(3, "b");
    more.jobs.push(job("c", 5, 600, None));
    let c = beside(&two(200, "b"), &[more, two(2, "b"), two(1, "b")]).unwrap();
    assert_eq!(c.jobs.len(), 2);
    assert!(why(c.run).starts_with("only 2 earlier runs"));

    // A job that was left out, or that only calls others, makes no run a different one.
    let mut own = two(200, "b");
    own.jobs
        .push(sample::job("app", Outcome::DidNotRun(Ok("the plan left it out".into()))));
    let calls = Job {
        calls: true,
        ..sample::job("page", Outcome::Passed)
    };
    own.jobs.push(calls);
    let c = beside(&own, &[two(3, "b"), two(2, "b"), two(1, "b")]).unwrap();
    assert_eq!((c.jobs.len(), c.not.len()), (2, 0));
    assert_eq!(c.run.unwrap().took.here, 75 * S);
}

#[test]
fn two_jobs_of_one_name_are_told_and_never_mixed_up() {
    let twins = |id| run(id, vec![job("a", 5, 60, None), job("a", 5, 600, None)]);
    let one = |id| run(id, vec![job("a", 5, 60, None)]);
    let c = beside(&twins(200), &[one(3), one(2), one(1)]).unwrap();
    assert_eq!(not(&c, "a"), "two jobs of the run have this name");
    let c = beside(&one(200), &[twins(3), one(2), one(1)]).unwrap();
    assert!(not(&c, "a").starts_with("only 2 earlier runs"), "{c:?}");
}

#[test]
fn the_largest_difference_comes_first_and_each_wait_is_held_too() {
    let of = |id, a, b, waited| run(id, vec![job("a", 5, a, None), job("b", waited, b, None)]);
    let all = [of(3, 60, 600, 10), of(2, 60, 600, 20), of(1, 60, 600, 30)];
    let c = beside(&of(200, 90, 300, 400), &all).unwrap();
    let said: Vec<_> = c.jobs.iter().map(|p| (p.job.as_str(), p.held.took.longer() / S)).collect();
    assert_eq!(said, [("b", -300), ("a", 30)]);
    let waited = c.jobs[0].held.waited.clone().unwrap();
    let there = Against {
        here: 400 * S,
        least: 10 * S,
        middle: 20 * S,
        most: 30 * S,
        of: 3,
    };
    assert_eq!((waited, waited.said()), (there, Said::Slower));
}

#[test]
fn the_wait_of_a_run_is_what_stands_in_its_time_and_a_run_started_again_has_no_length() {
    let of = |id, waited: i64| {
        let mut r = run(id, vec![job("a", 5, 60, None)]);
        let part = |kind, took: i64| TimePart {
            kind,
            took: took * S,
            longest_step: None,
            longest_took: Ok(None),
        };
        r.time = Ok(Time {
            length: 0,
            parts: vec![
                part(Kind::WaitedForMachine, waited),
                part(Kind::Other, 50),
                part(Kind::WaitedForMachine, 1),
            ],
        });
        r
    };
    let all = [of(3, 1), of(2, 2), of(1, 3)];
    let waited = |c: &Comparison| c.run.clone().unwrap().waited.map(|w| (w.here / S, w.middle / S));
    assert_eq!(waited(&beside(&of(200, 100), &all).unwrap()), Ok((101, 3)));
    // Of the wait nothing is known; the length is compared all the same.
    let c = beside(&run(200, vec![job("a", 5, 60, None)]), &all).unwrap();
    assert_eq!(why(waited(&c)), "not asked for");

    let mut again = of(200, 1);
    again.run.attempt = 2;
    let says = "it was started again, and the time between its tries counts too";
    assert_eq!(why(beside(&again, &all).unwrap().run), says);
    let mut all = all;
    all[1].run.attempt = 2;
    let c = beside(&of(200, 1), &all).unwrap();
    assert_eq!(why(c.run), format!("not enough earlier runs can be used: {says}"));
    // A time that the server did not give makes no run one of other work.
    all[1].jobs[0].ended = Err("the server gives no end".into());
    let c = beside(&of(200, 1), &all).unwrap();
    assert_eq!(not(&c, "a"), "not enough earlier runs can be used: the server gives no end");
}

// ---- which runs are asked for ----

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

/// The recorded run 13480 under the number `id`, as the server's list has it.
fn listed(id: u64) -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/runs/run-page-passed/run-{PASSED}.json"));
    let mut run: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    run["id"] = id.into();
    run
}

fn asks(f: &mut Fake, runs: &[Value]) -> Known<Comparison> {
    f.json(
        &format!("{API}/workflows/ci.yml/runs?status=success&limit=50&page=1"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    let mut c = Client::new(f, SERVER, "example/paddock", "t");
    let mut own: RunInfo = c.run(PASSED).unwrap().unwrap();
    own.id = 20_000;
    let usual = read(&mut c, &own, &mut EarlierPages::of(&own));
    of(&run(own.id, vec![job("a", 5, 90, None)]), &usual, &Secrets::default())
}

fn page(f: &mut Fake, id: u64, bytes: &[u8]) {
    let at = format!(
        "https://gitea.invalid/example/paddock/actions/runs/{id}/artifacts/{}",
        report_file::NAME
    );
    f.zip(&at, bytes.to_vec());
}

fn paged(f: &mut Fake, id: u64) {
    page(f, id, report_file::write(&run(id, vec![job("a", 5, 60, None)])).as_bytes());
}

#[test]
fn only_whole_green_runs_of_this_workflow_with_a_page_are_read_and_ten_at_most() {
    let mut f = server(PASSED, |_| {});
    let odd = |id: u64, key: &str, value: &str| {
        let mut run = listed(id);
        run[key] = value.into();
        run
    };
    let mut runs = vec![
        listed(20_001),
        odd(19_999, "conclusion", "failure"),
        odd(19_998, "status", "in_progress"),
        odd(19_997, "path", "debrief.yml@refs/heads/main"),
        odd(19_996, "display_title", "ci.yml [dispatch 0123456789abcdef.since-13000]"),
    ];
    for run in &runs {
        paged(&mut f, run["id"].as_u64().unwrap());
    }
    // Of the ten that are looked at two have no page. The eleventh has one and isn't read.
    runs.extend((0..11).map(|n| listed(14_000 - n)));
    for id in (13_993..=14_000).chain([13_990]) {
        paged(&mut f, id);
    }
    let c = asks(&mut f, &runs).unwrap();
    assert_eq!(c.runs, (13_993..=14_000).rev().collect::<Vec<u64>>());
    assert_eq!(c.jobs[0].held.took.of, BACK);
}

#[test]
fn a_page_that_cannot_be_read_is_the_reason_only_when_the_others_are_not_enough() {
    let mut f = server(PASSED, |_| {});
    for id in [14_000, 13_999] {
        paged(&mut f, id);
    }
    page(&mut f, 13_998, b"{\"form\":");
    let runs = [14_000, 13_999, 13_998].map(listed);
    let says = why(asks(&mut f, &runs));
    assert!(says.starts_with("the page of run 13998 can't be read: "), "{says}");
    paged(&mut f, 13_997);
    let runs = [14_000, 13_999, 13_998, 13_997].map(listed);
    assert_eq!(asks(&mut f, &runs).unwrap().runs, [14_000, 13_999, 13_997]);
}

#[test]
fn a_list_that_is_not_there_is_said_and_a_run_that_fits_nothing_asks_for_none() {
    let mut f = server(PASSED, |_| {});
    let mut c = Client::new(&mut f, SERVER, "example/paddock", "t");
    let mut own = c.run(PASSED).unwrap().unwrap();
    let usual = read(&mut c, &own, &mut EarlierPages::of(&own));
    let mut report = run(own.id, vec![job("a", 5, 90, None)]);
    let says = |r: &Report| why(of(r, &usual, &Secrets::default()));
    assert!(says(&report).starts_with("the earlier runs can't be read: the server has no workflow ci.yml"));
    report.run.asked = Asked::Part;
    assert_eq!(says(&report), "it was started for a part of the work");
    // The fake server would answer with an error.
    own.title = "ci.yml [dispatch 0123456789abcdef.since-13000]".into();
    let says = "it was a trial or a part of the work, and only whole runs are compared";
    assert_eq!(read(&mut c, &own, &mut EarlierPages::of(&own)), Err(says.into()));
}
