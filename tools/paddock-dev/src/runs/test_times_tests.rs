//! The logs are recorded ones; where a test changes one, it says so.

use super::log::stamped;
use super::report::JobAt;
use super::test_times::{MOST, Tries, times, tries};
use std::path::Path;

const S: i64 = 1_000_000;

fn log(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(path)).unwrap()
}

fn of(text: &str) -> Tries {
    tries(&stamped(text))
}

/// Three tests: one passes, one fails twice, one passes at its second try.
fn with_retries() -> Tries {
    of(&log("ci-runs/nextest-r1-fail.log"))
}

/// Two tests in five rounds: the first failed in round 1, the second in rounds 1 and 5.
fn with_rounds() -> Tries {
    of(&log("fixtures/runs/run-test-red-in-some-iterations/log-88757.txt"))
}

/// Five runs, the first of them with 4,434 tests; the recorder kept four of their lines.
fn without_passes() -> Tries {
    of(&log("since-run/crate-macos.log"))
}

#[test]
fn each_try_counts_once_though_the_end_of_a_run_lists_the_failures_again() {
    let t = with_retries();
    let said: Vec<(&str, u32, i64, bool)> = t.all.iter().map(|t| (&*t.test.1, t.nth, t.took(), t.passed)).collect();
    assert_eq!(
        said,
        [
            ("t::passes", 1, 63_000, true),
            ("t::always_fails", 1, 61_000, false),
            ("t::flaky_once", 1, 65_000, false),
            ("t::flaky_once", 2, 57_000, true),
            ("t::always_fails", 2, 60_000, false),
        ]
    );
    assert_eq!((t.runs.len(), t.cut, t.missing), (1, 0, 0));
    assert!(t.all.iter().all(|t| t.ran.1 - t.ran.0 == t.took() && t.ran.1 <= t.ran.0 + S));
}

#[test]
fn a_test_that_passed_later_is_told_from_one_that_did_not() {
    let all = times(&[(JobAt(4), with_retries())]);
    let said: Vec<_> = all.failed.0.iter().map(|r| (&*r.first.test.1, r.failed, r.passed_later)).collect();
    assert_eq!(said, [("t::always_fails", (2, 2), false), ("t::flaky_once", (1, 2), true)]);
    assert!(all.failed.0.iter().all(|r| r.job == JobAt(4)));
}

#[test]
fn a_failed_round_stands_beside_the_rounds_that_passed() {
    let all = times(&[(JobAt(0), with_rounds())]);
    let [first, second] = &all.failed.0[..] else {
        panic!("{:?}", all.failed);
    };
    assert_eq!(
        (first.first.round, first.failed, first.passes_took),
        (1, (1, 5), Some((1_446_000, 13_420_000)))
    );
    assert_eq!(
        (second.first.round, second.failed, second.passes_took),
        (1, (2, 5), Some((1_601_000, 3_979_000)))
    );
    assert!(!first.passed_later && !second.passed_later, "another round is no second try");
    // Each of the two ran beside the other, in its first round only.
    assert_eq!((first.beside.0, first.beside.1[0].1), (1, 16_463_000));
    assert_eq!((second.beside.0, second.beside.1[0].1), (1, 9_101_000));
}

#[test]
fn only_what_ran_during_the_failure_ran_beside_it() {
    // As recorded, but for the second test failing in round 2 and not in round 1. The first one took 9.1 s in round 1 and 3.8 s in round 2.
    let mut t = with_rounds();
    (t.all[1].passed, t.all[3].passed) = (true, false);
    let all = times(&[(JobAt(0), t)]);
    let red = all.failed.0.iter().find(|r| r.first.round == 2).unwrap();
    assert_eq!((red.beside.0, red.beside.1[0].1), (1, 3_808_000));
}

#[test]
fn a_test_that_ran_five_times_is_one_slow_test_with_its_longest_round() {
    let all = times(&[(JobAt(0), with_rounds())]);
    let said: Vec<_> = all.slowest.0.iter().map(|s| (s.longest.round, s.longest.took(), s.tries)).collect();
    assert_eq!(said, [(5, 16_857_000, 5), (5, 13_420_000, 5)]);
    assert_eq!(all.slowest.1, 0);
}

#[test]
fn the_sums_say_how_many_tests_ran_at_once() {
    let all = times(&[(JobAt(0), with_rounds())]);
    let [job, program] = &all.sums[..] else {
        panic!("{:?}", all.sums);
    };
    assert_eq!((job.program.as_deref(), program.program.as_deref()), (None, Some("paddock-proc")));
    assert_eq!((job.tests, job.tries, job.unknown), (2, 10, (0, 0)));
    // 9.101 + 3.808 + 1.446 + 1.648 + 13.420 and 16.463 + 3.979 + 1.601 + 1.818 + 16.857 seconds, in 40.7 seconds.
    assert_eq!((job.together, program.together), (70_141_000, 70_141_000));
    assert_eq!(job.length.map(|l| l / 100_000), Some(407));
}

#[test]
fn tests_without_an_end_in_the_log_are_counted_as_not_known() {
    let t = without_passes();
    assert_eq!((t.runs.len(), t.cut), (5, 0));
    assert_eq!((t.all.len(), t.missing), (4, 4430 + 140 + 170 + 59 + 22));
    assert_eq!(times(&[(JobAt(0), t)]).sums[0].unknown, (0, 4821));
}

#[test]
fn a_run_without_its_end_is_counted_and_keeps_what_it_has() {
    // Cut before the sum of the run.
    let whole = log("ci-runs/nextest-r1-fail.log");
    let cut = whole.lines().take_while(|l| !l.contains("Summary")).collect::<Vec<_>>().join("\n");
    let t = of(&cut);
    assert_eq!((t.all.len(), t.runs.len(), t.cut, t.missing), (5, 1, 1, 0));
    // And before the first try of flaky_once ends: always_fails has one end, flaky_once none.
    let until = |l: &&str| !l.starts_with("2026-11-10T10:00:25");
    let short = whole.lines().take_while(until).collect::<Vec<_>>().join("\n");
    let t = of(&short);
    assert_eq!((t.all.len(), t.cut, t.missing), (2, 1, 1));
    // The next run begins while the first has no end: both are there.
    let t = of(&format!("{cut}\n{whole}"));
    assert_eq!((t.all.len(), t.runs.len(), t.cut, t.missing), (10, 2, 1, 0));
}

#[test]
fn a_second_run_in_a_job_is_no_second_try() {
    let whole = log("ci-runs/nextest-r1-fail.log");
    let once = whole.lines().filter(|l| !l.contains("TRY 2")).collect::<Vec<_>>().join("\n");
    let all = times(&[(JobAt(0), of(&format!("{once}\n{whole}")))]);
    let flaky = all.failed.0.iter().find(|r| r.first.test.1 == "t::flaky_once").unwrap();
    assert_eq!((flaky.first.run, flaky.passed_later), (0, false));
}

#[test]
fn a_log_without_tests_says_nothing() {
    let none = of(&log("ci-runs/clippy-failed.log"));
    assert_eq!(none, Tries::default());
    assert_eq!(times(&[(JobAt(0), none)]), times(&[]));
}

#[test]
fn the_same_tests_in_two_jobs_stand_side_by_side_the_faster_job_first() {
    let mut slow = with_rounds();
    for t in &mut slow.all {
        t.ran.0 -= 10 * t.took();
    }
    let other = with_retries();
    let all = times(&[(JobAt(0), slow), (JobAt(1), other), (JobAt(2), with_rounds())]);
    let [both] = &all.twice.0[..] else {
        panic!("{:?}", all.twice);
    };
    assert_eq!((both.jobs, both.tests, all.twice.1), ((JobAt(2), JobAt(0)), 2, 0));
    assert_eq!(both.together, (17_399_000, 11 * 17_399_000));
    let apart: Vec<_> = both.apart.iter().map(|(_, a, b)| (*a, *b)).collect();
    assert_eq!(apart, [(13_420_000, 147_620_000), (3_979_000, 43_769_000)]);
}

#[test]
fn two_jobs_that_took_the_same_time_have_no_test_that_was_slower() {
    let all = times(&[(JobAt(0), with_rounds()), (JobAt(1), with_rounds())]);
    assert_eq!((all.twice.0[0].jobs, all.twice.0[0].apart.len()), ((JobAt(0), JobAt(1)), 0));
}

/// In run 12511 a test hung for 302 s and then passed in 5.8 s: beside another system's 7.2 s it stood as the largest difference.
#[test]
fn a_try_that_failed_is_no_time_of_a_test_to_compare() {
    let mut hung = with_retries();
    for t in hung.all.iter_mut().filter(|t| !t.passed) {
        t.ran.0 -= 300 * S;
    }
    let all = times(&[(JobAt(0), with_retries()), (JobAt(1), hung)]);
    let both = &all.twice.0[0];
    assert_eq!((both.tests, both.never_passed), (2, 1), "t::always_fails passed in neither job");
    assert_eq!(both.together, (120_000, 120_000));
    assert!(both.apart.is_empty(), "{:?}", both.apart);
    // It passed in one of the jobs only.
    let mut passed = with_retries();
    passed.all[1].passed = true;
    let all = times(&[(JobAt(0), passed), (JobAt(1), with_retries())]);
    assert_eq!((all.twice.0[0].tests, all.twice.0[0].never_passed), (2, 1));
    // Red in one job, green in the other, and no other test: the two jobs still ran the same one.
    let one = |passed: bool| {
        let mut t = with_retries();
        t.all.truncate(1);
        t.all[0].passed = passed;
        t
    };
    let all = times(&[(JobAt(0), one(true)), (JobAt(1), one(false))]);
    let both = &all.twice.0[0];
    assert_eq!((both.tests, both.never_passed, both.together, both.apart.len()), (0, 1, (0, 0), 0));
}

#[test]
fn only_the_first_two_hundred_are_kept_and_the_rest_is_counted() {
    let mut many = with_retries();
    let red = many.all[1].clone();
    many.all = (0..MOST + 50)
        .map(|n| {
            let mut t = red.clone();
            t.test.1 = format!("t{n:03}");
            t.ran.0 -= n as i64 * S;
            t
        })
        .collect();
    let all = times(&[(JobAt(0), many)]);
    assert_eq!((all.slowest.0.len(), all.slowest.1), (MOST, 50));
    assert_eq!((all.failed.0.len(), all.failed.1), (MOST, 50));
    assert_eq!(all.slowest.0[0].longest.test.1, "t249");
    let beside = &all.failed.0[0].beside;
    assert_eq!((beside.0, beside.1.len()), (MOST + 49, 3));
}
