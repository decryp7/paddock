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
    let d = decide(Guard::GreenMain, &Finding::NotMeasured("no nightly".into()), None, &mut Vec::new());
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

fn apps() -> BTreeSet<String> {
    ["debrief", "dyno", "pitwall"].map(String::from).into()
}

fn main_run(id: u64, workflow: &str, sha: &str, failed: &[&str]) -> MainRun {
    MainRun {
        id,
        workflow: workflow.into(),
        sha: sha.into(),
        failed: failed.iter().map(|s| s.to_string()).collect(),
        // The scope line of the run lists its app jobs with their app leg, as the planner writes them (the name here is a fixture's).
        expected: failed
            .iter()
            .filter_map(|n| {
                let app = crate::run_scope::strip_caller(n).strip_prefix("app ")?.split(" (").next()?;
                let leg = [("app".to_string(), app.to_string())].into();
                Some((
                    n.to_string(),
                    crate::run_scope::Expected {
                        job: "app".into(),
                        leg,
                        ..Default::default()
                    },
                ))
            })
            .collect(),
        created_ms: Some(NOW - 3_600_000.0),
    }
}

/// 2026-11-24T08:00:00Z.
const NOW: f64 = 1_795_507_200_000.0;

fn demos() -> BTreeSet<String> {
    ["shell-demo".to_string()].into()
}

/// The nightly tests the demos whatever the active set says, and `nightly_hold` holds a landing on each of its red jobs, so a red demo leg
/// refuses here too and is no inactive app's fix item. Positive control: the same leg of a product is.
#[test]
fn a_red_demo_leg_stops_a_train_as_it_holds_a_landing() {
    let apps: BTreeSet<String> = ["dyno", "shell-demo"].map(String::from).into();
    let push = main_run(8891, "ci.yml", HEAD, &[]);
    let red = |app: &str, answered: &BTreeSet<String>| {
        let job = format!("app {app} (ubuntu-latest)");
        let nightly = main_run(8890, "nightly.yml", HEAD, &[&format!("everything / {job}")]);
        green_main(Some(&nightly), Some(&push), &apps, NOW, &mut |_| Ok(answered.clone()))
    };
    let g = red("shell-demo", &demos());
    assert!(
        matches!(&g.finding, Finding::Refuse { why, .. } if why.contains("app shell-demo")) && g.fix_items.is_empty(),
        "{g:?}"
    );
    let g = red("dyno", &demos());
    assert!(matches!(&g.finding, Finding::Pass(_)) && g.fix_items.contains_key("dyno"), "{g:?}");
    // Decision 907 of 2026-12-22: a commit whose set takes the demos out of the nightly answers for none, so a red demo is a fix item.
    let g = red("shell-demo", &BTreeSet::new());
    assert!(
        matches!(&g.finding, Finding::Pass(_)) && g.fix_items.contains_key("shell-demo"),
        "{g:?}"
    );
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

/// The refusal names only the red runs as red: at train ba's landing it read "main is red ... (nightly run 9772 ... and push run 9791
/// ...)" and the green push run 9791 was taken for a red one. A green run it read is named as green, apart from the red ones.
#[test]
fn a_green_main_refusal_names_a_green_run_it_read_as_green_not_among_the_red() {
    let nightly = main_run(8890, "nightly.yml", HEAD, &["everything / crate (windows-latest)"]);
    let push = main_run(8891, "ci.yml", OLD, &[]);
    let mut none_active = |_: &str| Ok(BTreeSet::new());
    let g = green_main(Some(&nightly), Some(&push), &apps(), NOW, &mut none_active);
    let Finding::Refuse { why, .. } = &g.finding else { panic!("{g:?}") };
    let (red, rest) = why.split_once("; ").unwrap_or((why.as_str(), ""));
    assert!(red.contains("run 8890") && !red.contains("8891"), "{why}");
    assert!(rest.contains("push run 8891") && rest.contains("green"), "{why}");
}

#[test]
fn a_red_foundation_or_active_app_on_main_stops_a_train_and_an_inactive_apps_failure_is_its_fix_item() {
    let nightly = main_run(
        8890,
        "nightly.yml",
        HEAD,
        &[
            "everything / app pitwall (ubuntu-latest, e2e-1)",
            "installers (Pitwall, no publish)",
            "everything / crate (windows-latest)",
        ],
    );
    let push = main_run(8891, "ci.yml", HEAD, &["app dyno (macos-latest)"]);
    let mut none_active = |_: &str| Ok(BTreeSet::new());
    let g = green_main(Some(&nightly), Some(&push), &apps(), NOW, &mut none_active);
    let Finding::Refuse { why, next } = &g.finding else {
        panic!("{g:?}")
    };
    assert!(
        why.contains("crate (windows-latest)") && !why.contains("pitwall") && !why.contains("dyno"),
        "{why}"
    );
    assert!(next.contains("--red-main-anyway"), "{next}");
    assert_eq!(g.fix_items["pitwall"].len(), 2);
    assert_eq!(g.fix_items["dyno"], ["ci.yml: app dyno (macos-latest)"]);
    // Only inactive apps red: the train goes, the fix items are printed.
    let nightly = main_run(8890, "nightly.yml", HEAD, &["everything / app pitwall (ubuntu-latest, e2e-1)"]);
    let g = green_main(Some(&nightly), Some(&push), &apps(), NOW, &mut none_active);
    assert!(matches!(g.finding, Finding::Pass(_)), "{g:?}");
    assert_eq!(g.fix_items.len(), 2);
    // Positive control: with dyno active at the push run's commit, its failure stops the train.
    let mut dyno_at_head = |sha: &str| Ok(if sha == OLD { ["dyno".to_string()].into() } else { BTreeSet::new() });
    let push_old = main_run(8891, "ci.yml", OLD, &["app dyno (macos-latest)"]);
    let g = green_main(Some(&nightly), Some(&push_old), &apps(), NOW, &mut dyno_at_head);
    assert!(
        matches!(&g.finding, Finding::Refuse { why, .. } if why.contains("app dyno")),
        "{g:?}"
    );
    // Nothing to read, or an unreadable active set: not measured.
    assert!(matches!(
        green_main(None, Some(&push), &apps(), NOW, &mut none_active).finding,
        Finding::NotMeasured(_)
    ));
    // A nightly from three days ago speaks for an older main (the schedule is off): not measured, though it was green.
    let mut stale = main_run(8800, "nightly.yml", HEAD, &[]);
    stale.created_ms = Some(NOW - 72.0 * 3_600_000.0);
    let g = green_main(
        Some(&stale),
        Some(&main_run(8891, "ci.yml", HEAD, &[])),
        &apps(),
        NOW,
        &mut none_active,
    );
    assert!(matches!(&g.finding, Finding::NotMeasured(why) if why.contains("72 h old")), "{g:?}");
    let mut broken = |_: &str| Err("HTTP 500".to_string());
    assert!(matches!(
        green_main(Some(&nightly), Some(&push), &apps(), NOW, &mut broken).finding,
        Finding::NotMeasured(_)
    ));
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

#[test]
fn main_is_read_from_the_newest_nightly_that_measured_something_and_the_newest_push_run() {
    let mut f = Fake::default();
    f.json(
        &format!("{API}/runs?branch=main&limit=50&page=1"),
        json!({"total_count": 5, "workflow_runs": [
            listed(905, "nightly.yml@refs/heads/main", "schedule", "cancelled", "", HEAD),
            listed(904, "nightly.yml@refs/heads/main", "schedule", "success", "", HEAD),
            listed(903, "ci.yml@refs/heads/main", "push", "failure", "fix: x", HEAD),
            listed(902, "ci.yml@refs/heads/main", "push", "success", "fix: y", OLD),
            listed(901, "nightly.yml@refs/heads/main", "schedule", "failure", "", OLD),
        ]}),
    );
    // 904: the gate said "nothing to do" (main unchanged): every other job skipped, so it measured nothing.
    f.json(
        &format!("{API}/runs/904/jobs?limit=50&page=1"),
        json!({"jobs": [job(40, "gate (main changed since the last green nightly?)", "success"), job(41, "everything / crate (ubuntu-latest)", "skipped")]}),
    );
    f.json(
        &format!("{API}/runs/903/jobs?limit=50&page=1"),
        json!({"jobs": [job(29, "plan", "success"), job(30, "app dyno (macos-latest)", "failure")]}),
    );
    // The plan job's log holds the scope line that says the app job's app (read only for a run with a failed job).
    let (line, rest) = crate::run_scope::TEST_COMPLETE.split_once('\n').unwrap();
    let mut scope: Value = serde_json::from_str(line.strip_prefix("plan scope: ").unwrap()).unwrap();
    scope["expected"]["app dyno (macos-latest)"] = json!({"job": "app", "leg": {"app": "dyno"}, "projects": []});
    f.log(29, &format!("plan scope: {scope}\n{rest}"));
    f.json(
        &format!("{API}/runs/901/jobs?limit=50&page=1"),
        json!({"jobs": [job(10, "gate (main changed since the last green nightly?)", "success"), job(9, "everything / plan", "success"), job(11, "everything / crate (windows-latest)", "failure")]}),
    );
    // The nightly calls ci.yml: the called plan job (`everything / plan`) holds the v3 scope line, and its jobs are listed under the
    // caller's prefix, which the lookup strips.
    let mut scope: Value = serde_json::from_str(line.strip_prefix("plan scope: ").unwrap()).unwrap();
    scope["expected"]["crate (windows-latest)"] = json!({"job": "crate", "leg": {"os": "windows-latest"}, "projects": ["crates"]});
    f.log(9, &format!("plan scope: {scope}\n{rest}"));
    let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
    let (nightly, push) = read_main(&mut c).unwrap();
    let at = |mut r: MainRun| {
        r.created_ms = super::super::time::ts("2026-11-24T05:00:00Z");
        r
    };
    let mut nightly = nightly.unwrap();
    // The caller-prefixed failed job is placed through the called plan job's line.
    assert_eq!(nightly.expected["crate (windows-latest)"].job, "crate");
    nightly.expected.clear();
    assert_eq!(
        nightly,
        at(main_run(901, "nightly.yml", OLD, &["everything / crate (windows-latest)"]))
    );
    // The fixture's scope line also expects its conformance job; the app job's entry is the one that matters here.
    let mut push = push.unwrap();
    push.expected.retain(|name, _| name.starts_with("app "));
    assert_eq!(push, at(main_run(903, "ci.yml", HEAD, &["app dyno (macos-latest)"])));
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
        read_main(&mut c).map(|(n, _)| n.map(|n| (n.id, n.failed)))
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

/// The repository-wide audits run on the train's head before a dispatch (user, 2026-11-25), blocking from the start (established
/// tests): a failure refuses with the rows' tail and the next step; a checkout that is not the head, or is dirty, is not measured and the
/// audits never run on it; only exit 0 passes.
#[test]
fn the_train_audits_refuse_a_red_head_and_never_pass_on_another_tree() {
    let at = |head: &str, dirty: bool| Ok(Checkout { head: head.into(), dirty });
    let mut ran = 0;
    let mut green = || {
        ran += 1;
        Ok((Some(0), "ok".to_string()))
    };
    assert!(matches!(train_audits(at(HEAD, false), HEAD, TRAIN, &mut green), Finding::Pass(_)));
    assert_eq!(ran, 1);
    let mut never = || -> AuditRun { panic!("the audits never run on another tree") };
    assert!(matches!(
        train_audits(at(OLD, false), HEAD, TRAIN, &mut never),
        Finding::NotMeasured(_)
    ));
    assert!(matches!(
        train_audits(at(HEAD, true), HEAD, TRAIN, &mut never),
        Finding::NotMeasured(_)
    ));
    assert!(matches!(
        train_audits(Err("no git".into()), HEAD, TRAIN, &mut never),
        Finding::NotMeasured(_)
    ));
    let Finding::Refuse { why, next } = train_audits(at(HEAD, false), HEAD, TRAIN, &mut || {
        Ok((Some(5), "member-audits FAILED: golden::x".into()))
    }) else {
        panic!()
    };
    assert!(why.contains("golden::x") && why.contains("exit 5"), "{why}");
    assert!(next.contains("--only member-audits,conformance"), "{next}");
    for nm in [Ok((Some(6), "not measured".to_string())), Err("could not start".to_string())] {
        let mut r = Some(nm);
        assert!(matches!(
            train_audits(at(HEAD, false), HEAD, TRAIN, &mut || r.take().unwrap()),
            Finding::NotMeasured(_)
        ));
    }
    // A refusal stops the dispatch.
    let refuse = Finding::Refuse {
        why: "w".into(),
        next: "n".into(),
    };
    assert!(matches!(
        decide(Guard::TrainAudits, &refuse, None, &mut Vec::new()),
        Decision::Stop { not_measured: false, .. }
    ));
    // The coordinator's override lets it go, logged.
    assert!(matches!(
        decide(Guard::TrainAudits, &refuse, Some("known red, fixed next"), &mut Vec::new()),
        Decision::Go(_)
    ));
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
/// round. The failed-first guard applies to every branch's full dispatch of a workflow that takes `since_run`; green-main and the train
/// audits stay a train's.
#[test]
fn the_failed_first_guard_covers_every_branch_and_the_train_guards_stay_on_trains() {
    let full: Vec<(String, String)> = Vec::new();
    let round = vec![("since_run".to_string(), "10800".to_string())];
    let member = vec![("base".to_string(), HEAD.to_string())];
    for git_ref in ["fix/x", "ci/one-command-land", "refs/heads/fix/x"] {
        let a = applies(git_ref, RunKind::of(&full), true);
        assert!(a.failed_first && !a.green_main && !a.audits, "{git_ref}: {a:?}");
    }
    let t = applies("train/2026-12-18-a", RunKind::of(&full), true);
    assert!(t.failed_first && t.green_main && t.audits, "{t:?}");
    // Positive controls: a failed-only round, a member run and a workflow without `since_run` have no failed-first guard.
    assert!(!applies("fix/x", RunKind::of(&round), true).failed_first);
    assert!(!applies("fix/x", RunKind::of(&member), true).failed_first);
    assert!(!applies("fix/x", RunKind::of(&full), false).failed_first);
    assert!(
        !applies("train/a", RunKind::of(&round), true).green_main,
        "a train's failed-only round skips green-main"
    );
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
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"])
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
}
