// ci-runs-reader: tests the page's answer about main, over the fake runs API
use super::*;
use crate::ci_runs::board::{Mains, Readable};
use crate::ci_runs::replay::dir_of;
use crate::ci_runs::testutil::Fake;
use serde_json::{Value, json};

const API: &str = "https://gitea.invalid/api/v1/repos/example/tides";
const AT: &str = "https://gitea.invalid/example/tides";

/// A run as the server's list has it (the fields of its answer of 30 December 2026, with invented values).
fn run(id: u64, file: &str, ended: &str) -> Value {
    let going = ended.is_empty();
    json!({
        "id": id, "path": format!("{file}@refs/heads/main"), "event": "push", "head_branch": "main", "head_sha": "c0ffee",
        "status": if going { "in_progress" } else { "completed" }, "conclusion": if going { Value::Null } else { ended.into() },
        "created_at": "2026-03-02T09:00:00+08:00",
        "completed_at": if going { "1970-01-01T08:00:00+08:00" } else { "2026-03-02T09:10:00+08:00" },
        "run_attempt": 1, "display_title": "tides",
    })
}

fn runs(all: &[Value]) -> Value {
    json!({"total_count": all.len(), "workflow_runs": all})
}

fn workflows(files: &[&str]) -> Value {
    let all: Vec<Value> = files
        .iter()
        .map(|f| json!({"id": f, "path": format!(".gitea/workflows/{f}"), "state": "active"}))
        .collect();
    json!({"total_count": all.len(), "workflows": all})
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "example/tides", "t")
}

/// A server with these runs of main and these workflows on it.
fn server(all: &[Value], files: &[&str]) -> Fake {
    let mut f = Fake::default();
    f.json(&format!("{API}/actions/runs?branch=main&limit=50&page=1"), runs(all));
    f.json(&format!("{API}/actions/workflows"), workflows(files));
    f
}

fn by_workflows(f: &mut Fake, own: Option<u64>) -> Seen<Main> {
    main_state(&mut client(f), AT, Judged::ByWorkflows { own })
}

/// 2 March 2026, 01:00 UTC, and ten minutes later.
const BEGAN: i64 = 1_772_413_200;
const ENDED: i64 = BEGAN + 600;

#[test]
fn main_is_as_good_as_the_newest_run_of_each_workflow_it_still_has() {
    use MainState::{Green, Red, Running};
    let (check, tide) = ("check.yml", "tide.yml");
    for (all, own, state, of, says) in [
        (
            vec![run(9, check, "success"), run(8, check, "failure")],
            None,
            Green,
            9,
            "the newest run of check.yml; no run of tide.yml among the newest 2 runs of main",
        ),
        (
            vec![run(9, check, "success"), run(8, tide, "failure"), run(7, tide, "success")],
            None,
            Red,
            8,
            "tide.yml",
        ),
        (
            vec![run(9, check, ""), run(8, tide, "failure"), run(7, check, "success")],
            None,
            Red,
            8,
            "tide.yml",
        ),
        (
            vec![run(9, check, ""), run(8, tide, "success"), run(7, check, "failure")],
            None,
            Running,
            9,
            "check.yml; the last one that ended, run 7, was red",
        ),
        (
            vec![run(9, check, ""), run(8, tide, "success")],
            None,
            Running,
            9,
            "check.yml; none before it has ended",
        ),
        // The one that still runs is older than the last green one.
        (
            vec![run(9, tide, "success"), run(8, check, "")],
            None,
            Running,
            8,
            "check.yml; none before it has ended",
        ),
        (
            vec![
                run(9, check, ""),
                run(8, check, "cancelled"),
                run(7, check, "failure"),
                run(6, tide, "success"),
            ],
            None,
            Running,
            9,
            "check.yml; the last one that ended, run 7, was red",
        ),
        (
            vec![run(7, check, "failure"), run(8, check, "success"), run(6, tide, "success")],
            None,
            Green,
            8,
            "the newest run of check.yml and tide.yml",
        ),
        // Cancelled and skipped say nothing; the list need not be in order.
        (
            vec![
                run(6, tide, "success"),
                run(7, check, "failure"),
                run(9, check, "cancelled"),
                run(8, check, "skipped"),
            ],
            None,
            Red,
            7,
            "check.yml (run 9 of check.yml was cancelled)",
        ),
        // One that somebody stopped leaves a doubt about its own workflow; the red one beside it is red all the same.
        (
            vec![run(9, check, "cancelled"), run(8, check, "success"), run(7, tide, "failure")],
            None,
            Red,
            7,
            "tide.yml",
        ),
        (
            vec![run(9, check, "skipped"), run(8, check, "success"), run(7, tide, "success")],
            None,
            Green,
            8,
            "the newest run of check.yml (run 9 of check.yml was skipped) and tide.yml",
        ),
        // A workflow that main has no more.
        (
            vec![run(9, "gone.yml", "failure"), run(8, check, "success"), run(7, tide, "success")],
            None,
            Green,
            8,
            "the newest run of check.yml and tide.yml",
        ),
        (
            vec![run(9, check, ""), run(8, check, "success"), run(7, tide, "success")],
            Some(9),
            Green,
            8,
            "the newest run of check.yml and tide.yml; the run that made this page is not counted",
        ),
    ] {
        let got = by_workflows(&mut server(&all, &[check, tide]), own).unwrap();
        assert_eq!((got.state, got.says.as_str()), (state, says));
        let want = Run {
            name: format!("run {of}"),
            address: format!("https://gitea.invalid/example/tides/actions/runs/{of}"),
        };
        assert_eq!(got.run, Some(want), "{says}");
        assert_eq!(got.at, Some(if state == Running { BEGAN } else { ENDED }), "{says}");
    }
}

/// None of these may look green: each says why nobody knows.
#[test]
fn what_the_server_does_not_say_is_not_known_with_the_reason() {
    let green = || server(&[run(9, "check.yml", "success")], &["check.yml"]);
    assert_eq!(by_workflows(&mut green(), None).unwrap().state, MainState::Green, "the control");
    let listed = format!("{API}/actions/runs?branch=main&limit=50&page=1");
    let files = format!("{API}/actions/workflows");
    let refused = "curl exited with 22: The requested URL returned error: 401";
    let gone = "curl exited with 22: The requested URL returned error: 404";
    let other =
        json!({"id": 5, "head_branch": "tide", "path": "check.yml@refs/heads/tide", "status": "completed", "conclusion": "success"});
    let mut cases: Vec<(Fake, Option<u64>, &str)> = vec![
        (
            server(&[], &["check.yml"]),
            None,
            "no run of its 1 workflows among the newest 0 runs of main",
        ),
        (
            server(&[run(9, "check.yml", "success")], &[]),
            None,
            "its main branch has no workflow that runs",
        ),
        (
            server(&[run(9, "check.yml", "success")], &["check.yml"]),
            Some(9),
            "no run of its 1 workflows",
        ),
        (
            server(&[run(9, "check.yml", "odd")], &["check.yml"]),
            None,
            "run 9 ended with \"odd\"",
        ),
        (
            server(&[run(9, "check.yml", ""), run(8, "check.yml", "odd")], &["check.yml"]),
            None,
            "run 8 ended with \"odd\"",
        ),
        (
            server(&[run(9, "check.yml", "cancelled"), run(8, "check.yml", "success")], &["check.yml"]),
            None,
            "run 9 of check.yml was cancelled, and the last one that ended by itself, run 8, was green",
        ),
        (
            server(
                &[
                    run(9, "check.yml", "skipped"),
                    run(8, "check.yml", "cancelled"),
                    run(7, "check.yml", "success"),
                ],
                &["check.yml"],
            ),
            None,
            "run 8 of check.yml was cancelled",
        ),
        (
            server(&[other], &["check.yml"]),
            None,
            "the server gave run 5, which is none of them",
        ),
    ];
    for (url, error, why) in [
        (&listed, refused, "401"),
        (&listed, gone, "no list of runs here"),
        (&files, refused, "401"),
        (&files, gone, "no list of workflows here"),
    ] {
        let mut f = green();
        f.error(url, error);
        cases.push((f, None, why));
    }
    for (url, body, why) in [
        (&listed, json!({"total_count": 1}), "holds no list of runs"),
        (
            &listed,
            json!({"total_count": 2, "workflow_runs": [run(9, "check.yml", "success")]}),
            "list of runs names 1 of 2",
        ),
        (&files, json!({"total_count": 1}), "cannot be read"),
        (
            &files,
            json!({"total_count": 2, "workflows": workflows(&["check.yml"])["workflows"]}),
            "names 1 of 2",
        ),
        (
            &files,
            json!({"workflows": workflows(&["check.yml"])["workflows"]}),
            "names 1 of an unknown number",
        ),
    ] {
        cases.push((green().with(url, body), None, why));
    }
    for (mut f, own, why) in cases {
        let got = by_workflows(&mut f, own).unwrap_err();
        assert!(got.contains(why), "{got}, wanted {why}");
    }
}

/// Somebody switched it off when it was red, and it never runs again.
#[test]
fn a_workflow_that_is_switched_off_is_named_and_does_not_count() {
    let all = [run(9, "check.yml", "success"), run(8, "old.yml", "failure")];
    let mut f = server(&all, &["check.yml", "old.yml"]);
    assert_eq!(by_workflows(&mut f, None).unwrap().state, MainState::Red, "the control");
    let mut files = workflows(&["check.yml", "old.yml"]);
    files["workflows"][1]["state"] = "disabled_manually".into();
    f.json(&format!("{API}/actions/workflows"), files);
    let got = by_workflows(&mut f, None).unwrap();
    assert_eq!(
        (got.state, got.says.as_str()),
        (MainState::Green, "the newest run of check.yml; switched off: old.yml")
    );
}

/// The project: main's newest commit is `c0ffee`, and the reader of landings says `verdict` of it.
fn project(f: &mut Fake, verdict: Verdict) -> Seen<Main> {
    let mut asked = Vec::new();
    let got = counting_run(&mut client(f), AT, "ci.yml", &mut |_, sha| {
        asked.push(sha.to_string());
        verdict.clone()
    });
    assert!(asked.is_empty() || asked == ["c0ffee"], "{asked:?}");
    got
}

fn with_head(all: &[Value]) -> Fake {
    let mut f = server(all, &[]);
    f.json(&format!("{API}/branches/main"), json!({"commit": {"id": "c0ffee"}}));
    f.json(&format!("{API}/actions/runs?head_sha=c0ffee&limit=50&page=1"), runs(all));
    for r in all {
        f.json(&format!("{API}/actions/runs/{}", r["id"]), r.clone());
    }
    f
}

#[test]
fn the_project_is_judged_as_a_landing_reads_the_newest_commit() {
    // A newer red run of another workflow says nothing.
    let all = [
        run(9, "mutants.yml", "failure"),
        run(8, "ci.yml", "success"),
        run(7, "ci.yml", "failure"),
    ];
    let what = "the counting run of its newest commit";
    let item = crate::ci_runs::green::FixItem {
        job: "j".into(),
        job_id: 1,
        test: "t".into(),
        url: "u".into(),
        measured: "m".into(),
    };
    let twice = "; 1 test passed only at the second try";
    for (verdict, state, of, says) in [
        (Verdict::Green { run: 8 }, MainState::Green, 8, what.to_string()),
        (
            Verdict::GreenWithFixItems { run: 8, items: vec![item] },
            MainState::Green,
            8,
            format!("{what}{twice}"),
        ),
        (
            Verdict::Red {
                run: Some(7),
                reason: "a test failed".into(),
            },
            MainState::Red,
            7,
            what.to_string(),
        ),
    ] {
        let got = project(&mut with_head(&all), verdict).unwrap();
        assert_eq!((got.state, got.says, got.at), (state, says, Some(ENDED)));
        assert_eq!(got.run.unwrap().name, format!("run {of}"));
    }
    // A landing refuses a run that passed: nobody finds a fault in it.
    let caution = Verdict::Red {
        run: Some(8),
        reason: "its base has a red run since".into(),
    };
    assert_eq!(project(&mut with_head(&all), caution), Err("its base has a red run since".into()));
}

#[test]
fn a_project_whose_run_goes_on_is_running_and_every_other_doubt_is_not_known() {
    let doubt = || Verdict::NotMeasured("its log cannot be read".into());
    let all = [run(9, "mutants.yml", "failure"), run(8, "ci.yml", ""), run(7, "ci.yml", "success")];
    let got = project(&mut with_head(&all), doubt()).unwrap();
    assert_eq!((got.state, got.at), (MainState::Running, Some(BEGAN)));
    assert_eq!(got.run.unwrap().name, "run 8");
    assert!(got.says.ends_with("; the last one that ended, run 7, was green"), "{}", got.says);

    // Nothing of its workflow goes on: the doubt is the answer.
    let still = project(&mut with_head(&[run(9, "mutants.yml", ""), run(7, "ci.yml", "success")]), doubt());
    assert_eq!(still, Err("its log cannot be read".into()));
    let partial = Verdict::Red {
        run: None,
        reason: "no full run".into(),
    };
    let ended = [run(7, "ci.yml", "success")];
    assert_eq!(project(&mut with_head(&ended), partial.clone()), Err("no full run".into()));
    // In its first minute a run has not said yet how much it tests.
    assert_eq!(project(&mut with_head(&all), partial).unwrap().state, MainState::Running);
    assert!(project(&mut Fake::default(), doubt()).unwrap_err().contains("no branch main here"));
    let mut lost = with_head(&all);
    lost.remove_json(&format!("{API}/actions/runs/7"));
    assert!(
        project(&mut lost, Verdict::Green { run: 7 })
            .unwrap_err()
            .contains("no longer shows run 7")
    );
}

/// The server with the recorded run `id` of `shape` as the one run of main's newest commit.
fn recorded(shape: &str, id: u64) -> (Fake, std::path::PathBuf) {
    let dir = dir_of(shape);
    let run: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("run-{id}.json"))).unwrap()).unwrap();
    let sha = run["head_sha"].as_str().unwrap();
    let mut f = Fake::from_dir(&dir, "example/tides");
    f.json(&format!("{API}/branches/main"), json!({"commit": {"id": sha}}));
    f.json(
        &format!("{API}/actions/runs?head_sha={sha}&limit=50&page=1"),
        runs(std::slice::from_ref(&run)),
    );
    (f, dir)
}

/// The real reader on recorded landings: the whole way from the branch to the line.
#[test]
fn a_recorded_run_of_the_newest_commit_is_read_as_a_landing_reads_it() {
    let read = |shape: &str, id: u64| {
        let (mut f, dir) = recorded(shape, id);
        let by = Judged::AsLandings {
            workflow: "ci.yml",
            root: &dir,
        };
        main_state(&mut client(&mut f), AT, by)
    };
    let got = read("green-full-v3", 9180).unwrap();
    assert_eq!((got.state, got.run.unwrap().name.as_str()), (MainState::Green, "run 9180"));
}

/// The recorded search for secrets ends red in its own step.
fn break_a_job(f: &mut Fake) {
    const JOB: u64 = 55823;
    let url = format!("{API}/actions/runs/9503/jobs?limit=50&page=1");
    let mut page = crate::http::Http::get_json(f, &url, "t").unwrap();
    let job = page["jobs"].as_array_mut().unwrap().iter_mut().find(|j| j["id"] == JOB).unwrap();
    job["conclusion"] = "failure".into();
    job["steps"][1]["conclusion"] = "failure".into();
    f.json(&url, page);
    f.log(
        JOB,
        "Job: gitleaks\nFailure - Main Run ./.gitea/actions/gitleaks\nCleaning up container for job gitleaks\n",
    );
}

/// Two tests of the recorded run passed at the second try. A landing stops when nobody can tell whether the change reaches them.
#[test]
fn a_doubt_that_stops_a_landing_is_no_red_main() {
    let read_with = |touched: Touched, change: &dyn Fn(&mut Fake)| {
        let (mut f, _) = recorded("flaky-ci-header-reach", 9503);
        change(&mut f);
        let got = counting_run(&mut client(&mut f), AT, "ci.yml", &mut |client, sha| {
            for_a_person(client, "ci.yml", sha, &mut |_, _| Some(touched.clone()))
        });
        got.map(|main| main.state)
    };
    let read = |touched: Touched| read_with(touched, &|_| {});
    let reached = Touched {
        all: true,
        ..Touched::default()
    };
    assert_eq!(read(Touched::default()), Ok(MainState::Green));
    assert_eq!(read(reached.clone()), Ok(MainState::Red));
    let doubt = Touched {
        unbounded: true,
        measured: "the change cannot be bounded: no base".into(),
        ..reached
    };
    let why = read(doubt.clone()).unwrap_err();
    assert!(why.contains("run 9503 had a test") && why.contains("no base"), "{why}");
    // One more job failed in a step that is no test: red, whatever the change reaches.
    assert_eq!(read_with(doubt, &break_a_job), Ok(MainState::Red));
}

#[test]
fn only_the_server_s_own_word_makes_a_run_private() {
    let of = |body: Value| {
        let mut f = Fake::default();
        f.json(&format!("{API}/actions/runs/9"), body);
        client(&mut f).run_is_private(9)
    };
    let named = |private: Value| json!({"id": 9, "repository": {"full_name": "example/tides", "private": private}});
    assert_eq!(of(named(json!(true))), Ok(true));
    assert_eq!(of(named(json!(false))), Ok(false));
    for bad in [
        named(Value::Null),
        named(json!("true")),
        json!({"id": 9}),
        json!({"id": 9, "repository": {"private": true}}),
        json!({"id": 9, "repository": {"full_name": "example/other", "private": true}}),
    ] {
        assert!(of(bad.clone()).is_err(), "{bad}");
    }
    assert!(
        client(&mut Fake::default())
            .run_is_private(9)
            .unwrap_err()
            .contains("shows no run 9")
    );
}

const WORKFLOWS: &str = "https://gitea.invalid/api/v1/repos/example/tides/contents/.gitea/workflows?ref=c0ffee";
/// All reports to a commit, the newest first. The sort's name is the server's, and wrong.
const REPORTS: &str = "https://gitea.invalid/api/v1/repos/example/tides/commits/c0ffee/statuses?sort=leastindex&limit=50&page=";
/// What Gitea 28.5 said to a job of another private repository that asked for the workflows, on 30 December 2026.
const REFUSED: &str = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 403 {\"message\":\"user should have specific read permission or be a repo admin or a site admin\",\"url\":\"https://gitea.invalid/api/swagger\"}";

/// One entry of the server's list of reports to a commit (its fields of 30 December 2026). `elsewhere` gives it its number.
fn report(job: u64, name: &str, state: &str, says: &str) -> Value {
    report_of(9, job, name, state, says)
}

fn report_of(run: u64, job: u64, name: &str, state: &str, says: &str) -> Value {
    json!({
        "status": state, "target_url": format!("/example/tides/actions/runs/{run}/jobs/{job}"), "description": says,
        "context": name, "creator": null, "created_at": "2026-03-02T09:00:00+08:00", "updated_at": "2026-03-02T09:10:00+08:00",
    })
}

/// The server's pages of `reports`, which are given in the order in which they came.
fn put_reports(f: &mut Fake, reports: &[Value]) {
    let mut all: Vec<Value> = reports.to_vec();
    for (n, r) in all.iter_mut().enumerate() {
        r["id"] = json!(n + 1);
    }
    all.reverse();
    let pages: Vec<Value> = all.chunks(50).map(|page| page.into()).collect();
    for (n, page) in pages.into_iter().chain([json!([])]).enumerate() {
        f.json(&format!("{REPORTS}{}", n + 1), page);
    }
}

/// A private repository as the job of another one sees it: its code, and what was reported to its commit.
fn elsewhere(reports: &[Value], files: &[(&str, &str)]) -> Fake {
    let mut f = Fake::default();
    f.error(&format!("{API}/actions/workflows"), REFUSED);
    f.error(&format!("{API}/actions/runs?branch=main&limit=50&page=1"), REFUSED);
    f.json(&format!("{API}/branches/main"), json!({"name": "main", "commit": {"id": "c0ffee"}}));
    put_reports(&mut f, reports);
    let names: Vec<Value> = files.iter().map(|(n, _)| json!({"name": n, "type": "file"})).collect();
    f.json(WORKFLOWS, names.into());
    for (name, text) in files {
        f.file(&format!("{API}/raw/.gitea/workflows/{name}?ref=c0ffee"), text);
    }
    f
}

#[test]
fn a_repository_whose_runs_may_not_be_read_is_judged_by_what_its_jobs_reported() {
    use MainState::{Green, Red, Running};
    let check = "name: check\non:\n  push:\n  pull_request:\njobs:\n  tides: {}\n  moon:\n    name: the moon\n";
    let nightly = "on:\n  schedule:\n    - cron: '1 1 * * *'\njobs:\n  night: {}\n";
    let files = [("check.yml", check), ("nightly.yml", nightly), ("README.md", "")];
    let read = |reports: &[Value]| main_state(&mut client(&mut elsewhere(reports, &files)), AT, Judged::ByReports);
    let good = report(1, "check / tides (push)", "success", "Successful in 6s");
    let moon = |state, says| report(2, "check / the moon (push)", state, says);

    for (last, state, job, says) in [
        (moon("success", "Successful in 1s"), Green, 2, "all 2 checks of its newest commit"),
        (moon("skipped", "Skipped"), Green, 1, "all 2 checks of its newest commit"),
        (
            moon("failure", "Failing after 1s"),
            Red,
            2,
            "a run of this commit is red: check / the moon (push)",
        ),
        (
            moon("pending", "In progress"),
            Running,
            2,
            "a run of this commit still runs: check / the moon (push)",
        ),
    ] {
        let got = read(&[good.clone(), last]).unwrap();
        assert_eq!((got.state, got.says.as_str(), got.at), (state, says, Some(ENDED)));
        let run = got.run.unwrap();
        assert_eq!((run.name, run.address), ("run 9".into(), format!("{AT}/actions/runs/9/jobs/{job}")));
    }
    let failed = report(1, "check / tides (push)", "failure", "Failing after 6s");
    assert_eq!(read(&[moon("failure", "Canceled after 1s"), failed]).unwrap().state, Red);

    for (reports, why) in [
        // A job that waits is in no report, so the server's own sum says "success" here.
        (vec![good.clone()], "has not reported: check / the moon (push) of run 9"),
        (vec![], "has not reported: check / tides (push), check / the moon (push)"),
        (
            vec![good.clone(), moon("failure", "Canceled after 1s")],
            "check / the moon (push) of run 9 of its newest commit was stopped",
        ),
        (vec![good.clone(), moon("warning", "x")], "nobody here knows what that means"),
        (vec![good.clone(), json!({"context": "x"})], "a report of a check cannot be read"),
    ] {
        let said = read(&reports).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

/// A commit that was pushed as a branch and as main has two runs whose jobs have the same names. Taken from the playbook's 408d5565b2.
#[test]
fn a_run_that_ended_later_hides_no_other_run_of_the_commit() {
    const CHECK: &str = "check / tides (push)";
    let files = [("check.yml", "name: check\non: push\njobs:\n  tides: {}\n")];
    let read = |reports: &[Value]| main_state(&mut client(&mut elsewhere(reports, &files)), AT, Judged::ByReports);
    let red = report_of(8, 1, CHECK, "failure", "Failing after 1s");
    let good = report_of(9, 2, CHECK, "success", "Successful in 1s");
    let going = report_of(8, 1, CHECK, "pending", "In progress");
    for order in [[red.clone(), good.clone()], [good.clone(), red.clone()]] {
        let got = read(&order).unwrap();
        assert_eq!(got.state, MainState::Red);
        assert_eq!(got.says, "a run of this commit is red: check / tides (push)");
        assert_eq!(got.run.unwrap().address, format!("{AT}/actions/runs/8/jobs/1"));
    }
    assert_eq!(read(&[going, good.clone()]).unwrap().state, MainState::Running);
    let stopped = report_of(8, 1, CHECK, "failure", "Canceled after 1s");
    let said = read(&[stopped, good.clone()]).unwrap_err();
    assert!(said.contains("of run 8 of its newest commit was stopped"), "{said}");

    // The same run again, in a job of its own, replaces what it said before.
    let again = report_of(8, 3, CHECK, "success", "Successful in 1s");
    let got = read(&[red.clone(), good.clone(), again]).unwrap();
    assert_eq!(
        (got.state, got.says.as_str()),
        (MainState::Green, "all 2 checks of its newest commit")
    );

    // The red one is on the second page.
    let mut many = vec![red];
    many.extend(vec![good; 61]);
    assert_eq!(read(&many).unwrap().state, MainState::Red);
}

/// One run of a workflow has reported all its jobs, and another one of the same commit has not.
#[test]
fn a_run_that_has_not_reported_all_its_jobs_is_not_covered_by_another() {
    let files = [("check.yml", "name: check\non: push\njobs:\n  tides: {}\n  moon: {}\n")];
    let (tides, moon) = ("check / tides (push)", "check / moon (push)");
    let good = |run, name| report_of(run, 1, name, "success", "Successful in 1s");
    let read = |reports: &[Value]| main_state(&mut client(&mut elsewhere(reports, &files)), AT, Judged::ByReports);
    let said = read(&[good(8, tides), good(9, tides), good(9, moon)]).unwrap_err();
    assert!(said.ends_with("has not reported: check / moon (push) of run 8"), "{said}");
    assert_eq!(
        read(&[good(8, tides), good(9, tides), good(9, moon), good(8, moon)]).unwrap().state,
        MainState::Green
    );
}

#[test]
fn a_list_of_reports_that_is_not_whole_is_not_known() {
    let files = [("check.yml", "name: check\non: push\njobs:\n  tides: {}\n")];
    let good = report(1, "check / tides (push)", "success", "Successful in 6s");
    let with = |change: &dyn Fn(&mut Fake)| {
        let mut f = elsewhere(&vec![good.clone(); 60], &files);
        change(&mut f);
        main_state(&mut client(&mut f), AT, Judged::ByReports)
    };
    assert_eq!(with(&|_| {}).unwrap().state, MainState::Green);
    let page = |numbers: std::ops::RangeInclusive<u64>| -> Value {
        let numbered = |n| {
            let mut r = good.clone();
            r["id"] = json!(n);
            r
        };
        numbers.rev().map(numbered).collect::<Vec<_>>().into()
    };
    let second = format!("{REPORTS}2");
    // One came in while the pages were read, and moved the others on.
    assert_eq!(with(&|f| f.json(&second, page(1..=11))).unwrap().state, MainState::Green);
    for (why, change) in [
        (
            "holds 59 of 60",
            Box::new(|f: &mut Fake| f.json(&second, page(1..=9))) as Box<dyn Fn(&mut Fake)>,
        ),
        ("the server gave no list", Box::new(|f| f.json(&second, json!({})))),
        ("the server gave no list", Box::new(|f| f.remove_json(&second))),
        ("error: 403", Box::new(|f| f.error(&second, REFUSED))),
        (
            "more than 20 pages",
            Box::new(|f| (3..=21).for_each(|n| f.json(&format!("{REPORTS}{n}"), page(1..=1)))),
        ),
    ] {
        let said = with(&*change).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

/// Only a page of this repository becomes a link.
#[test]
fn a_report_that_names_no_run_of_this_repository_is_not_known() {
    let files = [("check.yml", "name: check\non: push\njobs:\n  tides: {}\n")];
    let of = |page: &str| {
        let mut r = report(1, "check / tides (push)", "success", "Successful in 6s");
        r["target_url"] = json!(page);
        main_state(&mut client(&mut elsewhere(&[r], &files)), AT, Judged::ByReports)
    };
    for good in [
        "/example/tides/actions/runs/9/jobs/2",
        "https://gitea.invalid/Example/tides/actions/runs/9/jobs/2",
    ] {
        let run = of(good).unwrap().run.unwrap();
        assert_eq!(run.address, format!("{AT}/actions/runs/9/jobs/2"), "{good}");
    }
    for bad in [
        "/other/tides/actions/runs/9/jobs/2",
        "https://elsewhere.invalid/example/tides/actions/runs/9/jobs/2",
        "https://elsewhere.invalid/build/7",
        "/example/tides/actions/runs/9",
        "/example/tides/actions/runs/9\"onclick=/jobs/2",
        "/example/tides/actions/runs/9/jobs/2?x=1",
        "",
    ] {
        let said = of(bad).unwrap_err();
        assert!(said.contains("names no run of this repository"), "{bad}: {said}");
    }
}

/// Which jobs a matrix or a condition makes is not worked out: the names differ then, and that is no green.
#[test]
fn a_job_whose_name_is_made_at_run_time_leaves_main_not_known() {
    let of = |file: &str, reports: &[Value]| {
        let mut f = elsewhere(reports, &[("check.yml", file)]);
        main_state(&mut client(&mut f), AT, Judged::ByReports)
    };
    let one = [report(1, "check.yml / tides (linux) (push)", "success", "Successful in 6s")];
    let matrix = "on: [push]\njobs:\n  tides:\n    strategy: {matrix: {os: [linux]}}\n";
    assert!(of(matrix, &one).unwrap_err().contains("has not reported: check.yml / tides (push)"));
    for (file, why) in [("jobs: {}", "does not say what starts it"), ("a: [", "cannot be read")] {
        let said = of(file, &one).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
    let mut none = elsewhere(&one, &[]);
    none.remove_json(WORKFLOWS);
    let said = main_state(&mut client(&mut none), AT, Judged::ByReports).unwrap_err();
    assert_eq!(said, "it has no folder of workflows");
}

/// The page shows a reason as it is, and each repository is read by what the job may ask of it.
#[test]
fn the_board_s_repositories_are_read_as_the_job_may_and_no_reason_is_an_answer_of_curl() {
    let mut f = elsewhere(
        &[report(1, "check / tides (push)", "success", "Successful in 1s")],
        &[("check.yml", "name: check\non: push\njobs:\n  tides: {}\n")],
    );
    let also = ["example/tides".to_string()];
    let mains = Mains {
        project: "example/lamps",
        lands: Judged::ByWorkflows { own: None },
        roadmap: "example/tides",
        own_run: None,
        also: &also,
    };
    let read = mains.read(&mut f, "https://gitea.invalid", "t");
    let names: Vec<&str> = read.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["example/lamps", "example/tides", "example/tides"]);
    assert_eq!(
        read[1].main.as_ref().unwrap_err(),
        "the server does not let this job read it; the log of the job that made this page says why"
    );
    assert_eq!(read[2].main.as_ref().unwrap().state, MainState::Green);
    // The readers still know an answer that says there is none.
    assert_eq!(
        Client::new(&mut Readable(&mut f), "https://gitea.invalid", "example/tides", "t").run(9),
        Ok(None)
    );
}
