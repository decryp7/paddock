// ci-runs-reader: the tests of the nightly hold and the weekly runs, over the fake runs API
use super::*;
use crate::active_apps::apps_of;
use crate::ci_runs::testutil::Fake;

fn red(run: u64) -> Nightly {
    Nightly {
        workflow: NIGHTLY.into(),
        run,
        sha: "cc52afb2c08a2c941ef24c95b392ebca52ca8a41".into(),
        red: vec![
            RedJob {
                job: "crate (windows-latest)".into(),
                error: "error[E0599]: no method named `x`".into(),
            },
            RedJob {
                job: "e2e (webkit)".into(),
                error: "1 failed".into(),
            },
        ],
        not_tested: Vec::new(),
        created_ms: None,
        app_red: BTreeMap::new(),
    }
}

/// The branch changes no app.
fn no_app() -> Result<BTreeSet<String>, String> {
    Ok(BTreeSet::new())
}

fn no_acks() -> Result<BTreeMap<String, Ack>, String> {
    Ok(BTreeMap::new())
}

fn not_landed(_: &str, _: &str) -> Result<bool, String> {
    Ok(false)
}

fn judged(latest: Result<Option<Nightly>, Unread>, acks: &[(&str, &str)]) -> Hold {
    let acks: BTreeMap<String, Ack> = acks
        .iter()
        .map(|(j, b)| {
            (
                j.to_string(),
                Ack {
                    run: Some(10023),
                    ..Ack::branch(b)
                },
            )
        })
        .collect();
    judge(
        latest,
        &mut no_app,
        &mut |_| Ok(true),
        &mut || Ok(acks.clone()),
        &mut not_landed,
        &mut || Ok(None),
    )
}

/// User decision 359: a red nightly holds while a red job has no fix branch; each recorded branch releases its job, and with every job
/// claimed the hold is clear.
#[test]
fn a_red_nightly_holds_until_every_red_job_has_a_fix_branch() {
    match judged(Ok(Some(red(10023))), &[]) {
        Hold::Held { run, jobs, .. } => {
            assert_eq!(run, 10023);
            assert_eq!(jobs.len(), 2, "{jobs:?}");
        }
        other => panic!("{other:?}"),
    }
    match judged(Ok(Some(red(10023))), &[("crate (windows-latest)", "fix/x")]) {
        Hold::Held { jobs, .. } => assert_eq!(jobs.iter().map(|j| j.job.as_str()).collect::<Vec<_>>(), ["e2e (webkit)"]),
        other => panic!("{other:?}"),
    }
    match judged(
        Ok(Some(red(10023))),
        &[("crate (windows-latest)", "fix/x"), ("e2e (webkit)", "fix/y")],
    ) {
        Hold::Clear(seen) => assert!(seen.contains("fix/x") && seen.contains("fix/y"), "{seen}"),
        other => panic!("{other:?}"),
    }
}

/// A later green nightly is the newest one: clear, whatever was recorded for the red one.
#[test]
fn a_green_nightly_is_clear() {
    let green = Nightly {
        red: Vec::new(),
        ..red(10031)
    };
    assert!(matches!(
        judge(
            Ok(Some(green)),
            &mut no_app,
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(None)
        ),
        Hold::Clear(_)
    ));
}

/// ER-33: a nightly that cannot be read, none at all, one whose commit predates the rule, a commit the checkout lacks and unreadable
/// records are all not measured, never clear.
#[test]
fn what_cannot_be_read_is_not_measured() {
    let not = |h: Hold, phrase: &str| match h {
        Hold::NotMeasured(why) => assert!(why.contains(phrase), "{why}"),
        other => panic!("{phrase}: {other:?}"),
    };
    not(
        judge(
            Err(Unread::of("HTTP 500")),
            &mut no_app,
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(None),
        ),
        "HTTP 500",
    );
    not(
        judge(Ok(None), &mut no_app, &mut |_| Ok(true), &mut no_acks, &mut not_landed, &mut || {
            Ok(None)
        }),
        "no finished scheduled",
    );
    not(
        judge(
            Ok(Some(red(10023))),
            &mut no_app,
            &mut |_| Ok(false),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(None),
        ),
        "no nightly has run since the rule landed",
    );
    not(
        judge(
            Ok(Some(red(10023))),
            &mut no_app,
            &mut |_| Err("no commit".into()),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(None),
        ),
        "no commit",
    );
    not(
        judge(
            Ok(Some(red(10023))),
            &mut no_app,
            &mut |_| Ok(true),
            &mut || Err("not JSON".into()),
            &mut not_landed,
            &mut || Ok(None),
        ),
        "not JSON",
    );
    // Positive control: the rule's own commit, readable records, a red run: held.
    assert!(matches!(
        judge(
            Ok(Some(red(10023))),
            &mut no_app,
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(None)
        ),
        Hold::Held { .. }
    ));
}

#[test]
fn a_fix_is_recorded_by_job_for_a_red_job_only_and_read_for_every_later_run() {
    let dir = tempfile::tempdir().unwrap();
    let n = red(10023);
    assert!(read_acks(dir.path(), "nightly").unwrap().is_empty(), "no file: nothing recorded");
    let ack = |b: &str, c: &str| Ack {
        branch: Some(b.into()),
        commit: Some(c.into()),
        ..Ack::default()
    };
    record_ack(dir.path(), "nightly", &n, "crate (windows-latest)", &ack("fix/x", FIXED)).unwrap();
    record_ack(dir.path(), "nightly", &n, "e2e (webkit)", &ack("fix/y", OPEN)).unwrap();
    let got = read_acks(dir.path(), "nightly").unwrap();
    assert_eq!(got.get("crate (windows-latest)").and_then(|a| a.branch.as_deref()), Some("fix/x"));
    assert_eq!(got.get("e2e (webkit)").and_then(|a| a.branch.as_deref()), Some("fix/y"));
    let why = record_ack(dir.path(), "nightly", &n, "ui", &ack("fix/z", OPEN)).unwrap_err();
    assert!(why.contains("not a red job") && why.contains("crate (windows-latest)"), "{why}");
    // Keyed by job: a later red run of the same job is covered by the same record (no new id, no new record), and another source has
    // its own file.
    assert!(read_acks(dir.path(), "installers").unwrap().is_empty());
    assert!(ack_path(dir.path(), "nightly").ends_with("nightly-fix/by-job.json"));
    // A record without a commit is refused on reading: it cannot tell a fix that is on its way from one that was tried.
    std::fs::write(ack_path(dir.path(), "nightly"), r#"{"jobs":{"e2e (webkit)":{"branch":"fix/old"}}}"#).unwrap();
    assert!(read_acks(dir.path(), "nightly").unwrap_err().contains("names no commit"));
}

#[test]
fn the_fix_items_are_one_per_red_job_and_filed_once() {
    let n = red(10023);
    let text = "# Lessons\n\nSome paragraph.\n";
    let once = add_to_lessons(text, &n).expect("added");
    assert!(once.contains("scheduled nightly run 10023 (cc52afb2c)"), "{once}");
    assert!(
        once.contains("`crate (windows-latest)` (nightly run 10023): error[E0599]"),
        "{once}"
    );
    assert!(once.contains("`e2e (webkit)` (nightly run 10023): 1 failed"), "{once}");
    assert_eq!(add_to_lessons(&once, &n), None, "filed once");
    assert_eq!(
        add_to_lessons(text, &Nightly { red: Vec::new(), ..n }),
        None,
        "a green nightly files nothing"
    );
}

/// The rule's presence is read from the nightly's commit: a commit with the file has it, one without does not, an unknown one is an
/// error (fetch), never "no rule".
#[test]
fn the_rule_is_read_from_the_nightlys_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let out = crate::git_env::git()
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("a.txt"), "a").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "before"]);
    let before = git(&["rev-parse", "HEAD"]);
    let rule = root.join(RULE_FILE);
    std::fs::create_dir_all(rule.parent().unwrap()).unwrap();
    std::fs::write(&rule, "//").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "the rule"]);
    let after = git(&["rev-parse", "HEAD"]);
    assert_eq!(has_rule(root, &before), Ok(false));
    assert_eq!(has_rule(root, &after), Ok(true));
    assert!(has_rule(root, &"f".repeat(40)).unwrap_err().contains("git fetch origin"));
    // A tree that can't be read is no "without the rule": the reason would be a wrong one.
    let tree = git(&["rev-parse", &format!("{after}^{{tree}}")]);
    let file = root.join(".git/objects").join(&tree[..2]).join(&tree[2..]);
    std::fs::rename(&file, root.join("whole")).unwrap();
    std::fs::write(&file, "no object").unwrap();
    assert!(has_rule(root, &after).unwrap_err().contains("corrupt"));
}

const FIXED: &str = "1111111111111111111111111111111111111111";
const OPEN: &str = "2222222222222222222222222222222222222222";

/// The red nightly 10031 (a later run than the one a fix was recorded against) judged with fixes by commit; `tried` are the commits that
/// are in the tree the run tested.
fn with_commits(acks: &[(&str, Option<&str>, &str)], tried: &[&str]) -> Hold {
    let acks: BTreeMap<String, Ack> = acks
        .iter()
        .map(|(j, b, c)| {
            (
                j.to_string(),
                Ack {
                    branch: b.map(str::to_string),
                    commit: Some(c.to_string()),
                    run: Some(10031),
                    run_ms: None,
                },
            )
        })
        .collect();
    let tried: Vec<String> = tried.iter().map(|s| s.to_string()).collect();
    judge(
        Ok(Some(red(10031))),
        &mut no_app,
        &mut |_| Ok(true),
        &mut || Ok(acks.clone()),
        &mut |c, _| Ok(tried.iter().any(|t| t == c)),
        &mut || Ok(None),
    )
}

/// Decision 932 of 2026-12-23: a fix recorded for a job covers a LATER red run of that job (no record by run id: the run the fix was made for
/// is never the one that is newest when it lands), until its commit is in the tree the red run tested; then the job is red with the fix in,
/// the record is spent and the job holds again. Positive control: the same run with no record holds.
#[test]
fn a_fix_covers_the_job_in_a_later_red_run_until_it_is_in_the_tested_tree() {
    let both = [("crate (windows-latest)", Some("fix/x"), FIXED), ("e2e (webkit)", None, OPEN)];
    match with_commits(&both, &[]) {
        Hold::Clear(seen) => {
            assert!(seen.contains("crate (windows-latest) -> fix pending: fix/x"), "{seen}");
            assert!(seen.contains("e2e (webkit) -> fix pending: 2222222222"), "{seen}");
        }
        other => panic!("{other:?}"),
    }
    // One fix was in the tested tree and its job is still red: that job holds again, and says why; the other stays covered.
    match with_commits(&both, &[FIXED]) {
        Hold::Held { run, jobs, .. } => {
            assert_eq!(run, 10031);
            assert_eq!(jobs.len(), 1, "{jobs:?}");
            assert_eq!(jobs[0].job, "crate (windows-latest)");
            assert!(jobs[0].error.contains("is in the tree this run tested"), "{}", jobs[0].error);
        }
        other => panic!("{other:?}"),
    }
    // Positive control: no record, both hold.
    assert!(matches!(with_commits(&[], &[]), Hold::Held { jobs, .. } if jobs.len() == 2));
    // The generic judge is the same for another source.
    let red = [RedJob {
        job: "bundle (macos-latest)".into(),
        error: "x".into(),
    }];
    let acks: BTreeMap<String, Ack> = [(
        "bundle (macos-latest)".to_string(),
        Ack {
            branch: None,
            commit: Some(OPEN.into()),
            run: Some(5),
            run_ms: None,
        },
    )]
    .into();
    assert!(matches!(
        judge_red("installers", 5, SHA, None, &red, &acks, &mut |_, _| Ok(false)),
        Hold::Clear(seen) if seen.contains("installers run 5")
    ));
    assert!(matches!(
        judge_red("installers", 5, SHA, None, &red, &acks, &mut |_, _| Ok(true)),
        Hold::Held { .. }
    ));
    // A checkout that cannot say whether the fix is in the tree is not measured, never covered (ER-33).
    assert!(matches!(
        judge_red("installers", 5, SHA, None, &red, &acks, &mut |_, _| Err("no commit".into())),
        Hold::NotMeasured(why) if why.contains("no commit")
    ));
}

#[test]
fn a_recorded_commit_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let n = red(10023);
    let ack = Ack {
        branch: None,
        commit: Some(FIXED.into()),
        ..Ack::default()
    };
    record_ack(dir.path(), "nightly", &n, "crate (windows-latest)", &ack).unwrap();
    let back = read_acks(dir.path(), "nightly").unwrap()["crate (windows-latest)"].clone();
    assert_eq!(
        (back.commit, back.run),
        (ack.commit, Some(10023)),
        "the record keeps the run it was made against"
    )
}

/// A repository with `origin/main` at `landed` (the fix that merged; its branch was deleted), a pushed branch `origin/fix/open` at
/// `open` (not on main), and nothing else. Built once per machine (rule 102).
fn repo() -> (tempfile::TempDir, String, String) {
    let template = paddock_testkit::git_fixture::template("nightly-ack-landed", include_str!("tests.rs"), |build, _ready| {
        let git = |args: &[&str]| {
            let out = crate::git_env::git()
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(build)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&["commit", "-q", "--allow-empty", "-m", "the fix, merged"]);
        let landed = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", "refs/remotes/origin/main", &landed]);
        git(&["checkout", "-q", "-b", "side", "HEAD~1"]);
        git(&["commit", "-q", "--allow-empty", "-m", "an open fix"]);
        let open = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", "refs/remotes/origin/fix/open", &open]);
        git(&["checkout", "-q", "main"]);
        std::fs::write(build.join("landed.txt"), &landed).unwrap();
        std::fs::write(build.join("open.txt"), &open).unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&template, dir.path());
    let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap();
    let (landed, open) = (read("landed.txt"), read("open.txt"));
    (dir, landed, open)
}

/// The deleted-branch case (train bn, nightly 10301): a fix that landed has no `origin/<branch>` any more, and `--commit` records it;
/// a branch alone resolves to its pushed commit; neither, a missing branch and an unknown commit are refused with the next step.
#[test]
fn a_fix_that_landed_is_recorded_by_its_commit_after_its_branch_is_deleted() {
    let (dir, landed, open) = repo();
    let root = dir.path();
    // The branch is gone: by branch alone it is refused, and the message names --commit.
    let why = resolve_ack(root, Some("fix/nightly-reds-12-13"), None).unwrap_err();
    assert!(why.contains("--commit") && why.contains("no pushed copy"), "{why}");
    // By commit it is recorded, with the branch as the label.
    let ack = resolve_ack(root, Some("fix/nightly-reds-12-13"), Some(&landed)).unwrap();
    assert_eq!(
        (ack.branch.as_deref(), ack.commit.as_deref()),
        (Some("fix/nightly-reds-12-13"), Some(landed.as_str()))
    );
    assert_eq!(
        resolve_ack(root, None, Some(&landed[..12])).unwrap().commit.as_deref(),
        Some(landed.as_str()),
        "a short id is made whole"
    );
    assert!(in_tree(root, &landed, "origin/main").unwrap());
    // A pushed branch resolves to the commit it names now, and is not on main yet.
    let ack = resolve_ack(root, Some("fix/open"), None).unwrap();
    assert_eq!(ack.commit.as_deref(), Some(open.as_str()));
    assert!(!in_tree(root, &open, "origin/main").unwrap());
    // Refusals.
    assert!(resolve_ack(root, None, None).unwrap_err().contains("name the fix"));
    assert!(
        resolve_ack(root, None, Some(&"9".repeat(40)))
            .unwrap_err()
            .contains("not in this checkout")
    );
    assert!(
        in_tree(root, &"9".repeat(40), "origin/main").is_err(),
        "a commit the checkout lacks is an error, never 'not landed'"
    );
}

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
const SHA: &str = "cc52afb2c08a2c941ef24c95b392ebca52ca8a41";

fn listed(id: u64, workflow: &str, event: &str, created: &str) -> Value {
    json!({"id": id, "path": format!("{workflow}@refs/heads/main"), "event": event, "status": "completed", "conclusion": "success",
           "head_sha": SHA, "head_branch": "main", "created_at": created})
}

fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": conclusion, "status": "completed", "runner_id": 1,
           "started_at": "2026-12-27T12:31:00Z", "completed_at": "2026-12-27T12:41:00Z",
           "steps": [{"name": "Tests", "number": 1, "conclusion": conclusion, "status": "completed",
                      "started_at": "2026-12-27T12:31:00Z", "completed_at": "2026-12-27T12:41:00Z"}]})
}

/// The scope line a plan job logs for the jobs `ran` (names, each with its app when it is an app's leg) of a `workflow` run.
fn scope(workflow: &str, ran: &[(&str, Option<&str>)]) -> String {
    let apps: Vec<String> = ran
        .iter()
        .filter_map(|(_, app)| app.map(|a| format!("{a}@ubuntu-latest")))
        .collect();
    let expected: serde_json::Map<String, Value> = ran
        .iter()
        .map(|(name, app)| {
            let leg = app.map_or(json!({}), |a| json!({"app": a}));
            (name.to_string(), json!({"job": "x", "leg": leg, "projects": []}))
        })
        .collect();
    let jobs = if ran.iter().any(|(_, app)| app.is_none()) {
        vec!["crates"]
    } else {
        vec![]
    };
    let of = json!({"jobs": jobs, "engines": [], "apps": apps, "whole": true, "os_full": true, "smoke": [], "affected": []});
    let line = json!({"v": 3, "workflow": workflow, "rerun": false, "ran": of, "need": of, "need_whole": true, "expected": expected});
    format!("2026-12-27T12:32:00Z plan scope: {line}\n")
}

/// `weekly-apps.yml` as a commit holds it, calling ci.yml for `apps`.
fn weekly_yml(f: &mut Fake, apps: &[&str]) {
    let calls: String = apps
        .iter()
        .map(|a| format!("  {a}:\n    uses: ./.gitea/workflows/ci.yml\n    with:\n      app: {a}\n"))
        .collect();
    f.file(
        &format!("https://gitea.invalid/api/v1/repos/example/paddock/raw/.gitea/workflows/{WEEKLY_APPS}?ref={SHA}"),
        &format!("jobs:\n{calls}"),
    );
}

/// A caller row: no runner and no steps, green because the jobs it called are.
fn caller(id: u64, name: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": "success", "status": "completed", "runner_id": 0, "steps": [],
           "started_at": "2026-12-27T12:31:00Z", "completed_at": "2026-12-27T12:41:00Z"})
}

/// Serves `runs` as the scheduled runs on main (the list and each run) and `jobs` by run.
fn serve(runs: &[Value], jobs: &[(u64, Vec<Value>)]) -> Fake {
    let mut f = Fake::default();
    let list = json!({"total_count": runs.len(), "workflow_runs": runs});
    for query in ["branch=main", "event=schedule&branch=main"] {
        f.json(&format!("{API}/runs?{query}&limit=50&page=1"), list.clone());
    }
    for r in runs {
        f.json(&format!("{API}/runs/{}", r["id"]), r.clone());
    }
    for (run, list) in jobs {
        f.json(
            &format!("{API}/runs/{run}/jobs?limit=50&page=1"),
            json!({"jobs": list, "total_count": list.len()}),
        );
        for j in list {
            f.log(j["id"].as_u64().unwrap(), "2026-12-27T12:40:00Z ::error::boom\n");
        }
    }
    f
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "example/paddock", "t")
}

const SUNDAY: &str = "2026-12-27T12:30:08Z";

fn monday() -> f64 {
    crate::ci_runs::time::ts("2026-12-28T01:00:00Z").unwrap()
}

/// What a weekly run looks like when its gate gave way to a landing: only the gate job ran (debrief.yml's gate is its plan job: run 11299).
fn yielded(id: u64) -> Vec<Value> {
    vec![job(id, "gate (a landing in CI?)", "success"), job(id + 1, "Dyno", "skipped")]
}

/// ER-33: a run that ran no test job is not measured, by its id and as this week's run, for both weekly workflows; Gitea's own conclusion
/// of each is `success`. Positive control: the same runs with one test job are read.
#[test]
fn a_week_in_which_nothing_ran_is_not_measured_never_green() {
    let runs = [
        listed(20, WEEKLY_APPS, "schedule", SUNDAY),
        listed(10, "debrief.yml", "schedule", SUNDAY),
    ];
    let plan_only = vec![job(11, "plan", "success"), job(12, "rust tests", "skipped")];
    let mut f = serve(&runs, &[(20, yielded(21)), (10, plan_only)]);
    f.log(11, &scope("debrief.yml", &[]));
    for run in [20, 10] {
        let why = read(&mut client(&mut f), run).expect_err("nothing was tested");
        assert!(why.contains("ran no test job"), "{why}");
    }
    let week = latest_weekly(&mut client(&mut f), monday());
    assert_eq!(week.len(), 2);
    assert!(
        week.iter()
            .all(|(_, r)| r.as_ref().is_err_and(|why| why.contains("ran no test job"))),
        "{week:?}"
    );

    let dyno = vec![
        job(21, "gate (a landing in CI?)", "success"),
        job(22, "Dyno / plan (affected projects)", "success"),
        job(23, "Dyno / app dyno (macos-latest)", "failure"),
    ];
    let debrief = vec![job(11, "plan", "success"), job(12, "rust tests", "success")];
    let mut f = serve(&runs, &[(20, dyno), (10, debrief)]);
    weekly_yml(&mut f, &["dyno"]);
    f.log(22, &scope("ci.yml", &[("app dyno (macos-latest)", Some("dyno"))]));
    f.log(
        11,
        &scope("debrief.yml", &[("plan", None), ("rust tests", None), ("release", None)]),
    );
    let week = latest_weekly(&mut client(&mut f), monday());
    let (apps, debrief) = (week[0].1.as_ref().unwrap(), week[1].1.as_ref().unwrap());
    assert_eq!((week[0].0, apps.run, apps.red.len()), (WEEKLY_APPS, 20, 1));
    assert_eq!(apps.red[0].job, "Dyno / app dyno (macos-latest)");
    assert_eq!((week[1].0, debrief.run, debrief.red.len()), ("debrief.yml", 10, 0));
    assert_eq!(
        read(&mut client(&mut f), 20).as_ref(),
        Ok(apps),
        "by its id the same run reads the same"
    );
}

/// This week's run is the newest scheduled one: a week whose newest run gave way is not measured although last week's run was green, a
/// newest run older than a week is a schedule that did not start, and no run at all is named so.
#[test]
fn an_older_weekly_run_never_stands_in_for_this_week() {
    let green = |id: u64| {
        vec![
            job(id + 1, "Dyno / plan (affected projects)", "success"),
            job(id + 2, "Dyno / app dyno (macos-latest)", "success"),
        ]
    };
    let last_week = "2026-12-20T12:30:08Z";
    let runs = [
        listed(30, WEEKLY_APPS, "schedule", SUNDAY),
        listed(20, WEEKLY_APPS, "schedule", last_week),
    ];
    let mut f = serve(&runs, &[(30, yielded(31)), (20, green(20))]);
    let week = latest_weekly(&mut client(&mut f), monday());
    assert!(week[0].1.as_ref().is_err_and(|w| w.contains("run 30")), "{week:?}");
    assert!(
        week[1].1.as_ref().is_err_and(|w| w.contains("no scheduled run of debrief.yml")),
        "{week:?}"
    );
    let mut f = serve(&runs[1..], &[(20, green(20))]);
    let week = latest_weekly(&mut client(&mut f), monday());
    assert!(week[0].1.as_ref().is_err_and(|w| w.contains("not this week's")), "{week:?}");
    // The control: in its own week the same run reads green.
    weekly_yml(&mut f, &["dyno"]);
    f.log(21, &scope("ci.yml", &[("app dyno (macos-latest)", Some("dyno"))]));
    let that_monday = crate::ci_runs::time::ts("2026-12-21T01:00:00Z").unwrap();
    let week = latest_weekly(&mut client(&mut f), that_monday);
    assert!(
        week[0].1.as_ref().is_ok_and(|n| n.red.is_empty() && n.not_tested.is_empty()),
        "{week:?}"
    );
    // A server that does not answer is not measured for both.
    let week = latest_weekly(&mut client(&mut Fake::default()), monday());
    assert!(week.iter().all(|(_, r)| r.is_err()), "{week:?}");
}

/// A run of debrief.yml or weekly-apps.yml as the table below names it: what it found.
#[derive(Clone, Copy, PartialEq)]
enum Ran {
    Nothing,
    Green,
    Red,
    Going,
    NoRecord,
}

/// The daily run of Debrief ends at once on a day that isn't its own (roadmap 2043), so its newest run can say nothing of the week: the reader goes
/// back over runs that are known to have tested nothing, at most to the newest Sunday's run. `weekly-apps.yml` is read by its newest run alone.
#[test]
fn a_day_that_tested_nothing_never_hides_the_weeks_red_tests_and_an_older_week_never_speaks() {
    use Ran::{Going, Green, NoRecord, Nothing, Red};
    const DEBRIEF: &str = "debrief.yml";
    // 27 December 2026 was a Sunday. Each run: its day in December and what it found, newest first. The answer: the run that speaks and its number
    // of red jobs, or what the refusal names.
    type Row<'a> = (&'a str, &'a str, &'a [(u64, Ran)], &'a str, Result<(u64, usize), &'a str>);
    let table: &[Row] = &[
        (
            DEBRIEF,
            "Monday empty, Sunday red",
            &[(28, Nothing), (27, Red)],
            "2026-12-28T01:00:00Z",
            Ok((27, 1)),
        ),
        (
            DEBRIEF,
            "Wednesday green, Sunday red",
            &[(30, Green), (29, Nothing), (27, Red)],
            "2026-12-30T01:00:00Z",
            Ok((30, 0)),
        ),
        (
            DEBRIEF,
            "it stops at Sunday",
            &[(28, Nothing), (27, Nothing), (26, Red)],
            "2026-12-28T01:00:00Z",
            Err("run 27 "),
        ),
        (
            DEBRIEF,
            "Monday still runs",
            &[(28, Going), (27, Red)],
            "2026-12-28T01:00:00Z",
            Err("run 28 has not finished"),
        ),
        (
            DEBRIEF,
            "Monday has no record",
            &[(28, NoRecord), (27, Red)],
            "2026-12-28T01:00:00Z",
            Err("what run 28 "),
        ),
        (
            DEBRIEF,
            "Sunday eight days old",
            &[(28, Nothing), (20, Red)],
            "2026-12-28T01:00:00Z",
            Err("run 20 of 2026-12-20"),
        ),
        (
            DEBRIEF,
            "no Sunday at all",
            &[(29, Nothing), (28, Nothing)],
            "2026-12-29T01:00:00Z",
            Err("29, 28"),
        ),
        (
            WEEKLY_APPS,
            "its newest alone",
            &[(28, Nothing), (27, Red)],
            "2026-12-28T01:00:00Z",
            Err("run 28 "),
        ),
    ];
    for (workflow, what, runs, now, expected) in table {
        let mut listed_runs = Vec::new();
        let mut jobs = Vec::new();
        let mut logs = Vec::new();
        for (day, ran) in *runs {
            let mut r = listed(*day, workflow, "schedule", &format!("2026-12-{day}T00:03:00Z"));
            if *ran == Going {
                r["status"] = json!("in_progress");
                r["conclusion"] = json!("");
            }
            listed_runs.push(r);
            let (plan, tests) = (day * 10, day * 10 + 1);
            let outcome = match ran {
                Nothing | Going => "skipped",
                Green | NoRecord => "success",
                Red => "failure",
            };
            jobs.push((*day, vec![job(plan, "plan", "success"), job(tests, "rust tests", outcome)]));
            match ran {
                NoRecord => {}
                Nothing | Going => logs.push((plan, scope(workflow, &[]))),
                Green | Red => logs.push((plan, scope(workflow, &[("plan", None), ("rust tests", None)]))),
            }
        }
        let mut f = serve(&listed_runs, &jobs);
        for (id, text) in &logs {
            f.log(*id, text);
        }
        let week = latest_weekly(&mut client(&mut f), crate::ci_runs::time::ts(now).unwrap());
        let got = &week.iter().find(|(w, _)| w == workflow).unwrap().1;
        match expected {
            Ok(want) => assert_eq!(got.as_ref().map(|n| (n.run, n.red.len())), Ok(*want), "{what}"),
            Err(part) => assert!(got.as_ref().is_err_and(|why| why.contains(part)), "{what}: {got:?}"),
        }
    }
}

/// Decision 892 of 2026-12-22: a weekly run is read for its red jobs (their fix items) and is never a night. Of debrief.yml only a scheduled
/// run is one.
#[test]
fn the_weekly_runs_of_the_inactive_apps_file_fix_items_and_are_never_a_night() {
    let of = |workflow: &str, event: &str| RunInfo {
        path: format!("{workflow}@refs/heads/main"),
        event: event.into(),
        ..RunInfo::default()
    };
    assert!(is_a_night("nightly.yml") && files_fix_items(&of("nightly.yml", "schedule")));
    for weekly in WEEKLIES {
        assert!(
            !is_a_night(weekly),
            "no guard, hold or base search reads {weekly} as the newest night"
        );
        assert!(files_fix_items(&of(weekly, "schedule")), "{weekly}");
    }
    for (other, event) in [
        ("ci.yml", "push"),
        ("debrief.yml", "push"),
        ("debrief.yml", "workflow_dispatch"),
        ("dyno-release.yml", "schedule"),
        ("mutants.yml", "schedule"),
    ] {
        assert!(!files_fix_items(&of(other, event)), "{other} {event}");
    }
}

/// The hold's own reader: a red weekly run newer than the night is passed over, so it never holds a landing.
#[test]
fn a_newer_weekly_run_is_never_the_newest_nightly_of_the_hold() {
    let runs = [
        listed(20, WEEKLY_APPS, "schedule", SUNDAY),
        listed(15, "debrief.yml", "schedule", SUNDAY),
        listed(10, "nightly.yml", "schedule", "2026-12-26T21:30:00Z"),
    ];
    let jobs = [
        (20, vec![job(21, "Dyno / app dyno (macos-latest)", "failure")]),
        (15, vec![job(16, "rust tests", "failure")]),
        (
            10,
            vec![
                job(12, "plan (affected projects)", "success"),
                job(11, "crate (ubuntu-latest)", "success"),
            ],
        ),
    ];
    let mut f = serve(&runs, &jobs);
    f.log(12, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
    let n = latest(&mut client(&mut f)).unwrap().unwrap();
    assert_eq!((n.run, n.red.len()), (10, 0));
}

/// The job that makes a run's page never holds a landing, and it hides no job that does.
#[test]
fn the_night_reads_the_same_with_and_without_the_job_that_makes_its_page() {
    let night = |ended: &str, page: Option<&str>| {
        let runs = [listed(10, NIGHTLY, "schedule", "2026-12-26T21:30:00Z")];
        let jobs = [(
            10,
            vec![
                job(12, "plan (affected projects)", "success"),
                job(11, "crate (ubuntu-latest)", ended),
            ],
        )];
        let mut f = serve(&runs, &jobs);
        f.log(12, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
        if let Some(page) = page {
            f.page_job(&format!("{API}/runs/10"), page);
        }
        latest(&mut client(&mut f)).unwrap().unwrap()
    };
    for (ended, red) in [("success", 0), ("failure", 1)] {
        let without = night(ended, None);
        assert_eq!(without.red.len(), red);
        for page in ["failure", "success"] {
            assert_eq!(night(ended, Some(page)), without, "{ended}, the page's job {page}");
        }
    }
}

/// A weekly run's fix items say what they are: they hold no landing, and they are filed once.
#[test]
fn a_weekly_runs_fix_items_say_that_they_hold_no_landing() {
    let n = Nightly {
        workflow: WEEKLY_APPS.into(),
        ..red(20)
    };
    let once = add_to_lessons("# Lessons\n", &n).unwrap();
    assert!(
        once.contains("scheduled weekly run 20") && once.contains("holds no landing"),
        "{once}"
    );
    assert!(!once.contains("nightly"), "{once}");
    assert_eq!(add_to_lessons(&once, &n), None);
}

/// A week with caller rows and the jobs that run whatever the plan says (the `ui`, `gitleaks` and `quick` jobs of ci.yml), and no app leg:
/// Gitea shows it green and no app was tested. An app whose legs finished is read while the one without is named; with every app tested it is
/// green. The jobs are listed flat, as the server lists the ones a reusable workflow ran.
#[test]
fn a_week_is_read_app_by_app_and_caller_rows_and_always_run_jobs_test_none() {
    let runs = [listed(20, WEEKLY_APPS, "schedule", SUNDAY)];
    let always = |id: u64| {
        vec![
            job(id, "plan (affected projects)", "success"),
            job(id + 1, "ui (tokens, contrast)", "success"),
            job(id + 2, "gitleaks (secret scan)", "success"),
        ]
    };
    let week = |dyno: &[Value], scopes: [&str; 2]| {
        let jobs = [
            &[
                job(21, "gate (a landing in CI?)", "success"),
                caller(22, "Dyno"),
                caller(23, "Pitcrew"),
            ][..],
            &always(30),
            &always(40),
            dyno,
        ]
        .concat();
        let mut f = serve(&runs, &[(20, jobs)]);
        weekly_yml(&mut f, &["dyno", "pitcrew"]);
        f.log(30, scopes[0]);
        f.log(40, scopes[1]);
        read(&mut client(&mut f), 20)
    };
    let leg = |app: &str| {
        scope(
            "ci.yml",
            &[
                (&format!("app {app} (macos-latest)"), Some(app)),
                (&format!("app {app} (windows-latest)"), Some(app)),
            ],
        )
    };
    let none = scope("ci.yml", &[]);
    let green = |app: &str| {
        let id = if app == "dyno" { 50 } else { 60 };
        [
            job(id, &format!("app {app} (macos-latest)"), "success"),
            job(id + 1, &format!("app {app} (windows-latest)"), "success"),
        ]
    };
    // No plan selected anything, and plans that selected legs none of which is in the run.
    let why = week(&[], [&none, &none]).unwrap_err();
    assert!(why.contains("ran no test job"), "{why}");
    let why = week(&[], [&leg("dyno"), &leg("pitcrew")]).unwrap_err();
    assert!(
        why.contains("dyno: did not finish") && why.contains("pitcrew: did not finish"),
        "{why}"
    );
    // Dyno's legs finished, Pitcrew's plan selected none, or its record is unreadable: Dyno is read and Pitcrew is named.
    for other in [none.as_str(), "no scope here\n"] {
        let n = week(&green("dyno"), [&leg("dyno"), other]).unwrap();
        assert!(n.red.is_empty() && n.not_tested[0].starts_with("pitcrew: "), "{n:?}");
    }
    // One leg of an app that was skipped leaves the app not tested, a red leg is still filed.
    let half = [
        job(50, "app dyno (macos-latest)", "failure"),
        job(51, "app dyno (windows-latest)", "skipped"),
    ];
    let n = week(&[&half[..], &green("pitcrew")].concat(), [&leg("dyno"), &leg("pitcrew")]).unwrap();
    assert_eq!((n.red.len(), n.not_tested.len()), (1, 1), "{n:?}");
    assert!(n.not_tested[0].contains("app dyno (windows-latest)"), "{n:?}");
    // Positive control: every called app has its legs.
    let n = week(&[green("dyno"), green("pitcrew")].concat(), [&leg("dyno"), &leg("pitcrew")]).unwrap();
    assert!(n.red.is_empty() && n.not_tested.is_empty(), "{n:?}");
}

/// A run that is still going says nothing yet, whatever its jobs so far say. Positive control: the same run finished is read.
#[test]
fn a_run_that_has_not_finished_is_not_read() {
    for (status, conclusion) in [("in_progress", Value::Null), ("completed", json!("success"))] {
        let mut run = listed(20, NIGHTLY, "schedule", SUNDAY);
        run["status"] = json!(status);
        run["conclusion"] = conclusion;
        let jobs = vec![
            job(21, "plan (affected projects)", "success"),
            job(22, "crate (ubuntu-latest)", "success"),
        ];
        let mut f = serve(&[run], &[(20, jobs)]);
        f.log(21, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
        let got = read(&mut client(&mut f), 20);
        if status == "completed" {
            assert!(got.is_ok_and(|n| n.red.is_empty()));
        } else {
            assert!(got.is_err_and(|e| e.contains("has not finished")));
        }
    }
}

/// The night after a red one gave way to a landing (run 10165's shape: its gate, its audit and the installers' verdict ran, nothing else): it
/// is passed over, so the red night still holds; its own red audit speaks only when the night behind it is green. A night with no app planned
/// is read from its foundation legs, and one whose plan record cannot be read, or whose planned job never ran, is not measured, never passed over.
#[test]
fn a_night_that_gave_way_never_clears_the_red_night_before_it() {
    let runs = [
        listed(30, NIGHTLY, "schedule", "2026-12-26T21:30:00Z"),
        listed(20, NIGHTLY, "schedule", "2026-12-25T21:30:00Z"),
    ];
    let gave_way = |audit: &str| {
        vec![
            job(31, "gate (main changed since the last green nightly?)", "success"),
            job(32, "everything", "skipped"),
            job(33, "installers verdict (the nightly built them, or it fails)", "success"),
            job(34, "audit (advisories on main)", audit),
        ]
    };
    let night = |crates: &str| {
        vec![
            job(21, "plan (affected projects)", "success"),
            job(22, "crate (ubuntu-latest)", crates),
        ]
    };
    let foundation = scope("ci.yml", &[("crate (ubuntu-latest)", None)]);
    let ask = |audit: &str, crates: &str, log: &str| {
        let mut f = serve(&runs, &[(30, gave_way(audit)), (20, night(crates))]);
        f.log(21, log);
        latest(&mut client(&mut f)).map(|n| n.map(|n| (n.run, n.red.len())))
    };
    assert_eq!(
        ask("success", "failure", &foundation),
        Ok(Some((20, 1))),
        "the red night still speaks"
    );
    assert_eq!(ask("failure", "failure", &foundation), Ok(Some((20, 1))), "also behind a red audit");
    assert_eq!(
        ask("failure", "success", &foundation),
        Ok(Some((30, 1))),
        "a red audit over a green night speaks"
    );
    assert_eq!(
        ask("success", "success", &foundation),
        Ok(Some((20, 0))),
        "foundation legs alone make a green night"
    );
    assert!(ask("success", "success", "no scope here\n").is_err_and(|e| e.contains("run 20")));
    assert!(ask("success", "skipped", &foundation).is_err_and(|e| e.contains("crate (ubuntu-latest)")));
}

/// Decision 932 of 2026-12-23: a record covers its red run and the next night only, and rewriting the file never changes another job's
/// run (it wrote `run: null` over the others). Positive control: the same record two nights later holds again, and says why.
#[test]
fn a_record_covers_its_run_and_the_next_night_only_and_keeps_every_jobs_own_run() {
    let dir = tempfile::tempdir().unwrap();
    let at = |run: u64, ms: u64| Nightly {
        created_ms: Some(ms),
        app_red: BTreeMap::new(),
        ..red(run)
    };
    let ack = |c: &str| Ack {
        commit: Some(c.into()),
        ..Ack::default()
    };
    let night = 24 * 3600 * 1000_u64;
    record_ack(dir.path(), "nightly", &at(100, 1_000), "crate (windows-latest)", &ack(FIXED)).unwrap();
    record_ack(dir.path(), "nightly", &at(101, 1_000 + night), "e2e (webkit)", &ack(OPEN)).unwrap();
    let got = read_acks(dir.path(), "nightly").unwrap();
    assert_eq!(
        got["crate (windows-latest)"].run,
        Some(100),
        "the second record did not write run null over the first"
    );
    assert_eq!(got["e2e (webkit)"].run, Some(101));
    let judged_at = |run: u64, ms: u64| judge_red("nightly", run, SHA, Some(ms), &red(run).red, &got, &mut |_, _| Ok(false));
    let first_only = judge_red("nightly", 100, SHA, Some(1_000), &red(100).red[..1], &got, &mut |_, _| Ok(false));
    assert!(matches!(first_only, Hold::Clear(_)), "its own run");
    assert!(matches!(judged_at(101, 1_000 + night), Hold::Clear(_)), "the next night");
    match judged_at(102, 1_000 + 2 * night) {
        Hold::Held { jobs, .. } => {
            assert!(
                jobs.iter()
                    .any(|j| j.job == "crate (windows-latest)" && j.error.contains("record it again")),
                "{jobs:?}"
            );
        }
        other => panic!("two nights later the first record is spent: {other:?}"),
    }
}

/// Decision 932 of 2026-12-23: a night that cannot be judged has a way out for that run only: `nightly-ack --unmeasured` records why. A
/// record for another run does not help, a missing reason is refused, and a reader that cannot even list the runs names no run to record.
#[test]
fn a_night_that_cannot_be_judged_goes_on_a_recorded_reason_for_that_run_only() {
    let dir = tempfile::tempdir().unwrap();
    assert!(record_unmeasured(dir.path(), 11736, "  ").is_err(), "a reason is required");
    let broken = || {
        judge(
            Err(Unread {
                run: Some(11736),
                why: "its log cannot be read".into(),
            }),
            &mut no_app,
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            &mut || read_unmeasured(dir.path()),
        )
    };
    match broken() {
        Hold::NotMeasured(why) => assert!(why.contains("nightly-ack --unmeasured") && why.contains("--run 11736"), "{why}"),
        other => panic!("{other:?}"),
    }
    record_unmeasured(dir.path(), 11700, "an older night").unwrap();
    assert!(matches!(broken(), Hold::NotMeasured(_)), "a record for another run does not help");
    record_unmeasured(
        dir.path(),
        11736,
        "the log server is down; the audit job is known red and fixed in batch 1",
    )
    .unwrap();
    assert!(matches!(broken(), Hold::Clear(seen) if seen.contains("for that run only")));
    // The reader itself broken (the list of runs cannot be read): no run is known, so nothing can be accepted.
    let nothing = judge(
        Err(Unread::of("HTTP 500")),
        &mut no_app,
        &mut |_| Ok(true),
        &mut no_acks,
        &mut not_landed,
        &mut || read_unmeasured(dir.path()),
    );
    assert!(matches!(nothing, Hold::NotMeasured(why) if why.contains("no run is known")));
}

const NIGHT_AT: &str = "2026-12-26T21:30:00Z";

fn night_ms() -> u64 {
    crate::ci_runs::time::ts(NIGHT_AT).unwrap() as u64
}

fn hours(h: u64) -> u64 {
    h * 3_600_000
}

fn dyno_only() -> BTreeSet<String> {
    ["dyno".to_string()].into()
}

/// What `judge` says of what the hold's own reader found, with `accepted` the record of an unmeasured run.
fn hold_of(latest: Result<Option<Nightly>, Unread>, accepted: Option<(u64, &str)>) -> Hold {
    judge(latest, &mut no_app, &mut |_| Ok(true), &mut no_acks, &mut not_landed, &mut || {
        Ok(accepted.map(|(r, w)| (r, w.to_string())))
    })
}

/// The review's class (a test builds the good input by hand and skips the real reader): the night that cannot be judged comes out of the
/// fake server's reader with its run id, whatever cut it short, so `nightly-ack --unmeasured --run <id>` is a way out for each; a record for
/// another run is none. Positive control: with the plan record readable the same run is read.
#[test]
fn every_night_the_reader_cannot_judge_names_its_run_and_a_record_for_that_run_lets_the_landing_go() {
    let runs = [listed(30, NIGHTLY, "schedule", NIGHT_AT)];
    let now = night_ms() + hours(1);
    let crate_job = || {
        vec![
            job(31, "plan (affected projects)", "success"),
            job(32, "crate (ubuntu-latest)", "success"),
        ]
    };
    // 1. The server has no job list for the run.
    let mut f = serve(&runs, &[]);
    let no_jobs = latest_for_hold(&mut client(&mut f), &dyno_only(), now).unwrap_err();
    // 2. The plan log, which says what the night tested, cannot be read.
    let mut f = serve(&runs, &[(30, crate_job())]);
    let no_plan = latest_for_hold(&mut client(&mut f), &dyno_only(), now).unwrap_err();
    // (A cancelled night is no third shape: the reader answers it, see `every_conclusion_of_the_newest_night_has_an_answer_and_an_unknown_one_is_unread`.)
    for (shape, why) in [("no job list", &no_jobs), ("no plan log", &no_plan)] {
        assert_eq!(why.run, Some(30), "{shape}: the unread night names its run: {why:?}");
        let stops = hold_of(Err(why.clone()), None);
        assert!(
            matches!(&stops, Hold::NotMeasured(w) if w.contains("--unmeasured") && w.contains("--run 30")),
            "{shape}: {stops:?}"
        );
        let goes = hold_of(Err(why.clone()), Some((30, "audit cannot be read")));
        assert!(
            matches!(&goes, Hold::Clear(w) if w.contains("recorded reason for that run only")),
            "{shape}: {goes:?}"
        );
        let other = hold_of(Err(why.clone()), Some((29, "an older night")));
        assert!(matches!(other, Hold::NotMeasured(_)), "{shape}: a record for another run is none");
    }
    // Positive control: with the plan record readable, the same run is read.
    let mut f = serve(&runs, &[(30, crate_job())]);
    f.log(31, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
    let n = latest_for_hold(&mut client(&mut f), &dyno_only(), now).unwrap().unwrap();
    assert_eq!((n.run, n.red.len()), (30, 0));
}

/// The user's words were "only a red foundation job": a night red only in an app's job holds nothing and says so, never "is green"; a red
/// foundation job beside it holds and names only itself. The newest night older than 48 hours says nothing about main (not measured).
#[test]
fn only_a_red_foundation_job_holds_and_an_old_night_is_not_measured() {
    let runs = [listed(30, NIGHTLY, "schedule", NIGHT_AT)];
    let now = night_ms() + hours(1);
    let ask = |crate_state: &str, dyno_state: &str, at: u64| {
        let jobs = vec![
            job(31, "plan (affected projects)", "success"),
            job(32, "crate (ubuntu-latest)", crate_state),
            job(33, "app dyno (ubuntu-latest)", dyno_state),
        ];
        let mut f = serve(&runs, &[(30, jobs)]);
        f.log(
            31,
            &scope(
                "ci.yml",
                &[("crate (ubuntu-latest)", None), ("app dyno (ubuntu-latest)", Some("dyno"))],
            ),
        );
        latest_for_hold(&mut client(&mut f), &dyno_only(), at)
    };
    let app_only = ask("success", "failure", now).unwrap().unwrap();
    let dynos: Vec<&str> = app_only.app_red["dyno"].iter().map(|j| j.job.as_str()).collect();
    assert_eq!(
        (app_only.red.len(), app_only.app_red.len(), dynos),
        (0, 1, vec!["app dyno (ubuntu-latest)"])
    );
    let said = hold_of(Ok(Some(app_only)), None);
    assert!(
        matches!(&said, Hold::Clear(w) if w.contains("red only in app jobs") && w.contains("app dyno") && !w.contains("is green")),
        "{said:?}"
    );
    // Positive control: a red foundation job holds, and the app's job is not among the held.
    let both = ask("failure", "failure", now).unwrap().unwrap();
    let held = hold_of(Ok(Some(both)), None);
    assert!(
        matches!(&held, Hold::Held { jobs, .. } if jobs.len() == 1 && jobs[0].job == "crate (ubuntu-latest)"),
        "{held:?}"
    );
    // The age (52 h): 51 hours is read, 53 is not measured with its run. The age is judged after the red list, so an old night with an open
    // red foundation job still holds and `--unmeasured` cannot wave it through; one with no open red job is unread.
    assert!(ask("success", "success", night_ms() + hours(51)).unwrap().is_some());
    let old_red = ask("failure", "success", night_ms() + hours(53)).unwrap().unwrap();
    assert!(
        matches!(hold_of(Ok(Some(old_red)), Some((30, "waved"))), Hold::Held { .. }),
        "an old red night still holds"
    );
    let old = ask("success", "success", night_ms() + hours(53)).unwrap_err();
    assert_eq!(old.run, Some(30));
    assert!(old.why.contains("hours old"), "{old:?}");
    assert!(matches!(hold_of(Err(old), None), Hold::NotMeasured(w) if w.contains("--unmeasured")));
}

/// Plan 2160, test 1: whose red jobs hold which branch. The foundation's hold everybody, an app's only a branch that changes that app. The expected
/// answers are written by hand.
#[test]
fn an_apps_red_jobs_hold_only_the_branches_that_change_it() {
    const SHARED: &str = "crate (ubuntu-latest)";
    const DEBRIEF: &str = "app debrief (ubuntu-latest)";
    const DYNO: &str = "app dyno (ubuntu-latest)";
    let job = |name: &str| RedJob {
        job: name.into(),
        error: "boom".into(),
    };
    // The branch changes: no app, Debrief, Dyno, both.
    let changes: [&[&str]; 4] = [&[], &["debrief"], &["dyno"], &["debrief", "dyno"]];
    type Row<'a> = (&'a str, bool, &'a [(&'a str, &'a str)], [&'a [&'a str]; 4]);
    let rows: [Row; 5] = [
        ("nothing", false, &[], [&[], &[], &[], &[]]),
        ("foundation", true, &[], [&[SHARED], &[SHARED], &[SHARED], &[SHARED]]),
        ("Debrief", false, &[("debrief", DEBRIEF)], [&[], &[DEBRIEF], &[], &[DEBRIEF]]),
        ("Dyno", false, &[("dyno", DYNO)], [&[], &[], &[DYNO], &[DYNO]]),
        (
            "foundation and Debrief",
            true,
            &[("debrief", DEBRIEF)],
            [&[SHARED], &[SHARED, DEBRIEF], &[SHARED], &[SHARED, DEBRIEF]],
        ),
    ];
    for (what, shared, apps, expected) in rows {
        for (changed, holding) in changes.iter().zip(expected) {
            let night = Nightly {
                red: if shared { vec![job(SHARED)] } else { Vec::new() },
                app_red: apps.iter().map(|(app, name)| (app.to_string(), vec![job(name)])).collect(),
                ..red(30)
            };
            let hold = judge(
                Ok(Some(night)),
                &mut || Ok(changed.iter().map(ToString::to_string).collect()),
                &mut |_| Ok(true),
                &mut no_acks,
                &mut not_landed,
                &mut || Ok(None),
            );
            let said = format!("{what} is red, the branch changes {changed:?}: {hold:?}");
            match hold {
                Hold::Clear(why) => {
                    assert!(holding.is_empty(), "{said}");
                    for (app, name) in apps {
                        assert!(why.contains(name) && why.contains(app), "the line names what is red: {said}");
                    }
                }
                Hold::Held { jobs, .. } => {
                    assert_eq!(jobs.iter().map(|j| j.job.as_str()).collect::<Vec<_>>(), holding, "{said}");
                }
                Hold::NotMeasured(_) => panic!("{said}"),
            }
        }
    }
}

/// Plan 2160, test 2: to which apps a list of changed files belongs. Texts are left out in the same sense as in the push check.
#[test]
fn a_changed_file_belongs_to_its_app_unless_it_is_a_text() {
    let rows: [(&[&str], &[&str]); 11] = [
        (&[], &[]),
        (&["apps/debrief/app/crates/debrief-core/src/lib.rs"], &["debrief"]),
        (&["apps/debrief/AGENTS.md", "apps/dyno/AGENTS.md", "apps/dyno/README.md"], &[]),
        (&["apps/debrief/docs/adr/0001-logs.md", "apps/debrief/docs/list.toml"], &[]),
        (&["apps/debrief/app/crates/debrief-core/parsers/samples/logcat.txt"], &["debrief"]),
        (&["apps/debrief/CHANGELOG.md"], &["debrief"]),
        (&["apps/dyno/Cargo.lock"], &["dyno"]),
        (&["crates/paddock-proc/src/lib.rs", "docs/rules.md", "kit/Cargo.toml"], &[]),
        (&["apps/README.md"], &[]),
        // An app that moved away: its old files count, and the new place is an app too.
        (
            &["apps/spotter/src/main.rs", "apps/spotter-web/src/main.rs"],
            &["spotter", "spotter-web"],
        ),
        (
            &["crates/paddock-proc/src/lib.rs", "apps/dyno/src/a.rs", "apps/debrief/src/b.rs"],
            &["debrief", "dyno"],
        ),
    ];
    for (files, apps) in rows {
        let files: Vec<String> = files.iter().map(ToString::to_string).collect();
        assert_eq!(apps_of(&files).iter().map(String::as_str).collect::<Vec<_>>(), apps, "{files:?}");
    }
}

/// Plan 2160, test 4: a recorded fix lets the app's branch go, and holds it again when the night tested that fix and the job is still red.
#[test]
fn a_recorded_fix_frees_the_apps_branch_until_a_night_has_tested_it() {
    const DEBRIEF: &str = "app debrief (ubuntu-latest)";
    let night = || Nightly {
        red: Vec::new(),
        app_red: [(
            "debrief".to_string(),
            vec![RedJob {
                job: DEBRIEF.into(),
                error: "boom".into(),
            }],
        )]
        .into(),
        ..red(30)
    };
    let hold = |recorded: bool, tested: bool| {
        judge(
            Ok(Some(night())),
            &mut || Ok(["debrief".to_string()].into()),
            &mut |_| Ok(true),
            &mut || {
                let fix = Ack {
                    commit: Some("9".repeat(40)),
                    run: Some(30),
                    ..Ack::branch("fix/debrief")
                };
                Ok(recorded.then(|| (DEBRIEF.to_string(), fix)).into_iter().collect())
            },
            &mut |_, _| Ok(tested),
            &mut || Ok(None),
        )
    };
    assert!(matches!(hold(false, false), Hold::Held { .. }));
    assert!(matches!(hold(true, false), Hold::Clear(why) if why.contains("fix/debrief")));
    assert!(matches!(hold(true, true), Hold::Held { .. }), "the fix was tried and did not help");
}

/// Plan 2160, test 5: what the branch changes is asked only when an app is red. When it can't be read then, nobody knows whether it may land.
#[test]
fn what_the_branch_changes_is_asked_only_for_a_red_app_and_never_guessed() {
    let ask = |app_red: bool| {
        let mut asked = 0;
        let jobs = vec![RedJob {
            job: "app debrief (ubuntu-latest)".into(),
            error: "boom".into(),
        }];
        let night = Nightly {
            red: Vec::new(),
            app_red: app_red.then(|| ("debrief".to_string(), jobs)).into_iter().collect(),
            ..red(30)
        };
        let hold = judge(
            Ok(Some(night)),
            &mut || {
                asked += 1;
                Err("the commit is not in this checkout".into())
            },
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            // A reason for the night is none for a commit that is not here.
            &mut || Ok(Some((30, "its machine was off".into()))),
        );
        (hold, asked)
    };
    let (hold, asked) = ask(true);
    assert!(
        matches!(&hold, Hold::NotMeasured(why) if why.contains("the commit is not in this checkout")),
        "{hold:?}"
    );
    assert_eq!(asked, 1);
    let (hold, asked) = ask(false);
    assert!(matches!(hold, Hold::Clear(_)), "{hold:?}");
    assert_eq!(asked, 0, "nobody asks while no app is red");
}

/// A repository with the branches `debrief` and `foundation`, each with a change of its own, and `merged`: the second after it merged main, which
/// has changed Debrief meanwhile. And a night on main in which Debrief alone is red.
pub(crate) fn debrief_is_red() -> (tempfile::TempDir, Nightly) {
    let template = paddock_testkit::git_fixture::template("nightly-hold-changed-apps", include_str!("tests.rs"), |build, _ready| {
        let git = |args: &[&str]| {
            let out = crate::git_env::git()
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(build)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let change = |file: &str, text: &str, branch: &str| {
            let at = build.join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-qm", text]);
            git(&["branch", "-f", branch]);
        };
        git(&["init", "-q", "-b", "work"]);
        change(RULE_FILE, "the rule", "rule");
        change("apps/debrief/src/a.rs", "base", "base");
        change("crates/x/src/lib.rs", "foundation", "foundation");
        git(&["checkout", "-q", "--detach", "base"]);
        change("apps/debrief/src/b.rs", "debrief", "debrief");
        git(&["checkout", "-q", "--detach", "base"]);
        change("apps/debrief/src/a.rs", "main went on", "main");
        git(&["update-ref", "refs/remotes/origin/main", "main"]);
        git(&["checkout", "-q", "--detach", "foundation"]);
        git(&["merge", "-q", "--no-edit", "main"]);
        git(&["branch", "merged"]);
    });
    let dir = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&template, dir.path());
    let jobs = vec![RedJob {
        job: "app debrief (ubuntu-latest)".into(),
        error: "boom".into(),
    }];
    let night = Nightly {
        sha: crate::git::Git::new(dir.path()).object_id("main").unwrap().unwrap(),
        red: Vec::new(),
        app_red: [("debrief".to_string(), jobs)].into(),
        ..red(30)
    };
    (dir, night)
}

/// Plan 2160, test 6: main has gone on and changed Debrief since the branch left it. That is not the branch's change, before it merges main and
/// after it.
#[test]
fn what_main_changed_since_the_branch_left_it_is_not_the_branchs() {
    let (dir, _) = debrief_is_red();
    let changed = |head: &str| apps_changed(dir.path(), &Change { main: "main", head });
    assert_eq!(changed("foundation"), Ok(BTreeSet::new()));
    assert_eq!(changed("merged"), Ok(BTreeSet::new()));
    assert_eq!(changed("debrief"), Ok(["debrief".to_string()].into()));
    assert!(changed("gone").is_err(), "a commit that isn't there is not 'changes nothing'");
}

/// A job that was cancelled, for example because its machine went away, belongs to the same part as when it fails: an app's job to its app,
/// the foundation's to everybody. The words "(cancelled: not measured)" behind its name change nothing in that.
#[test]
fn a_cancelled_job_belongs_to_the_same_part_as_a_failed_one() {
    for caller in ["", "gates / "] {
        for state in ["failure", "cancelled"] {
            let (dyno, shared) = (
                format!("{caller}app dyno (ubuntu-latest)"),
                format!("{caller}crate (ubuntu-latest)"),
            );
            let jobs = vec![
                job(31, "plan (affected projects)", "success"),
                job(32, &shared, state),
                job(33, &dyno, state),
            ];
            let mut run = listed(30, NIGHTLY, "schedule", NIGHT_AT);
            run["conclusion"] = json!(state);
            let mut f = serve(&[run], &[(30, jobs)]);
            f.log(
                31,
                &scope(
                    "ci.yml",
                    &[("crate (ubuntu-latest)", None), ("app dyno (ubuntu-latest)", Some("dyno"))],
                ),
            );
            let n = latest_for_hold(&mut client(&mut f), &dyno_only(), night_ms() + hours(1))
                .unwrap()
                .unwrap();
            let holds: Vec<&str> = n.red.iter().map(|j| j.job.as_str()).collect();
            assert!(
                holds.len() == 1 && holds[0].starts_with(&shared),
                "{state}: these hold everybody: {holds:?}"
            );
            assert!(
                n.app_red["dyno"].len() == 1 && n.app_red["dyno"][0].job.starts_with(&dyno),
                "{state}: the app's: {:?}",
                n.app_red
            );
        }
    }
}

/// Where only cancelled jobs hold a branch there is nothing to repair: the night doesn't know, and a reason recorded for that run is the way out.
/// A cancelled job of an app says so only to the branches that change the app. A failed job beside it holds as ever.
#[test]
fn only_cancelled_jobs_are_not_known_and_a_reason_for_that_run_lets_the_landing_go() {
    let of = |job: &str| RedJob {
        job: job.into(),
        error: "cancelled: not measured".into(),
    };
    let (shared, dyno) = (
        "crate (ubuntu-latest) (cancelled: not measured)",
        "app dyno (cancelled: not measured)",
    );
    let night_30 = red(30);
    let hold = |red: &[&str], changed: &[&str], reason: Option<u64>| {
        let night = Nightly {
            red: red.iter().map(|j| of(j)).collect(),
            app_red: [("dyno".to_string(), vec![of(dyno)])].into(),
            ..night_30.clone()
        };
        judge(
            Ok(Some(night)),
            &mut || Ok(changed.iter().map(ToString::to_string).collect()),
            &mut |_| Ok(true),
            &mut no_acks,
            &mut not_landed,
            &mut || Ok(reason.map(|run| (run, "its machine was off".to_string()))),
        )
    };
    let not = |hold: Hold, job: &str| assert!(matches!(&hold, Hold::NotMeasured(why) if why.contains(job)), "{job}: {hold:?}");
    not(hold(&[shared], &[], None), shared);
    not(hold(&[], &["dyno"], None), dyno);
    not(hold(&[], &["dyno"], Some(29)), dyno);
    assert!(matches!(hold(&[], &["debrief"], None), Hold::Clear(_)));
    assert!(matches!(hold(&[], &["dyno"], Some(30)), Hold::Clear(_)));
    assert!(matches!(hold(&["crate (windows-latest)"], &["dyno"], Some(30)), Hold::Held { jobs, .. } if jobs.len() == 1));
}

/// The overview and the fix items read the night this way. They name a job that never ran, also when another one failed.
#[test]
fn a_red_night_names_the_job_that_never_ran() {
    let all = [
        ("crate (ubuntu-latest)", None),
        ("crate (macos-latest)", None),
        ("app dyno (ubuntu-latest)", Some("dyno")),
    ];
    let night = |mac: &str| {
        let jobs = vec![
            job(31, "plan (affected projects)", "success"),
            job(32, "crate (ubuntu-latest)", "success"),
            job(33, "crate (macos-latest)", mac),
            job(34, "app dyno (ubuntu-latest)", "failure"),
        ];
        let mut f = serve(&[listed(30, NIGHTLY, "schedule", NIGHT_AT)], &[(30, jobs)]);
        f.log(31, &scope("ci.yml", &all));
        let n = latest(&mut client(&mut f)).unwrap().unwrap();
        (n.red.len(), n.not_tested)
    };
    assert_eq!(
        night("skipped"),
        (1, vec!["crate (macos-latest) (never ran: not measured)".to_string()])
    );
    assert_eq!(night("success"), (1, Vec::new()));
}

/// Review RN1: each refusal names a next step that works, one after the other, until the branch may land. The night comes from the real reader, the
/// records go through the files that `nightly-ack` writes. The steps are written by hand: `fix <job>` records a fix, `reason` a reason for the run.
#[test]
fn every_mix_of_red_jobs_names_the_steps_that_let_the_branch_land() {
    const LINUX: &str = "crate (ubuntu-latest)";
    const MAC: &str = "crate (macos-latest)";
    const DEBRIEF: &str = "app debrief (ubuntu-latest)";
    const DEBRIEF_WIN: &str = "app debrief (windows-latest)";
    const DYNO: &str = "app dyno (ubuntu-latest)";
    const ALL: [(&str, Option<&str>); 5] = [
        (LINUX, None),
        (MAC, None),
        (DEBRIEF, Some("debrief")),
        (DEBRIEF_WIN, Some("debrief")),
        (DYNO, Some("dyno")),
    ];
    const FAILED: &str = "failure";
    const CANCELLED: &str = "cancelled";
    const SKIPPED: &str = "skipped";
    /// The run doesn't list it.
    const GONE: &str = "gone";
    struct Row {
        /// The jobs that didn't pass.
        night: &'static [(&'static str, &'static str)],
        /// The apps that the branch changes.
        changes: &'static [&'static str],
        /// What is there before: `fix <job>`, `tested <job>` (its fix is in the tree that the night tested), `reason`, `broken` (the file of the
        /// fixes can't be read), `no plan` (the night's plan can't).
        before: &'static [&'static str],
        steps: &'static [&'static str],
    }
    let row = |night, changes, before, steps| Row {
        night,
        changes,
        before,
        steps,
    };
    let rows = [
        row(&[], &["debrief"], &[], &[]),
        // The foundation's jobs hold everybody.
        row(&[(LINUX, FAILED)], &[], &[], &["fix crate (ubuntu-latest)"]),
        row(&[(LINUX, FAILED)], &[], &["fix crate (ubuntu-latest)"], &[]),
        row(
            &[(LINUX, FAILED)],
            &[],
            &["tested crate (ubuntu-latest)"],
            &["fix crate (ubuntu-latest)"],
        ),
        row(&[(LINUX, CANCELLED)], &[], &[], &["reason"]),
        row(&[(LINUX, CANCELLED)], &[], &["reason"], &[]),
        row(&[(LINUX, SKIPPED)], &[], &[], &["reason"]),
        row(
            &[(LINUX, FAILED), (MAC, FAILED)],
            &[],
            &["fix crate (ubuntu-latest)"],
            &["fix crate (macos-latest)"],
        ),
        row(
            &[(LINUX, FAILED), (MAC, CANCELLED)],
            &[],
            &[],
            &["fix crate (ubuntu-latest)", "reason"],
        ),
        row(
            &[(LINUX, FAILED), (MAC, CANCELLED)],
            &[],
            &["fix crate (ubuntu-latest)"],
            &["reason"],
        ),
        // A reason for the night is none for a job that failed.
        row(
            &[(LINUX, FAILED), (MAC, CANCELLED)],
            &[],
            &["reason"],
            &["fix crate (ubuntu-latest)"],
        ),
        row(
            &[(LINUX, FAILED), (MAC, CANCELLED)],
            &[],
            &["tested crate (ubuntu-latest)", "reason"],
            &["fix crate (ubuntu-latest)"],
        ),
        row(&[(LINUX, SKIPPED), (MAC, CANCELLED)], &[], &[], &["reason"]),
        // A job that never ran beside a failed one is not hidden by it, whosever the two are.
        row(
            &[(LINUX, FAILED), (MAC, SKIPPED)],
            &[],
            &[],
            &["fix crate (ubuntu-latest)", "reason"],
        ),
        row(&[(LINUX, FAILED), (MAC, GONE)], &[], &["fix crate (ubuntu-latest)"], &["reason"]),
        row(&[(DEBRIEF, FAILED), (LINUX, SKIPPED)], &["dyno"], &[], &["reason"]),
        row(
            &[(DEBRIEF, FAILED), (DYNO, SKIPPED)],
            &["debrief"],
            &[],
            &["fix app debrief (ubuntu-latest)"],
        ),
        row(&[(DEBRIEF, FAILED), (DYNO, SKIPPED)], &["dyno"], &[], &["reason"]),
        // One app.
        row(&[(DEBRIEF, FAILED), (DEBRIEF_WIN, CANCELLED)], &["dyno"], &[], &[]),
        row(
            &[(DEBRIEF, FAILED), (DEBRIEF_WIN, CANCELLED)],
            &["debrief"],
            &[],
            &["fix app debrief (ubuntu-latest)", "reason"],
        ),
        row(
            &[(DEBRIEF, FAILED), (DEBRIEF_WIN, CANCELLED)],
            &["debrief"],
            &["fix app debrief (ubuntu-latest)"],
            &["reason"],
        ),
        row(
            &[(DEBRIEF, FAILED), (DEBRIEF_WIN, CANCELLED)],
            &["debrief"],
            &["fix app debrief (ubuntu-latest)", "reason"],
            &[],
        ),
        row(&[(DEBRIEF, SKIPPED)], &[], &[], &["reason"]),
        row(&[(LINUX, FAILED), (DEBRIEF, CANCELLED)], &[], &[], &["fix crate (ubuntu-latest)"]),
        row(
            &[(LINUX, FAILED), (DEBRIEF, CANCELLED)],
            &["debrief"],
            &[],
            &["fix crate (ubuntu-latest)", "reason"],
        ),
        row(
            &[(LINUX, CANCELLED), (DEBRIEF, FAILED)],
            &["debrief"],
            &[],
            &["fix app debrief (ubuntu-latest)", "reason"],
        ),
        row(&[(LINUX, CANCELLED), (DEBRIEF, FAILED)], &["dyno"], &[], &["reason"]),
        // Two apps.
        row(
            &[(DEBRIEF, FAILED), (DYNO, CANCELLED)],
            &["debrief"],
            &[],
            &["fix app debrief (ubuntu-latest)"],
        ),
        row(&[(DEBRIEF, FAILED), (DYNO, CANCELLED)], &["dyno"], &[], &["reason"]),
        row(
            &[(DEBRIEF, FAILED), (DYNO, CANCELLED)],
            &["debrief", "dyno"],
            &[],
            &["fix app debrief (ubuntu-latest)", "reason"],
        ),
        row(
            &[(DEBRIEF, FAILED), (DYNO, FAILED)],
            &["debrief", "dyno"],
            &[],
            &["fix app debrief (ubuntu-latest)", "fix app dyno (ubuntu-latest)"],
        ),
        // What can't be read.
        row(&[(LINUX, FAILED)], &[], &["broken"], &["reason"]),
        row(&[(LINUX, FAILED), (MAC, CANCELLED)], &[], &["broken"], &["reason"]),
        row(&[], &[], &["no plan"], &["reason"]),
        row(&[(LINUX, CANCELLED)], &[], &["no plan"], &["reason"]),
        // Whose the job is, is not known then: it holds everybody.
        row(&[(DEBRIEF, FAILED)], &[], &["no plan"], &["fix app debrief (ubuntu-latest)"]),
    ];
    let (new, tested) = ("8".repeat(40), "9".repeat(40));
    let apps: BTreeSet<String> = ["debrief".to_string(), "dyno".to_string()].into();
    for Row {
        night,
        changes,
        before,
        steps,
    } in rows
    {
        let what = format!("{night:?}, the branch changes {changes:?}, there is {before:?}");
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let served = || {
            let states: BTreeMap<&str, &str> = night.iter().copied().collect();
            let mut jobs = vec![job(31, "plan (affected projects)", "success")];
            jobs.extend(
                (32..)
                    .zip(ALL)
                    .filter(|(_, (name, _))| states.get(name) != Some(&GONE))
                    .map(|(id, (name, _))| job(id, name, states.get(name).unwrap_or(&"success"))),
            );
            let mut f = serve(&[listed(30, NIGHTLY, "schedule", NIGHT_AT)], &[(30, jobs)]);
            if !before.contains(&"no plan") {
                f.log(31, &scope("ci.yml", &ALL));
            }
            f
        };
        let record = |step: &str| match step.split_once(' ') {
            None if step == "reason" => record_unmeasured(state, 30, "its machine was off"),
            Some((word @ ("fix" | "tested"), name)) => {
                let fix = Ack {
                    commit: Some(if word == "fix" { new.clone() } else { tested.clone() }),
                    ..Ack::branch("fix/it")
                };
                record_ack(state, "nightly", &read(&mut client(&mut served()), 30).unwrap(), name, &fix)
            }
            _ => Ok(()),
        };
        for step in before {
            record(step).unwrap();
        }
        if before.contains(&"broken") {
            let at = ack_path(state, "nightly");
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "not a record").unwrap();
        }
        let hold = || {
            judge(
                latest_for_hold(&mut client(&mut served()), &apps, night_ms() + hours(1)),
                &mut || Ok(changes.iter().map(ToString::to_string).collect()),
                &mut |_| Ok(true),
                &mut || read_acks(state, "nightly"),
                &mut |commit, _| Ok(commit == tested),
                &mut || read_unmeasured(state),
            )
        };
        let mut taken: Vec<String> = Vec::new();
        loop {
            let hold = hold();
            let line = hold.line();
            let next = match hold {
                Hold::Clear(_) => break,
                Hold::Held { jobs, .. } => {
                    assert!(line.contains("nightly-ack \"<job>\" --fix-branch"), "{what}: {line}");
                    jobs.iter().map(|j| format!("fix {}", j.job)).collect()
                }
                Hold::NotMeasured(_) => {
                    assert!(
                        line.contains("nightly-ack --unmeasured") && line.contains("--run 30"),
                        "{what}: {line}"
                    );
                    vec!["reason".to_string()]
                }
            };
            assert!(
                !next.iter().any(|step| taken.contains(step)),
                "{what}: a step that was taken is asked for again: {line}"
            );
            for step in &next {
                record(step).unwrap_or_else(|why| panic!("{what}: {step}: {why}"));
            }
            taken.extend(next);
        }
        assert_eq!(taken, steps, "{what}");
    }
}

/// A fix of a job that was cancelled would be written down and never read. So it is refused, with the step that helps.
#[test]
fn a_cancelled_job_takes_no_fix() {
    let dir = tempfile::tempdir().unwrap();
    let name = "crate (ubuntu-latest) (cancelled: not measured)";
    let mut night = red(30);
    night.red[0].job = name.into();
    let why = record_ack(dir.path(), "nightly", &night, name, &Ack::branch("fix/it")).unwrap_err();
    assert!(
        why.contains("did not fail") && why.contains("--unmeasured") && why.contains("--run 30"),
        "{why}"
    );
    assert_eq!(read_acks(dir.path(), "nightly"), Ok(BTreeMap::new()));
}

/// A night with a cancelled job and a hole that nobody names is not read, as before: the cancelled job doesn't hide the hole.
#[test]
fn a_cancelled_job_does_not_hide_a_job_that_never_ran() {
    let jobs = vec![
        job(31, "plan (affected projects)", "success"),
        job(33, "app dyno (ubuntu-latest)", "cancelled"),
    ];
    let mut f = serve(&[listed(30, NIGHTLY, "schedule", NIGHT_AT)], &[(30, jobs)]);
    let planned = [("crate (ubuntu-latest)", None), ("app dyno (ubuntu-latest)", Some("dyno"))];
    f.log(31, &scope("ci.yml", &planned));
    let read = latest_for_hold(&mut client(&mut f), &dyno_only(), night_ms() + hours(1));
    let why = read.unwrap_err().why;
    assert!(why.contains("crate (ubuntu-latest)"), "{why}");
}

/// Decision 932 replay of the two reds the 13 newest landings met, as the hold reads them now (the log lines: `landing hold red-nightly
/// (report-only ...) would hold`). Run 11599 had `audit` (parse5, a foundation job) and four apps' jobs red: only the audit holds, and the
/// apps are their fix items. Run 11736 had `audit` (maxminddb): it holds until `nightly-ack` records the fix commit, then it goes. The
/// landings of 22 December were right to go while the old hold only warned; with the hold on, the first of them would have needed the
/// parse5 fix recorded first, which is the stop-the-line rule (ER-63) and not a finding.
#[test]
fn the_two_red_nights_of_the_13_landings_hold_on_their_foundation_audit_only() {
    let at = |night: &str, jobs: Vec<Value>, scope_jobs: &[(&str, Option<&str>)]| {
        let runs = [listed(11599, NIGHTLY, "schedule", night)];
        let mut f = serve(&runs, &[(11599, jobs)]);
        f.log(31, &scope("ci.yml", scope_jobs));
        let apps: BTreeSet<String> = ["dyno", "pitcrew", "pitwall", "spotter"].map(String::from).into();
        latest_for_hold(
            &mut client(&mut f),
            &apps,
            crate::ci_runs::time::ts(night).unwrap() as u64 + hours(1),
        )
        .unwrap()
        .unwrap()
    };
    let audit = job(40, "audit (advisories on main)", "failure");
    let legs = [
        ("crate (ubuntu-latest)", None),
        ("app dyno (ubuntu-latest)", Some("dyno")),
        ("app pitcrew (ubuntu-latest)", Some("pitcrew")),
        ("app pitwall (ubuntu-latest)", Some("pitwall")),
        ("app spotter (ubuntu-latest)", Some("spotter")),
    ];
    let mut jobs = vec![
        job(31, "plan (affected projects)", "success"),
        job(32, "crate (ubuntu-latest)", "success"),
        audit.clone(),
    ];
    for (i, (name, _)) in legs.iter().enumerate().skip(1) {
        jobs.push(job(50 + i as u64, name, "failure"));
    }
    let n = at(NIGHT_AT, jobs, &legs);
    assert_eq!(
        n.red.iter().map(|j| j.job.as_str()).collect::<Vec<_>>(),
        ["audit (advisories on main)"],
        "{n:?}"
    );
    assert_eq!(n.app_red.len(), 4, "{n:?}");
    assert!(matches!(hold_of(Ok(Some(n.clone())), None), Hold::Held { jobs, .. } if jobs.len() == 1));
    // Run 11736's shape: the audit alone.
    let only = at(
        "2026-12-23T21:30:00Z",
        vec![
            job(31, "plan (affected projects)", "success"),
            job(32, "crate (ubuntu-latest)", "success"),
            audit,
        ],
        &legs[..1],
    );
    assert_eq!(only.red.len(), 1);
    assert!(only.app_red.is_empty());
}

/// Run 8331 of 20 November (cancelled, three red jobs) was dropped before the reader saw it and the green night behind it (8284) cleared the
/// landing. Now the newest started night is the one that speaks, whatever its conclusion; a cancelled night with no red job is unread.
#[test]
fn a_cancelled_night_with_red_jobs_over_a_green_one_holds_and_is_not_passed_over() {
    let mut cancelled = listed(8331, NIGHTLY, "schedule", "2026-11-20T21:30:00Z");
    cancelled["conclusion"] = json!("cancelled");
    let green = listed(8284, NIGHTLY, "schedule", "2026-11-19T21:30:00Z");
    let jobs = [
        (
            8331,
            vec![
                job(41, "plan (affected projects)", "success"),
                job(42, "crate (ubuntu-latest)", "failure"),
                job(43, "crate (windows-latest)", "failure"),
                job(44, "audit (advisories on main)", "failure"),
            ],
        ),
        (
            8284,
            vec![
                job(31, "plan (affected projects)", "success"),
                job(32, "crate (ubuntu-latest)", "success"),
            ],
        ),
    ];
    let mut f = serve(&[cancelled, green], &jobs);
    f.log(
        41,
        &scope("ci.yml", &[("crate (ubuntu-latest)", None), ("crate (windows-latest)", None)]),
    );
    f.log(31, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
    let now = crate::ci_runs::time::ts("2026-11-20T23:00:00Z").unwrap() as u64;
    let n = latest_for_hold(&mut client(&mut f), &dyno_only(), now).unwrap().unwrap();
    assert_eq!((n.run, n.red.len()), (8331, 3), "{n:?}");
    assert!(matches!(hold_of(Ok(Some(n)), None), Hold::Held { run: 8331, .. }));
}

/// Every conclusion the server knows, and one it does not, for the newest night: each gets an answer (judged, red, passed over by name or
/// unread with its run), so a new conclusion cannot slip through as "nothing". The night behind is green: a wrong answer would show as that
/// green night clearing the landing.
#[test]
fn every_conclusion_of_the_newest_night_has_an_answer_and_an_unknown_one_is_unread() {
    use crate::ci_runs::dispatch_guards::{KNOWN_CONCLUSIONS, newest_night};
    let behind = || {
        vec![
            job(31, "plan (affected projects)", "success"),
            job(32, "crate (ubuntu-latest)", "success"),
        ]
    };
    for conclusion in KNOWN_CONCLUSIONS.into_iter().chain(["a conclusion nobody knows"]) {
        for red_job in [false, true] {
            let mut newest = listed(30, NIGHTLY, "schedule", NIGHT_AT);
            newest["conclusion"] = json!(conclusion);
            let green = listed(20, NIGHTLY, "schedule", "2026-12-25T21:30:00Z");
            let crate_state = if red_job { "failure" } else { "success" };
            let newest_jobs = vec![
                job(21, "plan (affected projects)", "success"),
                job(22, "crate (ubuntu-latest)", crate_state),
            ];
            let mut f = serve(&[newest, green], &[(30, newest_jobs), (20, behind())]);
            f.log(21, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
            f.log(31, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
            let got = newest_night(&mut client(&mut f), true);
            let what = format!("{conclusion:?} red={red_job}: {got:?}");
            match (conclusion, red_job) {
                ("skipped", false) => assert_eq!(got.unwrap().map(|(r, _)| r.id), Some(20), "passed over by name: {what}"),
                ("skipped", true) => assert_eq!(got.unwrap().map(|(r, _)| r.id), Some(20), "{what}"),
                ("a conclusion nobody knows", _) => assert_eq!(got.unwrap_err().run, Some(30), "{what}"),
                (_, true) => assert_eq!(got.unwrap().map(|(r, _)| r.id), Some(30), "{what}"),
                ("cancelled", false) => assert_eq!(
                    got.unwrap_err().run,
                    Some(30),
                    "cancelled with every listed job green is unread: {what}"
                ),
                (_, false) => assert_eq!(got.unwrap().map(|(r, _)| r.id), Some(30), "{what}"),
            }
        }
    }
    // A night still running with a red job holds now; one with nothing red yet lets the night before speak.
    for (red_job, want) in [(true, 30), (false, 20)] {
        let mut running = listed(30, NIGHTLY, "schedule", NIGHT_AT);
        running["status"] = json!("in_progress");
        running["conclusion"] = Value::Null;
        let green = listed(20, NIGHTLY, "schedule", "2026-12-25T21:30:00Z");
        let state = if red_job { "failure" } else { "success" };
        let mut f = serve(
            &[running, green],
            &[(30, vec![job(21, "crate (ubuntu-latest)", state)]), (20, behind())],
        );
        f.log(31, &scope("ci.yml", &[("crate (ubuntu-latest)", None)]));
        let got = newest_night(&mut client(&mut f), true).unwrap().map(|(r, _)| r.id);
        assert_eq!(got, Some(want), "running, red={red_job}");
    }
}
