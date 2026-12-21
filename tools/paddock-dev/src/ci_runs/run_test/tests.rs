// ci-runs-reader: the tests of `ci run-test`'s reader, over the fake Gitea
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::json;

fn args(os: Os, ws: &str, filter: &str, stress: u32, git_ref: &str, max: &str) -> RunTestArgs {
    RunTestArgs {
        os: Some(os),
        new: false,
        base: None,
        workspace: Some(ws.into()),
        filter: Some(filter.into()),
        app: None,
        spec: None,
        project: None,
        stress: Some(stress),
        load: 1,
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
            ("stress", "3"),
            ("load", "1"),
            ("app", ""),
            ("spec", ""),
            ("project", "")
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
    assert_eq!(c.a.os, Some(Os::Windows));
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
            failures: vec![],
            unlisted_failures: 0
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
            failures: vec![],
            unlisted_failures: 0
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
        "stressdemo tests::flips: 1 passed, 2 failed, 0 not run of 3",
        "  FAIL in iteration 2/3: panicked at src/lib.rs:5:106: odd hash 1120775708194554735",
        "  TIMEOUT in iteration 3/3: first error not in the log",
        "stressdemo tests::ok_one: 3 passed, 0 failed, 0 not run of 3",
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

// ---- a browser test ----

fn browser_args(app: &str, spec: &str, project: &str, stress: u32) -> RunTestArgs {
    RunTestArgs {
        workspace: None,
        filter: None,
        app: Some(app.into()),
        spec: Some(spec.into()),
        project: Some(project.into()),
        ..args(Os::Linux, "", "", stress, "fix/x", "2h")
    }
}

#[test]
fn a_browser_request_is_checked_and_sent_as_the_declared_inputs() {
    let r = parse(&browser_args("dyno", "e2e/flows.spec.ts:743", "webkit", 100)).unwrap();
    let sent: Vec<String> = r.inputs().into_iter().map(|(k, v)| format!("{k}={v}")).collect();
    assert_eq!(
        sent,
        [
            "os=linux",
            "workspace=",
            "filter=",
            "stress=100",
            "load=0",
            "app=dyno",
            "spec=e2e/flows.spec.ts:743",
            "project=webkit"
        ]
    );
    let cases = [
        (browser_args("../dyno", "e2e/a.spec.ts:1", "webkit", 1), "--app"),
        (browser_args("", "e2e/a.spec.ts:1", "webkit", 1), "--app"),
        (browser_args("dyno", "e2e/a.spec.ts", "webkit", 1), "--spec"),
        (browser_args("dyno", "e2e/a.spec.ts:0", "webkit", 1), "--spec"),
        (browser_args("dyno", "/e2e/a.spec.ts:1", "webkit", 1), "--spec"),
        (browser_args("dyno", "e2e/../a.spec.ts:1", "webkit", 1), "--spec"),
        (browser_args("dyno", "--config=x.ts:1", "webkit", 1), "--spec"),
        (browser_args("dyno", "e2e/$(id).spec.ts:1", "webkit", 1), "--spec"),
        (browser_args("dyno", "e2e/.*:1", "webkit", 1), "--spec"),
        (browser_args("dyno", "e2e/a.spec.ts:1", "web kit", 1), "--project"),
        (browser_args("dyno", "e2e/a.spec.ts:1", "-x", 1), "--project"),
        (browser_args("dyno", "e2e/a.spec.ts:1", "*", 1), "--project"),
        (browser_args("dyno", "e2e/a.spec.ts:1", "webkit", 0), "1 to 200"),
        (browser_args("dyno", "e2e/a.spec.ts:1", "webkit", 201), "1 to 200"),
        (
            RunTestArgs {
                os: Some(Os::Windows),
                ..browser_args("dyno", "e2e/a.spec.ts:1", "webkit", 1)
            },
            "--os linux",
        ),
    ];
    for (a, want) in cases {
        let e = parse(&a).unwrap_err();
        assert!(e.contains(want), "{a:?}: {e}");
    }
}

#[test]
fn the_command_line_takes_a_cargo_test_or_a_browser_test_and_never_half_of_one_or_both() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        a: RunTestArgs,
    }
    let ok = |words: &str| {
        let common = ["x", "--os", "linux", "--ref", "b", "--max", "1h", "--repeat", "3"];
        Cli::try_parse_from(common.into_iter().chain(words.split_whitespace())).map(|c| c.a.stress.unwrap())
    };
    assert_eq!(ok("--app dyno --spec e2e/a.spec.ts:1 --project webkit").unwrap(), 3);
    assert_eq!(ok("--workspace crates --filter f").unwrap(), 3);
    for wrong in [
        "",
        "--workspace crates",
        "--filter f",
        "--app dyno --spec e2e/a.spec.ts:1",
        "--app dyno --project webkit",
        "--spec e2e/a.spec.ts:1 --project webkit",
        "--app dyno --spec e2e/a.spec.ts:1 --project webkit --workspace crates --filter f",
    ] {
        assert!(ok(wrong).is_err(), "{wrong:?} was taken");
    }
}

#[test]
fn the_tree_must_have_the_apps_playwright_config_the_repeat_reporter_and_the_specs_line() {
    let req = parse(&browser_args("dyno", "e2e/flows.spec.ts:3", "webkit", 1)).unwrap();
    let wf = (".gitea/workflows/run-test.yml", "on: workflow_dispatch");
    let config = ("apps/dyno/app/playwright.config.ts", "export default {}");
    let kit = (browser::REPORTER, "export default class {}");
    let spec = ("apps/dyno/app/e2e/flows.spec.ts", "a\nb\ntest('x')\n");
    assert_eq!(check_tree(&tree(&[wf, config, kit, spec]), &req), Ok(()));
    let cases: [(&[(&str, &str)], &str); 5] = [
        (&[config, kit, spec], "run-test.yml is not on fix/x"),
        (&[wf, kit, spec], "apps/dyno/app/playwright.config.ts is not on fix/x"),
        (&[wf, config, spec], "repeat-reporter.ts is not on fix/x"),
        (&[wf, config, kit], "apps/dyno/app/e2e/flows.spec.ts is not on fix/x"),
        (
            &[wf, config, kit, ("apps/dyno/app/e2e/flows.spec.ts", "a\nb\n")],
            "has 2 lines, not 3",
        ),
    ];
    for (files, want) in cases {
        let e = check_tree(&tree(files), &req).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
}

/// A browser repeat run as the kit's repeat reporter prints it (ui/projects/paddock-e2e/src/repeat-reporter.test.ts holds the same lines),
/// between the list reporter's and the failure context's.
const BROWSER_RED: &str = "\
2026-12-20T08:00:00.0000000Z   \u{2713}  1 [webkit] \u{203a} e2e/flows.spec.ts:743:7 \u{203a} startup filter \u{203a} hides (2.3s)
2026-12-20T08:00:00.0000000Z         PASS [   2.341s] [1/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)
2026-12-20T08:00:00.0000000Z [failure context] [webkit] flows.spec.ts:743 startup filter > hides (attempt 1, failed)
2026-12-20T08:00:00.0000000Z   |         PASS [   2.341s] [2/3] (1/1) webkit planted by the page
2026-12-20T08:00:00.0000000Z         FAIL [   7.012s] [2/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)
2026-12-20T08:00:00.0000000Z     repeat error: Error: expect(locator).toBeVisible() failed Locator: x
2026-12-20T08:00:00.0000000Z         PASS [   2.341s] [3/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)
2026-12-20T08:00:00.0000000Z      Summary [  15.000s] 3/3 stress run iterations: 2 passed, 1 failed
";

#[test]
fn one_failed_repeat_of_a_browser_test_is_red_with_its_error() {
    let mut f = served(BROWSER_RED, "failure", true);
    let r = read(&mut client(&mut f), 7, 3).unwrap();
    assert_eq!(r.verdict, Verdict::Red);
    let text = r.text();
    for want in [
        "webkit flows.spec.ts > startup filter > hides (line 743): 2 passed, 1 failed, 0 not run of 3",
        "  FAIL in iteration 2/3: Error: expect(locator).toBeVisible() failed Locator: x",
        "iterations: 3/3 ran, 2 passed, 1 failed",
    ] {
        assert!(text.contains(want), "{want:?} missing from:\n{text}");
    }
    assert_eq!(r.stress.tests.len(), 1, "a line of page text is no result");
    let trimmed = crate::ci_runs::record::trim_log(BROWSER_RED, "gitea.invalid", "example");
    assert_eq!(read_stress(&trimmed), read_stress(BROWSER_RED), "trimmed:\n{trimmed}");
}

#[test]
fn a_browser_run_with_fewer_repeats_than_asked_or_no_test_is_never_a_pass() {
    let passes = |done: u32, asked: u32| {
        let mut log: String = (1..=done)
            .map(|i| format!("        PASS [   2.341s] [{i}/{asked}] (1/1) webkit flows.spec.ts > hides (line 743)\n"))
            .collect();
        log.push_str(&format!(
            "     Summary [   9.000s] {done}/{asked} stress run iterations: {done} passed\n"
        ));
        log
    };
    let judged = |log: &str, conclusion: &str| {
        let mut f = served(log, conclusion, true);
        let r = read(&mut client(&mut f), 7, 3).unwrap();
        (r.text(), r.verdict)
    };
    // The positive control: the whole count is green.
    assert_eq!(judged(&passes(3, 3), "success").1, Verdict::Green);
    let (text, short) = judged(&passes(2, 3), "success");
    assert!(
        matches!(&short, Verdict::NotMeasured(w) if w.contains("2 of 3 iterations")),
        "{short:?}"
    );
    assert!(text.contains("2 passed, 0 failed, 1 not run of 3"), "{text}");
    // The run was given fewer than asked, and says it was complete.
    assert!(matches!(judged(&passes(2, 2), "success").1, Verdict::NotMeasured(_)));
    assert!(matches!(judged(&passes(0, 3), "success").1, Verdict::NotMeasured(w) if w.contains("selected no test")));
    assert!(matches!(judged("Error: No tests found\n", "failure").1, Verdict::NotMeasured(_)));
}

#[test]
fn a_counter_padded_to_the_width_of_the_total_loses_no_test() {
    // Run 11189 (job 81191): 16 tests ran and passed, the report listed the 7 numbered 10 to 16.
    let mut log = String::new();
    for i in 1..=16 {
        log.push_str(&format!("        PASS [   0.006s] [1/1] ({i:>2}/16) paddock-dev m::t{i}\n"));
    }
    log.push_str("        PASS [   0.006s] [ 2/10] ( 1/ 1) paddock-dev m::padded_iteration\n");
    assert_eq!(read_stress(&log).tests.len(), 17);
}

#[test]
fn stress_is_optional_with_new_and_required_without_it() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        a: RunTestArgs,
    }
    let tail = ["--ref", "b", "--max", "1h"];
    let with = |extra: &[&str]| Cli::try_parse_from(["x"].iter().chain(extra).chain(tail.iter()));
    // `--new` alone: no count given
    let new = with(&["--new"]).unwrap();
    assert_eq!((new.a.new, new.a.stress), (true, None));
    // what the command repeats each test is `new_stress` (the one function `run_test::new` reads): 20, an override, the range
    assert_eq!(super::new_stress(&new.a), Ok(20));
    let n = |extra: &[&str]| super::new_stress(&with(extra).unwrap().a);
    assert_eq!(n(&["--new", "--stress", "5"]), Ok(5));
    assert_eq!(n(&["--new", "--repeat", "7"]), Ok(7));
    assert_eq!(n(&["--new", "--stress", "1"]), Ok(1));
    assert_eq!(n(&["--new", "--stress", "1000"]), Ok(1000));
    assert!(n(&["--new", "--stress", "0"]).unwrap_err().contains("out of range: use 1 to 1000"));
    assert!(
        n(&["--new", "--stress", "1001"])
            .unwrap_err()
            .contains("out of range: use 1 to 1000")
    );
    // the ordinary run `--new` starts per workspace and system carries that count
    let sub = |extra: &[&str]| {
        let a = with(extra).unwrap().a;
        super::new::sub_args(
            &a,
            Os::Linux,
            "w",
            "test(=t)",
            super::new_stress(&a).unwrap(),
            std::time::Duration::from_secs(60),
        )
        .stress
    };
    assert_eq!(sub(&["--new"]), Some(20));
    assert_eq!(sub(&["--new", "--stress", "5"]), Some(5));
    // without `--new` the count stays required
    assert!(with(&["--os", "linux", "--workspace", "crates", "--filter", "test(=a)"]).is_err());
    // `--new` still refuses the options of one named test
    assert!(with(&["--new", "--os", "linux"]).is_err());
}

// ---- the results file wins over the log (`reconcile`) ----

fn file(rows: &[(&str, crate::ci_runs::results::Outcome)]) -> Vec<(String, crate::ci_runs::results::Outcome)> {
    rows.iter().map(|(n, o)| (n.to_string(), *o)).collect()
}

fn log_of(lines: &[&str]) -> StressLog {
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    read_stress(&text)
}

const PASS_A: &str = "        PASS [   0.1s] [ 1/2] ( 1/1) bin t::a";
const PASS_A2: &str = "        PASS [   0.1s] [ 2/2] ( 1/1) bin t::a";

#[test]
fn a_failure_only_the_results_file_has_is_counted_and_has_no_error_text() {
    use crate::ci_runs::results::Outcome::{Failed, Passed};
    let mut s = log_of(&[PASS_A, PASS_A2]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Failed)]));
    let t = &s.tests[&bid("t::a")];
    let t = (t.passed, t.failed(), t.failures.len(), t.unlisted_failures);
    assert_eq!(t, (1, 1, 0, 1));
    assert_eq!(found.differences.len(), 1, "{:?}", found.differences);
    assert!(found.missing_from_file.is_empty());
}

#[test]
fn a_failure_only_the_log_has_stays_a_failure_and_the_difference_is_named() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = log_of(&["        FAIL [   0.1s] [ 1/2] ( 1/1) bin t::a", PASS_A2]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Passed)]));
    let t = &s.tests[&bid("t::a")];
    assert_eq!((t.passed, t.failures.len()), (2, 1), "the log's failure is never dropped");
    assert_eq!(found.differences.len(), 1, "{:?}", found.differences);
    assert_eq!(judge(&s, 2, true, None), Verdict::Red);
}

#[test]
fn a_test_the_log_shows_and_the_file_lacks_is_named_and_a_green_read_is_not_measured() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = log_of(&[PASS_A, "        PASS [   0.1s] [ 1/2] ( 1/1) bin t::only_in_log"]);
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed)]));
    assert_eq!(found.missing_from_file, vec![bid("t::only_in_log")]);
    assert_eq!(s.tests[&bid("t::only_in_log")].passed, 1, "the log's count stays");
    let why = counts_gap(&s, 1, &found.missing_from_file, "the results file").expect("a gap");
    assert!(why.contains("t::only_in_log"), "{why}");
}

#[test]
fn fewer_results_than_asked_in_the_file_is_a_gap_never_green() {
    use crate::ci_runs::results::Outcome::Passed;
    let mut s = StressLog::default();
    let found = reconcile(&mut s, &file(&[("bin t::a", Passed), ("bin t::a", Passed)]));
    assert_eq!(s.tests[&bid("t::a")].passed, 2);
    assert_eq!(counts_gap(&s, 2, &found.missing_from_file, "the results file"), None);
    let why = counts_gap(&s, 3, &found.missing_from_file, "the results file").expect("a gap");
    assert!(why.contains("2 of 3 results") && why.contains("the results file"), "{why}");
}

#[test]
fn the_same_test_name_in_two_binaries_is_counted_apart() {
    use crate::ci_runs::results::Outcome::{Failed, Passed};
    let mut s = StressLog::default();
    reconcile(
        &mut s,
        &file(&[
            ("one t::a", Passed),
            ("one t::a", Passed),
            ("two t::a", Failed),
            ("two t::a", Passed),
        ]),
    );
    let one = &s.tests[&("one".to_string(), "t::a".to_string())];
    let two = &s.tests[&("two".to_string(), "t::a".to_string())];
    assert_eq!((one.passed, one.failed()), (2, 0));
    assert_eq!((two.passed, two.failed()), (1, 1));
}

fn bid(t: &str) -> TestId {
    ("bin".to_string(), t.to_string())
}

/// The final-looking status lines of a log and those among them no reader takes. Any capitalised label before the time in brackets looks
/// like a status line; only the words nextest prints for a test still running are not final ones, so a word nobody knows is red, never skipped.
fn unread_status_lines(text: &str) -> (usize, Vec<String>) {
    let looks = regex::Regex::new(r"^\s*(?:TRY \d+ )?([A-Z][A-Z0-9+\- ]*?)(?: \d+/\d+)?\s+\[\s*[0-9.>]+s\]").unwrap();
    let (mut seen, mut unread) = (0, Vec::new());
    for raw in text.lines() {
        let line = plain(raw);
        // The runner's timestamp, when the log has one.
        let line = line
            .split_once("Z ")
            .filter(|(t, _)| t.len() < 40 && t.contains('T'))
            .map_or(line.as_str(), |(_, r)| r);
        let Some(label) = looks.captures(line).map(|c| c[1].to_string()) else {
            continue;
        };
        if crate::nextest_log::NON_FINAL_WORDS.iter().any(|w| label.starts_with(w)) {
            continue;
        }
        seen += 1;
        if !STATUS.is_match(line) && !crate::nextest_log::is_status_line(line) {
            unread.push(line.trim().to_string());
        }
    }
    (seen, unread)
}

/// The control of the class test: a word no reader knows is found, the words of a test still running are not, and every final word of
/// nextest 0.9.154 is read by the plain reader (`LEAK`, `FAIL + LEAK`, `FL+LK`, `LKFAIL`, `XFAIL`, `TMPASS`, `TIMEOUT-PASS` too).
#[test]
fn an_unknown_status_word_is_found_by_the_class_test_and_every_known_word_is_read() {
    let log = "  NEWWORD [   0.100s] bin t::a\n  SLOW [> 60.000s] bin t::b\n  TRMNTG [  1.000s] bin t::c\n    PASS [   0.1s] bin t::d\n";
    let (seen, unread) = unread_status_lines(log);
    assert_eq!((seen, unread.len()), (2, 1), "{unread:?}");
    assert!(unread[0].starts_with("NEWWORD"), "{unread:?}");
    for w in [
        "PASS",
        "LEAK",
        "TMPASS",
        "TIMEOUT-PASS",
        "FAIL",
        "FAIL + LEAK",
        "FL+LK",
        "LKFAIL",
        "LEAK-FAIL",
        "XFAIL",
        "TMT",
        "TIMEOUT",
        "ABORT",
        "SIGSEGV",
    ] {
        let line = format!("        {w} [   0.063s] (463/3814) bin t::x");
        assert!(crate::nextest_log::is_status_line(&line), "{line}");
        let (_, unread) = unread_status_lines(&line);
        assert!(unread.is_empty(), "{line}");
    }
    let stress = "        LEAK [   0.063s] [ 1/20] ( 1/13) bin t::x";
    assert!(STATUS.is_match(stress));
}

/// The class behind runs 11234, 11249 and 11224 and the `(───)` lines of a retry: a status line lost to a pattern that was too narrow.
/// Every line of every recorded log in the repository that looks like a nextest status line (a status word, then the time in brackets) is
/// read by one of the two readers: the plain run's (`nextest_log`) or the stress run's (`STATUS`).
#[test]
fn every_status_line_of_every_recorded_log_is_read_by_a_reader() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["tests/ci-runs", "tests/fixtures/runs"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "log" || x == "txt") {
                    files.push(p);
                }
            }
        }
    }
    assert!(files.len() > 10, "the recorded logs are found ({} files)", files.len());
    let mut seen = 0;
    let mut unread = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let (n, lines) = unread_status_lines(&text);
        seen += n;
        unread.extend(
            lines
                .into_iter()
                .map(|l| format!("{}: {l}", f.file_name().unwrap().to_string_lossy())),
        );
    }
    assert!(seen > 100, "the control: the logs hold status lines ({seen})");
    assert!(
        unread.is_empty(),
        "{} status line(s) no reader takes, for example:\n{}",
        unread.len(),
        unread.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
}

// ---- the load beside the stress run (decision 851) ----

#[test]
fn the_stress_load_lines_of_a_job_log_are_read_with_their_runner_timestamps() {
    let log = "2026-12-22T01:00:00.0000000Z stress-load: plan: 20 iteration(s)\n\
               2026-12-22T01:00:09.0000000Z stress-load: cpu busy: mean 91.0% p90 99.0% over 12 samples (every 2 s); load alive in 12 of them\n\
               2026-12-22T01:00:09.0000001Z stress-load: load passes: started 2, completed 1, failing tests 1\n\
               2026-12-22T01:00:09.0000002Z stress-load: load failure: paddock-ipc::it x::y (load copy 1, pass 1)\n\
               2026-12-22T01:00:09.0000003Z stress-load: load running: yes\n";
    let l = read_load(log);
    assert_eq!(l.running, Some(true));
    assert!(l.cpu.as_deref().is_some_and(|c| c.starts_with("cpu busy: mean 91.0%")));
    assert!(l.passes.as_deref().is_some_and(|c| c.contains("completed 1")));
    assert_eq!(l.failures, ["paddock-ipc::it x::y (load copy 1, pass 1)"]);
    assert_eq!(read_load("nothing here\n"), LoadRead::default());
    // The lines of run 11606's job 85106 (a macOS control at load 1), as the runner wrote them.
    let l = read_load(
        "2026-12-21T22:42:18.5962850Z stress-load: cpu busy: mean 92.4% p90 100.0% over 9 samples (every 2 s); load alive in 9 of them\n\
         2026-12-21T22:42:18.5962970Z stress-load: load copy 1 finished 2897 tests and used 22138 ms of CPU time during the stress step\n\
         2026-12-21T22:42:18.5962990Z stress-load: load passes: started 1, completed 0, failing tests 0\n\
         2026-12-21T22:42:18.5963010Z stress-load: load running: yes\n",
    );
    assert_eq!(l.finished, [2897]);
    assert_eq!(l.copy_lines.len(), 1);
    assert_eq!(read_load("stress-load: load running: no\n").running, Some(false));
    assert_eq!(read_load("stress-load: load running: none asked\n").running, Some(false));
}

/// A green run that asked for load and does not show it running is not measured; red stays red; no load asked stays green.
#[test]
fn a_green_stress_run_without_its_load_is_not_measured_and_the_other_verdicts_are_kept() {
    let base = |v: Verdict, running: Option<bool>| RunReport {
        run: 1,
        job: None,
        job_url: None,
        job_error: None,
        stress: StressLog::default(),
        artifact: None,
        asked: 20,
        head: String::new(),
        counts: Counts::Results,
        differences: Vec::new(),
        ran: Ok(Vec::new()),
        load: LoadRead {
            running,
            finished: if running == Some(true) { vec![5, 5] } else { Vec::new() },
            ..LoadRead::default()
        },
        verdict: v,
    };
    let mut r = base(Verdict::Green, None);
    r.require_load(1);
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "no load line, no green");
    let mut r = base(Verdict::Green, Some(false));
    r.require_load(2);
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)));
    let mut r = base(Verdict::Green, Some(true));
    r.require_load(1);
    assert_eq!(r.verdict, Verdict::Green);
    // Run 11606's lines read as written, with `running: yes` but no finished load test: not measured, never green.
    let mut r = base(Verdict::Green, Some(true));
    r.load.finished = vec![0];
    r.require_load(1);
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "a copy that finished no test");
    let mut r = base(Verdict::Green, Some(true));
    r.load.finished = vec![2897];
    r.require_load(2);
    assert!(matches!(r.verdict, Verdict::NotMeasured(_)), "2 copies asked, 1 copy shown");
    let mut r = base(Verdict::Green, None);
    r.require_load(0);
    assert_eq!(r.verdict, Verdict::Green, "no load asked");
    let mut r = base(Verdict::Red, None);
    r.require_load(1);
    assert_eq!(r.verdict, Verdict::Red, "a red is a red with or without the load");
}

#[test]
fn load_is_checked_and_sent_with_the_other_inputs() {
    assert_eq!(check_load(0), Ok(0));
    assert_eq!(check_load(2), Ok(2));
    assert!(check_load(3).unwrap_err().contains("0 to 2"));
    let r = parse(&ok_args()).unwrap();
    assert_eq!(r.load, 1, "the default is one copy");
    assert!(r.inputs().iter().any(|(k, v)| k == "load" && v == "1"));
    let r = parse(&RunTestArgs { load: 0, ..ok_args() }).unwrap();
    assert!(r.inputs().iter().any(|(k, v)| k == "load" && v == "0"));
    assert!(parse(&RunTestArgs { load: 3, ..ok_args() }).is_err());
}

// ---- watching a run beside the suite: the yield to a landing (decision 851) ----

mod yield_loop {
    use super::*;
    use crate::ci_runs::dispatch::{LocalLanding, Target};
    use crate::http::Http;
    use serde_json::Value;

    const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

    /// A server with run 77 (ours, in progress) and a list of other runs; it records every post.
    #[derive(Default)]
    struct Server {
        landing: bool,
        /// Run 77 has finished (success).
        done: bool,
        posts: Vec<String>,
        gets: Vec<String>,
    }

    impl Http for Server {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            self.gets.push(url.to_string());
            if url == format!("{API}/runs/77") {
                return Ok(
                    json!({"id": 77, "status": if self.done { "success" } else { "in_progress" }, "path": "run-test.yml@refs/heads/run-test/x",
                                 "cancel_url": format!("{API}/runs/77/cancel")}),
                );
            }
            if url.contains("/actions/runs?") || url.contains("/runs?") {
                let mut list = vec![
                    json!({"id": 77, "path": "run-test.yml@refs/heads/run-test/x", "status": "in_progress", "event": "workflow_dispatch"}),
                ];
                if self.landing {
                    list.push(json!({"id": 90, "path": "planned.yml@refs/heads/train/2026-12-22-a", "status": "queued", "event": "push"}));
                }
                return Ok(json!({"total_count": list.len(), "workflow_runs": list}));
            }
            Err(format!("HTTP 404 {url}"))
        }
        fn post_json(&mut self, url: &str, _token: &str, _body: &Value) -> Result<Value, String> {
            self.posts.push(url.to_string());
            Ok(json!({}))
        }
    }

    /// A clock that never waits: a sleep only moves its time on.
    struct Instant(std::time::Duration);
    impl crate::wait::Clock for Instant {
        fn elapsed(&self) -> std::time::Duration {
            self.0
        }
        fn sleep(&mut self, d: std::time::Duration) {
            self.0 += d;
        }
    }

    fn read(name: &str) -> Option<String> {
        match name {
            "run-test.yml" | "planned.yml" => Some("jobs:\n  t:\n    runs-on: windows-latest\n".into()),
            _ => None,
        }
    }

    fn report(verdict: Verdict, running: Option<bool>) -> RunReport {
        RunReport {
            run: 77,
            job: None,
            job_url: None,
            job_error: None,
            stress: StressLog::default(),
            artifact: None,
            asked: 20,
            head: String::new(),
            counts: Counts::Results,
            differences: Vec::new(),
            ran: Ok(Vec::new()),
            load: LoadRead {
                running,
                finished: if running == Some(true) { vec![5, 5] } else { Vec::new() },
                ..LoadRead::default()
            },
            verdict,
        }
    }

    fn judge(http: &mut Server, load: u8, reads: Verdict, running: Option<bool>) -> (Judged, usize) {
        let w = Watching {
            target: Target {
                server: "https://gitea.invalid",
                repo: "example/paddock",
                token: "t",
            },
            run: 77,
            os: "windows",
            load,
            within: std::time::Duration::from_secs(120),
            look: std::time::Duration::from_secs(30),
        };
        let mut reads_made = 0usize;
        let mut reader = |_: &mut dyn Http| {
            reads_made += 1;
            Ok(report(reads.clone(), running))
        };
        let judged = watch(
            http,
            &w,
            &mut Instant(std::time::Duration::ZERO),
            &read,
            &LocalLanding::none(),
            &mut reader,
        );
        (judged, reads_made)
    }

    /// A landing that appears while a run beside the suite runs ends it through its own cancel URL and nothing else, and it is not
    /// measured; the run is never read as a verdict.
    #[test]
    fn a_landing_ends_a_run_under_load_through_its_own_cancel_url_and_is_not_measured() {
        let mut http = Server {
            landing: true,
            ..Server::default()
        };
        let (judged, reads) = judge(&mut http, 1, Verdict::Green, Some(true));
        assert!(
            matches!(&judged, Judged::Yielded { who, .. } if who.contains("run 90")),
            "{judged:?}"
        );
        assert_eq!(http.posts, [format!("{API}/runs/77/cancel")], "only our own run is cancelled");
        assert_eq!(reads, 0, "a cancelled run's report is not read for a verdict");
    }

    /// Controls: no landing means the reader's verdict stands; with no load asked a landing does not preempt the run.
    #[test]
    fn without_a_landing_or_without_a_load_the_run_is_waited_for_and_the_readers_verdict_stands() {
        // The run never finishes in this script, so a run that is waited for to its end is a timeout: the controls end by it.
        let mut http = Server {
            landing: false,
            ..Server::default()
        };
        let (judged, _) = judge(&mut http, 1, Verdict::Green, Some(true));
        assert!(
            matches!(judged, Judged::TimedOut(_)),
            "no landing: the run is waited for until --max: {judged:?}"
        );
        assert!(http.posts.is_empty());
        let mut http = Server {
            landing: true,
            ..Server::default()
        };
        let (judged, _) = judge(&mut http, 0, Verdict::Green, None);
        assert!(
            matches!(judged, Judged::TimedOut(_)),
            "no load asked: a landing does not end it: {judged:?}"
        );
        assert!(http.posts.is_empty());
    }

    /// A finished run is read, and a green read without the load running is not measured; red and a green with the load are kept.
    #[test]
    fn a_finished_run_is_read_and_a_green_without_its_load_is_not_measured() {
        let finished = || Server {
            done: true,
            ..Server::default()
        };
        let (j, reads) = judge(&mut finished(), 1, Verdict::Green, Some(true));
        assert!(matches!(&j, Judged::Read(r) if r.verdict == Verdict::Green) && reads == 1, "{j:?}");
        let (j, _) = judge(&mut finished(), 1, Verdict::Green, None);
        assert!(
            matches!(&j, Judged::Read(r) if matches!(r.verdict, Verdict::NotMeasured(_))),
            "{j:?}"
        );
        let (j, _) = judge(&mut finished(), 1, Verdict::Red, None);
        assert!(matches!(&j, Judged::Read(r) if r.verdict == Verdict::Red), "{j:?}");
        let (j, _) = judge(&mut finished(), 0, Verdict::Green, None);
        assert!(
            matches!(&j, Judged::Read(r) if r.verdict == Verdict::Green),
            "no load asked: green stays green: {j:?}"
        );
    }
}
