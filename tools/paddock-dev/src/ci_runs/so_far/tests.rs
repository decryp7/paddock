// ci-runs-reader: tests what is told of a job that still runs, on texts of this file; it judges no run
//! Tests of [`super`]: each failed test is named once, whatever part of the log the server gives.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::json;

fn line(word: &str, test: &str) -> String {
    format!("2027-01-01T08:00:00.0000000Z {word:>12} [   0.010s] (1/9) shop::it {test}\n")
}

#[test]
fn only_a_line_of_nextest_that_says_the_last_try_failed_counts() {
    let rows = [
        ("TRY 1 FAIL", false),
        ("TRY 2 FAIL", true),
        ("TRY 2 SIGABRT", true),
        ("TRY 2 PASS", false),
        // A run that tries each test once.
        ("FAIL", true),
        ("PASS", false),
    ];
    for (word, counts) in rows {
        let own = line(word, "a");
        assert_eq!(Log::default().take(own.as_bytes()).len(), usize::from(counts), "{word}");
        // The same words in what a test printed: four columns further in.
        let printed = own.replacen("Z ", "Z     ", 1);
        assert!(Log::default().take(printed.as_bytes()).is_empty(), "{word}");
    }
}

/// The server gives what is new, or the whole log each time, and a cut can lie anywhere, also in a letter.
#[test]
fn a_test_is_named_once_wherever_the_log_was_cut() {
    let text = format!(
        "{}gr\u{fc}n\n{}{}",
        line("TRY 2 FAIL", "a"),
        line("PASS", "b"),
        line("TRY 2 FAIL", "c")
    );
    let text = text.as_bytes();
    for whole in [false, true] {
        for cut in 0..=text.len() {
            let mut log = Log::default();
            let mut named = log.take(&text[..cut]);
            for _ in 0..2 {
                let from = if whole { 0 } else { usize::try_from(log.from()).unwrap() };
                named.extend(log.take(&text[from..]));
            }
            assert_eq!(named, ["shop::it a", "shop::it c"], "cut at {cut}, whole {whole}");
            assert_eq!(log.read, text.len() as u64, "cut at {cut}, whole {whole}");
        }
    }
}

/// A job that was started again has another log: it is read from its beginning, and what was named is not named again.
#[test]
fn another_log_is_read_from_its_beginning() {
    let mut log = Log::default();
    assert_eq!(log.take(line("TRY 2 FAIL", "a").repeat(3).as_bytes()), ["shop::it a"]);
    let other = format!("{}{}", line("TRY 2 FAIL", "b"), line("TRY 2 FAIL", "a"));
    assert_eq!(log.take(other.as_bytes()), ["shop::it b"]);
}

#[test]
fn only_the_jobs_that_run_are_asked_and_an_unread_log_says_nothing() {
    let mut f = Fake::default();
    let job = |id: u64, status: &str| json!({"id": id, "name": format!("job {id}"), "status": status, "conclusion": null, "runner_id": 1});
    let jobs = [job(1, "in_progress"), job(2, "completed"), job(3, "in_progress")];
    f.json(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/7/jobs?limit=50&page=1",
        json!({"total_count": 3, "jobs": jobs}),
    );
    f.log(1, &line("TRY 2 FAIL", "a"));
    f.log(2, &line("TRY 2 FAIL", "b"));
    let mut so_far = SoFar::default();
    let mut look = |f: &mut Fake| {
        let mut client = Client::new(f, "https://gitea.invalid", "example/paddock", "t");
        let jobs = client.all_jobs(7).unwrap().unwrap();
        so_far.look(&mut client, &jobs)
    };
    assert_eq!(
        look(&mut f),
        ["job \"job 1\" still runs, and these tests in it have failed for good: shop::it a"]
    );
    f.log(3, &line("TRY 2 FAIL", "c"));
    assert_eq!(
        look(&mut f),
        ["job \"job 3\" still runs, and these tests in it have failed for good: shop::it c"]
    );
    assert!(look(&mut f).is_empty());
    assert!(!f.requested().iter().any(|u| u.contains("/jobs/2/")), "{:?}", f.requested());
}
