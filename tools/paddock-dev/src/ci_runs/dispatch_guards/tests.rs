// ci-runs-reader: the tests of the dispatch guards, over the fake runs API
use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::{Value, json};

const HEAD: &str = "1111111111111111111111111111111111111111";
const OLD: &str = "0000000000000000000000000000000000000000";

fn run(id: u64, kind: Option<RunKind>, head: &str, conclusion: &str) -> TrainRun {
    TrainRun {
        id,
        head: head.into(),
        finished: !conclusion.is_empty(),
        conclusion: conclusion.into(),
        kind,
    }
}

const TRAIN: &str = "train/2026-11-24-1";

#[test]
fn a_full_run_after_a_red_full_run_is_refused_until_a_failed_only_round_is_green_on_the_head() {
    // Newest first: round 8870 (since 8868) failed on the head; full run 8868 failed on an older head.
    let mut runs = vec![
        run(8870, Some(RunKind::Since(8868)), HEAD, "failure"),
        run(8868, Some(RunKind::Full), OLD, "failure"),
    ];
    let Finding::Refuse { why, next } = failed_first(&runs, HEAD, "ci.yml", TRAIN) else {
        panic!("{:?}", failed_first(&runs, HEAD, "ci.yml", TRAIN))
    };
    assert!(why.contains("last full run 8868") && why.contains("failure"), "{why}");
    // The exact failed-only command: the newest red run of the chain.
    assert!(
        next.contains(&format!("./dev ci dispatch ci.yml --ref {TRAIN} --input since_run=8870 --max 2h")),
        "{next}"
    );
    assert!(next.contains("--full-anyway"), "{next}");
    // A green round on an older head does not count: the head moved after it.
    runs.insert(0, run(8871, Some(RunKind::Since(8870)), OLD, "success"));
    assert!(matches!(failed_first(&runs, HEAD, "ci.yml", TRAIN), Finding::Refuse { .. }));
    // A round still going is named as the thing to wait for.
    runs.insert(0, run(8872, Some(RunKind::Since(8870)), HEAD, ""));
    let Finding::Refuse { next, .. } = failed_first(&runs, HEAD, "ci.yml", TRAIN) else {
        panic!()
    };
    assert!(next.contains("wait for failed-only round(s) 8872"), "{next}");
    // Positive control: the same round green on the head lets the full run go.
    runs[0] = run(8872, Some(RunKind::Since(8870)), HEAD, "success");
    assert!(matches!(failed_first(&runs, HEAD, "ci.yml", TRAIN), Finding::Pass(_)));
}

#[test]
fn a_red_full_run_without_a_round_names_itself_and_a_green_or_missing_one_passes() {
    let runs = vec![run(8868, Some(RunKind::Full), HEAD, "failure")];
    let Finding::Refuse { next, .. } = failed_first(&runs, HEAD, "ci.yml", TRAIN) else {
        panic!()
    };
    assert!(next.contains("--input since_run=8868"), "{next}");
    assert!(matches!(
        failed_first(&[run(8868, Some(RunKind::Full), HEAD, "success")], HEAD, "ci.yml", TRAIN),
        Finding::Pass(_)
    ));
    assert!(matches!(failed_first(&[], HEAD, "ci.yml", TRAIN), Finding::Pass(_)));
    // A cancelled full run measured nothing: the older one decides. Member runs and parts never count.
    let runs = vec![
        run(8880, Some(RunKind::Full), HEAD, "cancelled"),
        run(8879, Some(RunKind::Member), HEAD, "failure"),
        run(8878, Some(RunKind::Full), OLD, "failure"),
    ];
    let Finding::Refuse { why, .. } = failed_first(&runs, HEAD, "ci.yml", TRAIN) else {
        panic!()
    };
    assert!(why.contains("8878"), "{why}");
    // A finished run whose kind cannot be told may be a newer full run: not measured, never a pass.
    let runs = vec![run(8881, None, HEAD, "success"), run(8878, Some(RunKind::Full), OLD, "failure")];
    assert!(matches!(failed_first(&runs, HEAD, "ci.yml", TRAIN), Finding::NotMeasured(_)));
}

/// Decision 932 of 2026-12-23: every guard blocks. A refusal stops the dispatch with the ::error:: and the exact command, a finding that
/// could not look stops it too (exit 6), the coordinator's override goes on and logs its reason, and a pass goes on with no warning.
#[test]
fn a_guard_refuses_and_stops_the_dispatch_and_an_override_is_logged() {
    let refuse = Finding::Refuse {
        why: "the last full run 8868 is failure".into(),
        next: "./dev ci dispatch ci.yml --ref train/x --input since_run=8868 --max 2h".into(),
    };
    let mut log = Vec::new();
    let d = decide(Guard::FailedFirst, &refuse, None, &mut log);
    let text = String::from_utf8(log).unwrap();
    assert!(
        matches!(&d, Decision::Stop { not_measured: false, message } if message.contains("since_run=8868")),
        "{d:?}"
    );
    assert!(text.starts_with("::error::dispatch: refused by guard failed-first"), "{text}");
    // Not measured stops too, with its own exit.
    let d = decide(
        Guard::FailedFirst,
        &Finding::NotMeasured("no nightly".into()),
        None,
        &mut Vec::new(),
    );
    assert!(matches!(d, Decision::Stop { not_measured: true, .. }));
    // The coordinator's override goes on and logs the reason.
    let mut log = Vec::new();
    let d = decide(Guard::FailedFirst, &refuse, Some("test renamed in the fix"), &mut log);
    let text = String::from_utf8(log).unwrap();
    assert!(matches!(&d, Decision::Go(row) if row["overridden"] == "test renamed in the fix"));
    assert!(text.contains("--full-anyway \"test renamed in the fix\""), "{text}");
    // Positive control: a pass goes on without a warning.
    let mut log = Vec::new();
    assert!(matches!(
        decide(Guard::FailedFirst, &Finding::Pass("green".into()), None, &mut log),
        Decision::Go(_)
    ));
    assert!(!String::from_utf8(log).unwrap().contains("::"));
}

#[test]
fn the_demos_are_the_apps_whose_contract_declares_installers() {
    let dir = tempfile::tempdir().unwrap();
    for (app, contract) in [
        ("a-demo", r#"{"cargo": ["x"], "bundle": {}}"#),
        ("a-product", r#"{"cargo": ["x"]}"#),
    ] {
        std::fs::create_dir_all(dir.path().join("apps").join(app)).unwrap();
        std::fs::write(dir.path().join("apps").join(app).join("paddock.ci.json"), contract).unwrap();
    }
    assert_eq!(demos_in(dir.path()), Ok(["a-demo".to_string()].into()));
    std::fs::write(dir.path().join("apps/a-product/paddock.ci.json"), "{").unwrap();
    assert!(demos_in(dir.path()).is_err(), "an unreadable contract is no answer");
}

fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": conclusion, "status": "completed", "runner_id": 1,
           "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z",
           "steps": [{"name": "run", "conclusion": conclusion, "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z"}]})
}

fn caller(id: u64, name: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": "failure", "status": "completed", "runner_id": 0,
           "started_at": "2026-11-24T01:00:00Z", "completed_at": "2026-11-24T01:10:00Z", "steps": []})
}

fn jobs_of(list: Vec<Value>) -> Vec<TimedJob> {
    let mut f = Fake::default();
    let url = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions/runs/1/jobs?limit=50&page=1";
    f.json(url, json!({"jobs": list, "total_count": 0}));
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    c.timed_jobs(1).unwrap().unwrap()
}

#[test]
fn a_callers_and_an_aggregates_failure_are_not_counted_twice_and_a_cancelled_job_is_not_measured() {
    let jobs = jobs_of(vec![
        caller(1, "everything"),
        job(2, "everything / crate (windows-latest)", "failure"),
        job(3, "installers verdict (the nightly built them, or it fails)", "failure"),
        job(4, "fuzz (paddock-ipc)", "cancelled"),
        job(5, "C100 (every check runs somewhere)", "success"),
        job(6, "mark the green nightly", "skipped"),
    ]);
    assert_eq!(
        failed_jobs(&jobs),
        [
            "everything / crate (windows-latest)",
            "fuzz (paddock-ipc) (cancelled: not measured)"
        ]
    );
    // Positive control: an aggregate that failed alone is a failure of its own.
    let alone = jobs_of(vec![job(3, "installers verdict (the nightly built them, or it fails)", "failure")]);
    assert_eq!(failed_jobs(&alone).len(), 1);
}

const API: &str = "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions";

fn listed(id: u64, path: &str, event: &str, conclusion: &str, title: &str, sha: &str) -> Value {
    json!({"id": id, "path": path, "event": event, "status": "completed", "conclusion": conclusion, "head_sha": sha,
           "display_title": title, "created_at": "2026-11-24T05:00:00Z"})
}

/// The scope line a nightly's plan job logs when it planned one crate job, `name`.
fn foundation_scope(name: &str) -> String {
    let (line, _) = crate::run_scope::TEST_COMPLETE.split_once('\n').unwrap();
    let mut scope: Value = serde_json::from_str(line.strip_prefix("plan scope: ").unwrap()).unwrap();
    scope["expected"] = json!({name: {"job": "crate", "leg": {}, "projects": ["crates"]}});
    format!("plan scope: {scope}\n")
}

/// Decision 892 of 2026-12-22: the weekly run of the inactive apps is a scheduled run on main and the newest finished one, red, yet it is
/// never "the newest nightly": the green-main guard reads the night before it and does not even list the weekly run's jobs (an unlisted job
/// request fails the fake). Positive control: the same list with the red run named nightly.yml makes it the nightly.
#[test]
fn a_newer_red_weekly_run_of_the_inactive_apps_is_never_the_newest_nightly() {
    let weekly = |path: &str| {
        let mut f = Fake::default();
        f.json(
            &format!("{API}/runs?branch=main&limit=50&page=1"),
            json!({"total_count": 2, "workflow_runs": [
                listed(911, path, "schedule", "failure", "", HEAD),
                listed(910, "nightly.yml@refs/heads/main", "schedule", "success", "", HEAD),
            ]}),
        );
        f.json(
            &format!("{API}/runs/910/jobs?limit=50&page=1"),
            json!({"jobs": [job(50, "everything / plan", "success"), job(51, "everything / crate (ubuntu-latest)", "success")]}),
        );
        f.json(
            &format!("{API}/runs/911/jobs?limit=50&page=1"),
            json!({"jobs": [job(60, "everything / plan", "success"), job(61, "everything / app dyno (macos-latest)", "failure")]}),
        );
        f.log(50, &foundation_scope("crate (ubuntu-latest)"));
        f.log(60, "plan scope: none\n");
        f.log(61, "boom\n");
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
        newest_night(&mut c, false)
            .map_err(|u| u.why)
            .map(|n| n.map(|(r, jobs)| (r.id, failed_jobs(&jobs))))
    };
    assert_eq!(
        weekly("weekly-apps.yml@refs/heads/main").unwrap(),
        Some((910, vec![])),
        "the weekly run is no night"
    );
    assert_eq!(
        weekly("nightly.yml@refs/heads/main").unwrap().map(|(id, _)| id),
        Some(911),
        "positive control: the same run under the nightly's name is the newest nightly"
    );
}

#[test]
fn a_trains_runs_are_read_down_to_its_last_full_run_with_the_kind_from_the_token_or_the_plan_log() {
    let mut f = Fake::default();
    let path = format!("ci.yml@refs/heads/{TRAIN}");
    f.json(
        &format!("{API}/runs?event=workflow_dispatch&branch={TRAIN}&limit=50&page=1"),
        json!({"total_count": 5, "workflow_runs": [
            listed(8873, &format!("debrief.yml@refs/heads/{TRAIN}"), "workflow_dispatch", "failure", "debrief [dispatch 0123456789abcdef.full]", HEAD),
            listed(8872, &path, "workflow_dispatch", "failure", "ci [dispatch 0123456789abcdef.since-8868]", HEAD),
            listed(8868, &path, "workflow_dispatch", "failure", "chore(train): merge x", OLD),
            listed(8860, &path, "workflow_dispatch", "success", "ci [dispatch 0123456789abcdef.full]", OLD),
        ]}),
    );
    // 8868 has no token (dispatched before it): its plan job says it was full.
    f.json(
        &format!("{API}/runs/8868/jobs?limit=50&page=1"),
        json!({"jobs": [job(70, "plan (affected projects)", "success")]}),
    );
    f.log(
        70,
        "2026-11-23T10:00:00Z ::notice::...\n2026-11-23T10:00:01Z plan mode: full=true\n",
    );
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    let runs = read_train(&mut c, "ci.yml", TRAIN).unwrap();
    assert_eq!(
        runs,
        [
            run(8872, Some(RunKind::Since(8868)), HEAD, "failure"),
            run(8868, Some(RunKind::Full), OLD, "failure")
        ],
        "another workflow's run is left out, and the read stops at the last full run"
    );
    // Positive control: without the plan log the untagged run is unknown, and the guard says not measured.
    f.remove_json(&format!("{API}/runs/8868/jobs?limit=50&page=1"));
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    let runs = read_train(&mut c, "ci.yml", TRAIN).unwrap();
    assert_eq!(runs.last().unwrap().kind, None);
    assert!(matches!(failed_first(&runs, HEAD, "ci.yml", TRAIN), Finding::NotMeasured(_)));
}

#[test]
fn only_a_workflow_that_takes_since_run_has_the_failed_first_guard() {
    let read = |name: &str| {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.gitea/workflows")
                .join(name),
        )
        .ok()
    };
    assert!(takes_since_run("ci.yml", &read));
    assert!(takes_since_run("debrief.yml", &read));
    assert!(!takes_since_run("dyno-release.yml", &read));
}

/// A full run may go without a failed-only round when the round would add nothing (user, 2026-11-25): the commits since the red full
/// run only revert members cleanly, or the round would rerun everything anyway (a full run on the same head). The full run before
/// landing stays mandatory: these only skip the round before it.
#[test]
fn a_full_run_goes_without_a_round_after_a_clean_revert_or_when_the_round_would_be_full_anyway() {
    let runs = vec![run(8868, Some(RunKind::Full), OLD, "failure")];
    let refused = failed_first(&runs, HEAD, "ci.yml", TRAIN);
    assert!(matches!(refused, Finding::Refuse { .. }));
    let revert = Ok(Some("abc1234567 reverts the merge def4567890 exactly".to_string()));
    let Finding::Pass(why) = without_round(refused.clone(), revert, Ok(None)) else {
        panic!()
    };
    assert!(
        why.contains("no failed-only round is needed") && why.contains("reverts the merge"),
        "{why}"
    );
    assert!(why.contains("full run before landing"), "{why}");
    let full = Ok(Some("run 8868's plan job failed: nothing after it ran".to_string()));
    assert!(matches!(without_round(refused.clone(), Ok(None), full), Finding::Pass(_)));
    // Positive control: neither applies, or neither can be told: the refusal stands (never a pass on what could not be read).
    assert_eq!(without_round(refused.clone(), Ok(None), Ok(None)), refused);
    assert_eq!(without_round(refused.clone(), Err("no git".into()), Err("no API".into())), refused);
    // A pass or a not-measured finding is left as it is.
    let pass = Finding::Pass("green".into());
    assert_eq!(without_round(pass.clone(), revert_ok(), Ok(None)), pass);
    let nm = Finding::NotMeasured("x".into());
    assert_eq!(without_round(nm.clone(), revert_ok(), Ok(None)), nm);
}

fn revert_ok() -> Result<Option<String>, String> {
    Ok(Some("r".into()))
}

/// A clean revert: the commit undoes exactly the lines a member's merge brought (`git revert -m 1`, or the train's own
/// `revert: pull <branch> (merge <sha>)` without git's trailer); a revert with a change of its own, or of a commit that is not a merge,
/// is not one.
#[test]
fn a_clean_revert_of_a_member_merge_is_told_from_a_revert_with_more_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let o = crate::git_env::git()
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "train"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    let full = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-qb", "member"]);
    std::fs::write(root.join("b.txt"), "member line\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "feat: member"]);
    git(&["checkout", "-q", "train"]);
    git(&["merge", "-q", "--no-ff", "-m", "chore(train): merge member", "member"]);
    let merge = git(&["rev-parse", "HEAD"]);
    // The train's own style: no trailer, the merge named in the subject.
    git(&["rm", "-q", "b.txt"]);
    git(&["commit", "-qm", &format!("revert: pull member (merge {}) from train", &merge[..9])]);
    let head = git(&["rev-parse", "HEAD"]);
    let found = clean_reverts(root, &merge, &head).unwrap();
    assert!(found.as_deref().is_some_and(|w| w.contains(&merge[..10])), "{found:?}");
    // Not clean: the same revert with a change of its own.
    git(&["revert", "--no-edit", "HEAD"]);
    git(&["rm", "-q", "b.txt"]);
    std::fs::write(root.join("a.txt"), "one\nextra\n").unwrap();
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-qm",
        &format!("revert: pull member (merge {}) again, and more", &merge[..9]),
    ]);
    let dirty = git(&["rev-parse", "HEAD"]);
    assert_eq!(clean_reverts(root, &format!("{dirty}~1"), &dirty).unwrap(), None);
    // Not a member's merge: a revert of a plain commit.
    assert_eq!(
        clean_reverts(root, &full, &full).unwrap(),
        None,
        "nothing since the red run: no allowance"
    );
    // Every commit since the red run must be a clean revert: a fix beside one is not.
    assert_eq!(clean_reverts(root, &merge, &dirty).unwrap(), None);
}

/// User decision 759 (trains are gone, decision 709): after a red full run on ANY branch, the next full run waits for a green failed-only
/// round. The failed-first guard applies to every branch's full dispatch of a workflow that takes `since_run`; it is the only guard
/// (green-main and the train audits are deleted: decision 932 of 2026-12-23).
#[test]
fn the_failed_first_guard_covers_every_branch() {
    let full: Vec<(String, String)> = Vec::new();
    let round = vec![("since_run".to_string(), "10800".to_string())];
    let member = vec![("base".to_string(), HEAD.to_string())];
    for git_ref in ["fix/x", "ci/one-command-land", "refs/heads/fix/x", "train/2026-12-18-a"] {
        assert!(applies(RunKind::of(&full), true).failed_first, "{git_ref}");
    }
    // Positive controls: a failed-only round, a member run and a workflow without `since_run` have no failed-first guard.
    assert!(!applies(RunKind::of(&round), true).failed_first);
    assert!(!applies(RunKind::of(&member), true).failed_first);
    assert!(!applies(RunKind::of(&full), false).failed_first);
}

/// User decision 759 (3): a builder's trial after a red trial is the failed-only round of that red run first (`since_run`); once a round
/// after it is green, the next trial is the whole trial again. Runs are newest first, as `read_train` gives them.
#[test]
fn a_trial_after_a_red_trial_is_its_failed_only_round_until_a_round_is_green() {
    let member = || Some(RunKind::Member);
    // The last trial is red and nothing came after it: the next dispatch is its round.
    assert_eq!(trial_round(&[run(20, member(), HEAD, "failure")]), Some(20));
    // A red round after it: the next round reruns the newest red one.
    assert_eq!(
        trial_round(&[
            run(22, Some(RunKind::Since(20)), HEAD, "failure"),
            run(20, member(), OLD, "failure")
        ]),
        Some(22)
    );
    // A green round after it: the whole trial follows.
    assert_eq!(
        trial_round(&[
            run(23, Some(RunKind::Since(20)), HEAD, "success"),
            run(20, member(), OLD, "failure")
        ]),
        None
    );
    // A green last trial, a cancelled one, none at all: the whole trial.
    assert_eq!(trial_round(&[run(20, member(), HEAD, "success")]), None);
    assert_eq!(
        trial_round(&[run(21, member(), HEAD, "cancelled"), run(20, member(), HEAD, "success")]),
        None
    );
    assert_eq!(trial_round(&[]), None);
    // A round still running proves nothing yet: the next dispatch is a round again (wait for the running one before dispatching).
    let mut going = run(22, Some(RunKind::Since(20)), HEAD, "");
    going.finished = false;
    assert_eq!(trial_round(&[going, run(20, member(), OLD, "failure")]), Some(20));
}

/// "Declares installers" stands for "is a demo" (`plan_ci::declares_bundle`): this names the set, so a product that gets a `bundle` block does
/// not become a demo unseen (it would leave the nightly's and the guard's answers with the demos).
#[test]
fn the_live_demos_are_the_two_reference_apps() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(demos_in(&root), Ok(["shell-demo", "workbench-demo"].map(String::from).into()));
}

/// Decision 932 of 2026-12-23 (five landings of 22 December, red runs 11585, 11612, 11614, 11652, 11655, each printed "would refuse"):
/// `./dev land` skips the failed-only round when the head differs from the red run's commit only by merges of main, so the guard must let
/// that full run go, by the same function. Positive control: a commit of the branch's own after the red run is still refused.
#[test]
fn a_head_that_differs_from_the_red_run_only_by_merges_of_main_is_let_go_by_the_guard_land_uses() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let o = crate::git_env::git()
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["checkout", "-qb", "fix/x"]);
    std::fs::write(root.join("b.txt"), "own\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "fix: own"]);
    let red = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    std::fs::write(root.join("c.txt"), "main moves\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "chore: main moves"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&["checkout", "-q", "fix/x"]);
    git(&["merge", "-q", "--no-ff", "-m", "Merge origin/main into fix/x", "main"]);
    let merged = git(&["rev-parse", "HEAD"]);
    let runs = vec![run(11585, Some(RunKind::Full), &red, "failure")];
    let refused = failed_first(&runs, &merged, "ci.yml", "fix/x");
    assert!(matches!(refused, Finding::Refuse { .. }), "the bare guard refuses: {refused:?}");
    let allowed = round_not_needed(root, &red, &merged);
    assert!(allowed.as_ref().is_ok_and(|w| w.is_some()), "{allowed:?}");
    assert!(matches!(without_round(refused.clone(), allowed, Ok(None)), Finding::Pass(_)));
    // Positive control: the branch's own commit after the merge is something the round is for.
    std::fs::write(root.join("d.txt"), "more own\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "fix: more own"]);
    let own = git(&["rev-parse", "HEAD"]);
    assert_eq!(round_not_needed(root, &red, &own), Ok(None));
    assert_eq!(only_main_merges(root, &red, &own), Ok(None));
    // Positive control: the very commit of the red run (a second full run on an unchanged head) is no merge of main: the round is still due.
    assert_eq!(only_main_merges(root, &red, &red), Ok(None));
    assert_eq!(round_not_needed(root, &red, &red), Ok(None));
    let again = failed_first(&runs, &red, "ci.yml", "fix/x");
    assert!(
        matches!(
            without_round(again.clone(), round_not_needed(root, &red, &red), Ok(None)),
            Finding::Refuse { .. }
        ),
        "{again:?}"
    );
}

/// Decision 932 replay (decision 96's way: recorded shapes, not by hand each time): the 13 newest landings that reached main on 22 and 23
/// December, from `.git/paddock-pre-push/land/land-*/*-dispatch.log`. Each is `(landing, head, the last finished full run on its branch,
/// the failed-only round green on that head)`; the logs recorded `pass` for all of them, and the guard must say the same now. Positive
/// control: the same landing without its round is refused, so the pass is the round's.
#[test]
fn the_13_newest_landings_pass_the_failed_first_guard_as_they_did_then_and_the_missing_round_is_refused() {
    /// `(full run, round)` of the red run before a landing, when it had one.
    type RedRun = Option<(u64, u64)>;
    const LANDINGS: [(&str, &str, RedRun); 13] = [
        ("77354", "59235f0edb", Some((11747, 11751))),
        ("78651", "fec45d056d", None),
        ("29719", "73a980f61a", None),
        ("81731", "0c32d06c92", None),
        ("25441", "c0923f04b1", None),
        ("44824", "3d5873d98c", None),
        ("74311", "67a758a303", Some((11582, 11713))),
        ("43571", "fbd24b41f5", None),
        ("76428", "1c543e6e63", None),
        ("94011", "3681c4fa92", None),
        ("52231", "734b411f36", None),
        ("10243", "ff71808e05", None),
        ("87297", "3897f76906", Some((11672, 11692))),
    ];
    for (landing, head, red) in LANDINGS {
        let old = "2".repeat(40);
        let runs = match red {
            None => Vec::new(),
            Some((full, round)) => vec![
                run(round, Some(RunKind::Since(full)), head, "success"),
                run(full, Some(RunKind::Full), &old, "failure"),
            ],
        };
        let finding = failed_first(&runs, head, "ci.yml", "fix/x");
        assert!(matches!(finding, Finding::Pass(_)), "landing {landing}: {finding:?}");
        if let Some((full, _)) = red {
            let without = vec![run(full, Some(RunKind::Full), &old, "failure")];
            assert!(
                matches!(failed_first(&without, head, "ci.yml", "fix/x"), Finding::Refuse { .. }),
                "landing {landing}: without its round the guard refuses"
            );
        }
    }
}
