// ci-runs-reader: the tests of `ci run-test`'s reader, over the fake Gitea
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::json;

fn args(os: Os, ws: &str, filter: &str, stress: u32, git_ref: &str, max: &str) -> RunTestArgs {
    RunTestArgs {
        os,
        workspace: ws.into(),
        filter: filter.into(),
        stress,
        git_ref: git_ref.into(),
        max: max.into(),
        repo: "example/paddock".into(),
        server: "https://gitea.invalid".into(),
        root: None,
    }
}

fn ok_args() -> RunTestArgs {
    args(Os::Windows, "tools/paddock-dev/", "test(=a::b)", 3, "refs/heads/fix/x", "2h")
}

#[test]
fn a_request_is_checked_and_its_inputs_are_the_declared_ones_in_order() {
    let r = parse(&ok_args()).unwrap();
    assert_eq!(r.git_ref, "fix/x");
    assert_eq!(r.workspace, "tools/paddock-dev");
    assert_eq!(r.max, Duration::from_secs(7200));
    let inputs = r.inputs();
    assert_eq!(inputs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), INPUTS);
    assert_eq!(
        inputs,
        [
            ("os", "windows"),
            ("workspace", "tools/paddock-dev"),
            ("filter", "test(=a::b)"),
            ("stress", "3")
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
    );
}

#[test]
fn main_and_trains_are_refused_and_so_is_a_ref_that_is_no_branch() {
    for r in ["main", "refs/heads/main", " main ", "train/2026-12-18-a", "refs/heads/train/x"] {
        let e = parse(&args(Os::Linux, "crates", "test(=a)", 1, r, "1h")).unwrap_err();
        assert!(e.contains("refused"), "{r}: {e}");
    }
    for r in ["", "-x", "a..b", "a b", "x/"] {
        let e = parse(&args(Os::Linux, "crates", "test(=a)", 1, r, "1h")).unwrap_err();
        assert!(e.contains("not a branch name"), "{r:?}: {e}");
    }
    // Positive control: a branch whose name only contains the words is fine.
    assert!(parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/main-train", "1h")).is_ok());
}

#[test]
fn a_workspace_outside_the_repository_or_with_odd_names_is_refused() {
    for w in [
        "",
        "/crates",
        "../crates",
        "crates/../apps",
        "apps/./dyno",
        "apps/dy no",
        "apps\\dyno",
        "c$(x)",
    ] {
        let e = parse(&args(Os::Macos, w, "test(=a)", 1, "fix/x", "1h")).unwrap_err();
        assert!(e.contains("--workspace"), "{w:?}: {e}");
    }
    assert_eq!(
        parse(&args(Os::Macos, "apps/dyno", "test(=a)", 1, "fix/x", "1h"))
            .unwrap()
            .workspace,
        "apps/dyno"
    );
}

#[test]
fn the_filter_the_count_and_max_are_bounded() {
    for (f, word) in [("", "empty"), ("  ", "empty"), ("test(=a)\nx", "line break"), ("t\u{7}", "control")] {
        let e = parse(&args(Os::Linux, "crates", f, 1, "fix/x", "1h")).unwrap_err();
        assert!(e.contains(word), "{f:?}: {e}");
    }
    let long = "x".repeat(MAX_FILTER + 1);
    assert!(
        parse(&args(Os::Linux, "crates", &long, 1, "fix/x", "1h"))
            .unwrap_err()
            .contains("bytes")
    );
    for n in [0, MAX_STRESS + 1] {
        assert!(
            parse(&args(Os::Linux, "crates", "test(=a)", n, "fix/x", "1h"))
                .unwrap_err()
                .contains("--stress")
        );
    }
    assert!(parse(&args(Os::Linux, "crates", "test(=a)", MAX_STRESS, "fix/x", "1h")).is_ok());
    for m in ["0s", "25h", "soon"] {
        assert!(parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/x", m)).is_err(), "{m}");
    }
}

#[test]
fn the_command_line_names_the_flags_the_brief_gives() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        a: RunTestArgs,
    }
    let c = Cli::try_parse_from([
        "x",
        "--os",
        "windows",
        "--workspace",
        "crates",
        "--filter",
        "test(=a)",
        "--stress",
        "3",
        "--ref",
        "fix/x",
        "--max",
        "2h",
    ])
    .unwrap();
    assert_eq!(c.a.os, Os::Windows);
    assert_eq!(
        c.a.repo,
        crate::ci_server::REPO,
        "the repository is the ci commands' default, no new literal"
    );
    assert_eq!(c.a.server, crate::ci_server::REAL);
    assert!(
        Cli::try_parse_from([
            "x",
            "--os",
            "beos",
            "--workspace",
            "c",
            "--filter",
            "f",
            "--stress",
            "1",
            "--ref",
            "b",
            "--max",
            "1h"
        ])
        .is_err()
    );
    // Every flag is required: no default OS, count or wait.
    assert!(
        Cli::try_parse_from([
            "x",
            "--os",
            "linux",
            "--workspace",
            "c",
            "--filter",
            "f",
            "--ref",
            "b",
            "--max",
            "1h"
        ])
        .is_err()
    );
}

fn tree<'a>(files: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Result<Option<String>, String> + 'a {
    move |p: &str| Ok(files.iter().find(|(n, _)| *n == p).map(|(_, t)| t.to_string()))
}

#[test]
fn the_tree_must_have_the_workflow_a_cargo_workspace_and_a_ci_profile() {
    let req = parse(&args(Os::Linux, "crates", "test(=a)", 1, "fix/x", "1h")).unwrap();
    let wf = (".gitea/workflows/run-test.yml", "on: workflow_dispatch");
    let manifest = ("crates/Cargo.toml", "[workspace]\nmembers = []\n");
    let ci = ("crates/.config/nextest.toml", "[profile.ci]\nretries = 1\n");
    assert_eq!(check_tree(&tree(&[wf, manifest, ci]), &req), Ok(()));
    let cases: [(&[(&str, &str)], &str); 5] = [
        (&[manifest, ci], "run-test.yml is not on fix/x"),
        (&[wf, ci], "crates/Cargo.toml is not on fix/x"),
        (&[wf, ("crates/Cargo.toml", "[package]\nname = \"x\"\n"), ci], "has no [workspace]"),
        (&[wf, manifest], "has no [profile.ci]"),
        (
            &[wf, manifest, ("crates/.config/nextest.toml", "[profile.default]\n")],
            "no hang guard",
        ),
    ];
    for (files, want) in cases {
        let e = check_tree(&tree(files), &req).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
}

/// A stress run as nextest 0.9.154 prints it (`failure-output = "immediate-final"`: each failure's output again after the summary),
/// captured from a scratch crate whose `flips` test fails on an odd hash, with the CI log's time prefix added.
const RED: &str = "\
2026-12-18T08:00:00.0000000Z     Starting 2 tests across 1 binary
2026-12-18T08:00:00.0000000Z  Stress test iteration 1/3 (00:00:00 elapsed so far, 3 iterations remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.013s] [1/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z         PASS [   0.014s] [1/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z  Stress test [   0.014s] iteration 1/3: 2 tests run: 2 passed, 0 skipped
2026-12-18T08:00:00.0000000Z  Stress test iteration 2/3 (00:00:00 elapsed so far, 2 iterations remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.012s] [2/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z         FAIL [   0.014s] [2/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z   stdout ───
2026-12-18T08:00:00.0000000Z     test tests::flips ... FAILED
2026-12-18T08:00:00.0000000Z   stderr ───
2026-12-18T08:00:00.0000000Z
2026-12-18T08:00:00.0000000Z     thread 'tests::flips' (261775596) panicked at src/lib.rs:5:106:
2026-12-18T08:00:00.0000000Z     odd hash 1120775708194554735
2026-12-18T08:00:00.0000000Z     note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
2026-12-18T08:00:00.0000000Z  Stress test [   0.015s] iteration 2/3: 2 tests run: 1 passed, 1 failed, 0 skipped
2026-12-18T08:00:00.0000000Z  Stress test iteration 3/3 (00:00:00 elapsed so far, 1 iteration remaining)
2026-12-18T08:00:00.0000000Z         PASS [   0.010s] [3/3] (1/2) stressdemo tests::ok_one
2026-12-18T08:00:00.0000000Z      TIMEOUT [  60.012s] [3/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z  Stress test [  60.015s] iteration 3/3: 2 tests run: 1 passed, 1 timed out, 0 skipped
2026-12-18T08:00:00.0000000Z      Summary [  60.083s] 3/3 stress run iterations: 1 passed, 2 failed
2026-12-18T08:00:00.0000000Z         FAIL [   0.014s] [2/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z     thread 'tests::flips' (261775596) panicked at src/lib.rs:5:106:
2026-12-18T08:00:00.0000000Z     odd hash 1120775708194554735
2026-12-18T08:00:00.0000000Z      TIMEOUT [  60.012s] [3/3] (2/2) stressdemo tests::flips
2026-12-18T08:00:00.0000000Z error: test run failed
";

const GREEN: &str = "\
    Starting 1 test across 1 binary (1 test skipped)
 Stress test iteration 1/2 (00:00:00 elapsed so far, 2 iterations remaining)
        PASS [   0.008s] [1/2] (1/1) stressdemo tests::flips
 Stress test [   0.008s] iteration 1/2: 1 test run: 1 passed, 1 skipped
 Stress test iteration 2/2 (00:00:00 elapsed so far, 1 iteration remaining)
        PASS [   0.008s] [2/2] (1/1) stressdemo tests::flips
 Stress test [   0.008s] iteration 2/2: 1 test run: 1 passed, 1 skipped
     Summary [   0.034s] 2/2 stress run iterations: 2 passed
";

fn id(t: &str) -> TestId {
    ("stressdemo".to_string(), t.to_string())
}

#[test]
fn a_red_stress_log_counts_each_iteration_once_and_keeps_each_failures_first_error() {
    let s = read_stress(RED);
    assert_eq!(
        s.summary,
        Some(Summary {
            done: 3,
            total: 3,
            passed: 1,
            failed: 2
        })
    );
    assert_eq!(
        s.tests[&id("tests::ok_one")],
        TestRuns {
            passed: 3,
            failures: vec![]
        }
    );
    let flips = &s.tests[&id("tests::flips")];
    assert_eq!(flips.passed, 1);
    assert_eq!(
        flips.failures,
        vec![
            Failure {
                iteration: 2,
                status: "FAIL".into(),
                error: Some("panicked at src/lib.rs:5:106: odd hash 1120775708194554735".into())
            },
            Failure {
                iteration: 3,
                status: "TIMEOUT".into(),
                error: None
            },
        ],
        "the final repeat of each failure counts no second time"
    );
    assert_eq!(judge(&s, 3, true, None), Verdict::Red);
}

#[test]
fn a_green_stress_log_is_green_only_when_every_asked_iteration_ran() {
    let s = read_stress(GREEN);
    assert_eq!(
        s.tests[&id("tests::flips")],
        TestRuns {
            passed: 2,
            failures: vec![]
        }
    );
    assert_eq!(judge(&s, 2, false, None), Verdict::Green);
    // Fewer iterations than asked, no summary, no test, a job that failed after the tests: never a pass (ER-33).
    assert!(matches!(judge(&s, 3, false, None), Verdict::NotMeasured(w) if w.contains("2 of 3 iterations")));
    let cut: String = GREEN.lines().filter(|l| !l.contains("Summary")).map(|l| format!("{l}\n")).collect();
    assert!(matches!(judge(&read_stress(&cut), 2, false, None), Verdict::NotMeasured(w) if w.contains("no stress run summary")));
    let none = read_stress("     Summary [   0.000s] 2/2 stress run iterations: 2 passed\n");
    assert!(matches!(judge(&none, 2, false, None), Verdict::NotMeasured(w) if w.contains("selected no test")));
    assert!(matches!(judge(&s, 2, true, Some("upload failed")), Verdict::NotMeasured(w) if w.contains("upload failed")));
    // A plain (not stress) nextest run is no stress run.
    let plain_run = "        PASS [   0.008s] (1/1) stressdemo tests::flips\n     Summary [   0.034s] 1 test run: 1 passed\n";
    assert!(matches!(judge(&read_stress(plain_run), 1, false, None), Verdict::NotMeasured(_)));
}

#[test]
fn the_recorders_trim_keeps_what_the_stress_reader_needs() {
    // A recording (`ci record-fixture`) is read the way the whole log is: the same answer from the trimmed log.
    let trimmed = crate::ci_runs::record::trim_log(RED, "gitea.invalid", "example");
    assert_eq!(read_stress(&trimmed), read_stress(RED), "trimmed:\n{trimmed}");
    let trimmed = crate::ci_runs::record::trim_log(GREEN, "gitea.invalid", "example");
    assert_eq!(read_stress(&trimmed), read_stress(GREEN));
    // Positive control (ER-33): a plain run's PASS lines (no iteration) stay out, so a recording does not grow by its passes.
    assert_eq!(
        crate::ci_runs::record::trim_log("        PASS [   0.008s] (1/9) x tests::a\n", "gitea.invalid", "example"),
        ""
    );
}

fn served(log: &str, conclusion: &str, artifact: bool) -> Fake {
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let mut f = Fake::default();
    f.json(
        &format!("{api}/runs/7"),
        json!({"id": 7, "status": "completed", "conclusion": conclusion, "path": "run-test.yml@refs/heads/fix/x"}),
    );
    f.json(
        &format!("{api}/runs/7/jobs?limit=50&page=1"),
        json!({"total_count": 1, "jobs": [{"id": 70, "name": "run-test (windows-latest)", "conclusion": conclusion, "runner_id": 3,
            "html_url": "https://gitea.invalid/example/paddock/actions/runs/1/jobs/0",
            "steps": [{"name": "Tests", "number": 9, "conclusion": conclusion,
                "started_at": "2026-12-18T08:00:00Z", "completed_at": "2026-12-18T08:01:00Z"}]}]}),
    );
    let arts = if artifact {
        json!([{"id": 5, "name": ARTIFACT, "expired": false}])
    } else {
        json!([])
    };
    f.json(
        &format!("{api}/runs/7/artifacts?name={ARTIFACT}"),
        json!({"total_count": 1, "artifacts": arts}),
    );
    f.log(70, log);
    f
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "example/paddock", "t")
}

#[test]
fn a_finished_run_is_reported_with_counts_errors_the_log_and_the_artifact() {
    let mut f = served(RED, "failure", true);
    let r = read(&mut client(&mut f), 7, 3).unwrap();
    assert_eq!(r.verdict, Verdict::Red);
    assert_eq!(r.verdict.exit(), Exit::Findings);
    let text = r.text();
    for want in [
        "run 7: job \"run-test (windows-latest)\", log https://gitea.invalid/example/paddock/actions/runs/1/jobs/0",
        "stressdemo tests::flips: 1 passed, 2 failed of 3",
        "  FAIL in iteration 2/3: panicked at src/lib.rs:5:106: odd hash 1120775708194554735",
        "  TIMEOUT in iteration 3/3: first error not in the log",
        "stressdemo tests::ok_one: 3 passed, 0 failed of 3",
        "iterations: 3/3 ran, 1 passed, 2 failed",
        "results: artifact run-test-results of run 7",
        "verdict: red",
    ] {
        assert!(text.contains(want), "{want:?} missing from:\n{text}");
    }
    assert_eq!(r.data()["tests"][0]["failed"], 2);

    let mut f = served(GREEN, "success", false);
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert_eq!(r.verdict, Verdict::Green);
    assert!(r.text().contains("artifact run-test-results is missing"), "{}", r.text());
}

#[test]
fn a_run_with_no_job_a_cancelled_job_or_an_unfinished_run_is_not_measured() {
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let mut f = served(GREEN, "cancelled", true);
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("cancelled")),
        "{:?}",
        r.verdict
    );
    f.json(&format!("{api}/runs/7/jobs?limit=50&page=1"), json!({"total_count": 0, "jobs": []}));
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("no job that ran")),
        "{:?}",
        r.verdict
    );
    f.json(
        &format!("{api}/runs/7"),
        json!({"id": 7, "status": "in_progress", "conclusion": ""}),
    );
    let r = read(&mut client(&mut f), 7, 2).unwrap();
    assert!(
        matches!(&r.verdict, Verdict::NotMeasured(w) if w.contains("has not finished")),
        "{:?}",
        r.verdict
    );
}

/// A passing test prints an `::error::` line of its own control (the run prints passing output too): the job's first error is the
/// failure the stress log holds, and where nothing failed the passing test's line is no error at all (the shape of run 9969).
#[test]
fn a_passing_tests_own_error_line_is_never_the_jobs_first_error() {
    const CONTROL: &str = "\
2026-12-18T08:00:00.0000000Z         PASS [   0.010s] [3/3] (2/2) stressdemo tests::prints_a_control
2026-12-18T08:00:00.0000000Z   stderr ───
2026-12-18T08:00:00.0000000Z     ::error::a negative control: this line is expected
2026-12-18T08:00:00.0000000Z
";
    let exit = "2026-12-18T08:00:01.0000000Z ##[error]Process completed with exit code 100.\n";
    let error_of = |log: &str| {
        let mut f = served(log, "failure", true);
        read(&mut client(&mut f), 7, 3).unwrap().job_error.unwrap()
    };
    let red = error_of(&format!("{RED}{CONTROL}{exit}"));
    assert_eq!(
        red,
        "stressdemo tests::flips FAIL in iteration 2/3: panicked at src/lib.rs:5:106: odd hash 1120775708194554735"
    );
    let said = "2026-12-18T08:00:01.0000000Z error: the run was ended\n";
    let cut = error_of(&format!("{CONTROL}{said}{exit}"));
    assert_eq!(cut, "error: the run was ended (step \"Tests\" exited with code 100)");
    // Positive control (ER-33): an annotation the step itself printed is the error, after a passing test's output too.
    let own = "2026-12-18T08:00:01.0000000Z ::error::the folder is gone\n";
    assert_eq!(error_of(&format!("{CONTROL}{own}{exit}")), "the folder is gone");
}
