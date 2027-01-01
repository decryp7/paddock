// ci-runs-reader: the tests of the run whose failed tests go first
use super::*;
use crate::ci_runs::client::rerun_jobs;
use crate::ci_runs::testutil::Fake;

use crate::plan_since::{GiteaRuns, Scope, failed_tests};
use serde_json::{Value, json};

const RUNS: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs";
const WITH: &str = "on:\n  workflow_dispatch:\n    inputs:\n      failed_first:\n        default: \"\"\njobs:\n";

/// Runs of `fix/x`, newest first: number, status, conclusion and, where somebody has to ask, whether its jobs can be read; none of them failed.
fn served(runs: &[(u64, &str, &str, bool)]) -> Fake {
    let mut fake = Fake::default();
    let list: Vec<Value> = runs
        .iter()
        .map(|(id, status, conclusion, _)| {
            json!({"id": id, "path": "ci.yml@refs/heads/fix/x", "head_branch": "fix/x", "status": status, "conclusion": conclusion, "event": "workflow_dispatch"})
        })
        .collect();
    fake.json(
        &format!("{RUNS}?event=workflow_dispatch&branch=fix/x&limit=50&page=1"),
        json!({"workflow_runs": list}),
    );
    for (id, ..) in runs.iter().filter(|r| r.3) {
        fake.json(
            &format!("{RUNS}/{id}/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 1, "name": "crate", "status": "completed", "conclusion": "cancelled"}]}),
        );
    }
    fake
}

fn ask(fake: &mut Fake) -> Result<Option<u64>, String> {
    last_red(
        &mut Client::new(fake, "https://gitea.invalid", "example/paddock", "t"),
        "ci.yml",
        "fix/x",
    )
}

#[test]
fn the_newest_run_that_says_something_decides() {
    let red = (7, "completed", "failure", false);
    let green = (7, "completed", "success", false);
    for (runs, want) in [
        (vec![], None),
        (vec![red], Some(7)),
        (vec![green, (6, "completed", "failure", false)], None),
        // Stopped or still going without a failed job: the run before it speaks. With one: the next test, on recorded runs.
        (vec![(8, "completed", "cancelled", true), red], Some(7)),
        (vec![(8, "in_progress", "", true), red], Some(7)),
        (vec![(8, "in_progress", "", true), green], None),
        (vec![(8, "completed", "skipped", false), red], Some(7)),
    ] {
        assert_eq!(ask(&mut served(&runs)), Ok(want), "{runs:?}");
    }
    // A job list that can't be read is not "nothing failed".
    ask(&mut served(&[(8, "completed", "cancelled", false), red])).unwrap_err();
}

/// Real runs that were stopped: two landings after a real red, a trial after a flaky test, and a landing whose one failed job failed because it
/// was stopped. The next run must get the failed tests of the first three, and of the last nothing: tests had failed in a job of it that was
/// cancelled before its end, and a job without an end is not judged.
#[test]
fn the_failed_tests_of_a_stopped_run_go_first_in_the_next() {
    let mut got = String::new();
    for (shape, id) in [
        ("landing-stopped-on-a-red", 11278),
        ("landing-stopped-on-a-red-2", 11339),
        ("trial-stopped-after-a-flaky-test", 10276),
        ("stopped-without-a-red", 12992),
    ] {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/runs")
            .join(shape);
        for goes_on in [false, true] {
            let mut fake = Fake::from_dir(&dir, "example/paddock");
            let mut runs = fake.take_runs();
            let branch = runs[0]["head_branch"].as_str().unwrap().to_string();
            if goes_on {
                // The repaired trial is sent while the red one still goes.
                runs[0]["status"] = "in_progress".into();
                runs[0]["conclusion"] = "".into();
            }
            fake.json(
                &format!("{RUNS}?event=workflow_dispatch&branch={}&limit=50&page=1", encode_path(&branch)),
                json!({"workflow_runs": runs}),
            );
            let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
            let red = last_red(&mut client, "ci.yml", &branch).unwrap();
            got += &format!("{shape}{}: {red:?}\n", if goes_on { ", still going" } else { "" });
        }
        let mut fake = Fake::from_dir(&dir, "example/paddock");
        let mut runs = GiteaRuns::new(&mut fake, "https://gitea.invalid", "example/paddock", "t".into());
        let plan = failed_tests(&mut runs, rerun_jobs, id).unwrap();
        assert_eq!(plan.everything, None);
        for job in &plan.reruns {
            if let Scope::Tests { filter, .. } = &job.scope {
                got += &format!("  {}: {filter}\n", job.name);
            }
        }
    }
    assert_eq!(got, WANT);
}

/// Each test as the log of its job names it (`FAIL`, or `FLKY-FL` for the last).
const WANT: &str = "\
landing-stopped-on-a-red: Some(11278)
landing-stopped-on-a-red, still going: Some(11278)
  paddock-dev (macos-latest): (binary_id(=paddock-dev::it) & test(=wait_worktree::a_second_wait_for_another_target_waits_within_its_max_another_worktree_runs_and_a_signal_frees_the_lock))
  paddock-dev (ubuntu-latest, 1/3): (binary_id(=paddock-dev::it) & test(=wait_worktree::a_second_wait_for_another_target_waits_within_its_max_another_worktree_runs_and_a_signal_frees_the_lock))
landing-stopped-on-a-red-2: Some(11339)
landing-stopped-on-a-red-2, still going: Some(11339)
  paddock-dev (ubuntu-latest, 3/3): (binary_id(=paddock-dev::it) & test(=wait_worktree::a_second_wait_for_the_same_target_joins_the_running_one_and_both_end_with_its_result))
trial-stopped-after-a-flaky-test: Some(10276)
trial-stopped-after-a-flaky-test, still going: Some(10276)
  app pitcrew (windows-latest): (binary_id(=pitcrew-service) & test(=process::tests::stops_a_tool_that_hangs))
stopped-without-a-red: None
stopped-without-a-red, still going: None
";

#[test]
fn only_a_whole_run_of_a_workflow_that_takes_it_gets_the_number() {
    let get = |text: &str, inputs: &[(&str, &str)], runs: &[(u64, &str, &str, bool)]| {
        let inputs: Vec<(String, String)> = inputs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        let (mut fake, mut said) = (served(runs), String::new());
        let mut client = Client::new(&mut fake, "https://gitea.invalid", "example/paddock", "t");
        let read = |_: &str| Some(text.to_string());
        (
            of(&mut client, "ci.yml", &read, "refs/heads/fix/x", &inputs, &mut |l| said.push_str(l)),
            said,
        )
    };
    let red = [(7, "completed", "failure", false)];
    assert_eq!(get(WITH, &[], &red).0, Some(7));
    assert_eq!(get(WITH, &[("base", "abc")], &red).0, Some(7));
    assert_eq!(get(&WITH.replace("failed_first", "other"), &[], &red).0, None);
    for given in [("since_run", "7"), ("app", "dyno"), ("failed_first", "3")] {
        assert_eq!(get(WITH, &[given], &red).0, None, "{given:?}");
    }
    // Not known: said, and the run goes out all the same.
    let (none, said) = get(WITH, &[], &[(8, "completed", "cancelled", false)]);
    assert!(none.is_none() && said.starts_with("::warning::"), "{said}");
}
