// ci-runs-reader: tests of the nightly hold: scripted run records (status, conclusion) to pick the monitor run that follows a night, no verdict of any run
use super::*;

fn red(run: u64) -> Nightly {
    Nightly {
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
    }
}

fn no_acks(_: u64) -> Result<BTreeMap<String, Ack>, String> {
    Ok(BTreeMap::new())
}

fn not_landed(_: &str) -> Result<bool, String> {
    Ok(false)
}

fn judged(latest: Result<Option<Nightly>, String>, acks: &[(&str, &str)]) -> Hold {
    let acks: BTreeMap<String, Ack> = acks.iter().map(|(j, b)| (j.to_string(), Ack::branch(b))).collect();
    judge(latest, &mut |_| Ok(true), &mut |_| Ok(acks.clone()), &mut not_landed)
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
        judge(Ok(Some(green)), &mut |_| Ok(true), &mut no_acks, &mut not_landed),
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
        judge(Err("HTTP 500".into()), &mut |_| Ok(true), &mut no_acks, &mut not_landed),
        "HTTP 500",
    );
    not(
        judge(Ok(None), &mut |_| Ok(true), &mut no_acks, &mut not_landed),
        "no finished scheduled",
    );
    not(
        judge(Ok(Some(red(10023))), &mut |_| Ok(false), &mut no_acks, &mut not_landed),
        "no nightly has run since the rule landed",
    );
    not(
        judge(
            Ok(Some(red(10023))),
            &mut |_| Err("no commit".into()),
            &mut no_acks,
            &mut not_landed,
        ),
        "no commit",
    );
    not(
        judge(
            Ok(Some(red(10023))),
            &mut |_| Ok(true),
            &mut |_| Err("not JSON".into()),
            &mut not_landed,
        ),
        "not JSON",
    );
    // Positive control: the rule's own commit, readable records, a red run: held.
    assert!(matches!(
        judge(Ok(Some(red(10023))), &mut |_| Ok(true), &mut no_acks, &mut not_landed),
        Hold::Held { .. }
    ));
}

#[test]
fn a_fix_branch_is_recorded_per_run_and_only_for_a_red_job() {
    let dir = tempfile::tempdir().unwrap();
    let n = red(10023);
    assert!(read_acks(dir.path(), 10023).unwrap().is_empty(), "no file: nothing recorded");
    record_ack(dir.path(), &n, "crate (windows-latest)", &Ack::branch("fix/x")).unwrap();
    record_ack(dir.path(), &n, "e2e (webkit)", &Ack::branch("fix/y")).unwrap();
    let got = read_acks(dir.path(), 10023).unwrap();
    assert_eq!(got.get("crate (windows-latest)").and_then(|a| a.branch.as_deref()), Some("fix/x"));
    assert_eq!(got.get("e2e (webkit)").and_then(|a| a.branch.as_deref()), Some("fix/y"));
    let why = record_ack(dir.path(), &n, "ui", &Ack::branch("fix/z")).unwrap_err();
    assert!(why.contains("not a red job") && why.contains("crate (windows-latest)"), "{why}");
    // Another run's record is its own file.
    assert!(read_acks(dir.path(), 10031).unwrap().is_empty());
    // A record that says another run is refused, never read as this run's.
    std::fs::copy(ack_path(dir.path(), 10023), ack_path(dir.path(), 10031)).unwrap();
    assert!(read_acks(dir.path(), 10031).unwrap_err().contains("another run"));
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
}

const FIXED: &str = "1111111111111111111111111111111111111111";
const OPEN: &str = "2222222222222222222222222222222222222222";

fn with_commits(acks: &[(&str, Option<&str>, &str)], landed: &[&str]) -> Hold {
    let acks: BTreeMap<String, Ack> = acks
        .iter()
        .map(|(j, b, c)| {
            (
                j.to_string(),
                Ack {
                    branch: b.map(str::to_string),
                    commit: Some(c.to_string()),
                },
            )
        })
        .collect();
    let landed: Vec<String> = landed.iter().map(|s| s.to_string()).collect();
    judge(Ok(Some(red(10023))), &mut |_| Ok(true), &mut |_| Ok(acks.clone()), &mut |c| {
        Ok(landed.iter().any(|l| l == c))
    })
}

/// User decision 359, amended: a recorded fix whose commit is on main counts the job fixed; one that is not yet there is "fix pending:
/// <branch>" and still lifts the hold, as a fix branch did before. A fix whose branch is gone (it landed) is recorded by its commit alone.
#[test]
fn a_fix_that_landed_is_fixed_and_one_not_yet_on_main_is_pending() {
    let both = [("crate (windows-latest)", Some("fix/x"), FIXED), ("e2e (webkit)", None, OPEN)];
    match with_commits(&both, &[FIXED]) {
        Hold::Clear(seen) => {
            assert!(seen.contains("crate (windows-latest) -> fixed"), "{seen}");
            assert!(seen.contains("e2e (webkit) -> fix pending: 2222222222"), "{seen}");
        }
        other => panic!("{other:?}"),
    }
    // A branch fix that has not landed: pending, named by the branch.
    match with_commits(
        &[
            ("crate (windows-latest)", Some("fix/x"), OPEN),
            ("e2e (webkit)", Some("fix/y"), OPEN),
        ],
        &[],
    ) {
        Hold::Clear(seen) => assert!(seen.contains("fix pending: fix/x") && seen.contains("fix pending: fix/y"), "{seen}"),
        other => panic!("{other:?}"),
    }
    // A checkout that cannot say whether the commit is on main (not fetched) is pending with the reason, never fixed (ER-33).
    let acks: BTreeMap<String, Ack> = red(10023)
        .red
        .iter()
        .map(|j| {
            (
                j.job.clone(),
                Ack {
                    branch: Some("fix/x".into()),
                    commit: Some(FIXED.into()),
                },
            )
        })
        .collect();
    match judge(Ok(Some(red(10023))), &mut |_| Ok(true), &mut |_| Ok(acks.clone()), &mut |_| {
        Err("no origin/main".into())
    }) {
        Hold::Clear(seen) => assert!(
            seen.contains("fix pending: fix/x") && seen.contains("no origin/main") && !seen.contains("-> fixed"),
            "{seen}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_recorded_commit_is_read_back_and_an_old_branch_only_record_still_reads() {
    let dir = tempfile::tempdir().unwrap();
    let n = red(10023);
    let ack = Ack {
        branch: None,
        commit: Some(FIXED.into()),
    };
    record_ack(dir.path(), &n, "crate (windows-latest)", &ack).unwrap();
    assert_eq!(read_acks(dir.path(), 10023).unwrap()["crate (windows-latest)"], ack);
    // A record made before commits were kept: a bare branch name.
    let p = ack_path(dir.path(), 10031);
    std::fs::write(&p, r#"{"run":10031,"jobs":{"e2e (webkit)":"fix/old"}}"#).unwrap();
    assert_eq!(read_acks(dir.path(), 10031).unwrap()["e2e (webkit)"], Ack::branch("fix/old"));
    std::fs::write(&p, r#"{"run":10031,"jobs":{"e2e (webkit)":{}}}"#).unwrap();
    assert!(read_acks(dir.path(), 10031).unwrap_err().contains("neither a branch nor a commit"));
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
    assert!(landed_on_main(root, &landed).unwrap());
    // A pushed branch resolves to the commit it names now, and is not on main yet.
    let ack = resolve_ack(root, Some("fix/open"), None).unwrap();
    assert_eq!(ack.commit.as_deref(), Some(open.as_str()));
    assert!(!landed_on_main(root, &open).unwrap());
    // Refusals.
    assert!(resolve_ack(root, None, None).unwrap_err().contains("name the fix"));
    assert!(
        resolve_ack(root, None, Some(&"9".repeat(40)))
            .unwrap_err()
            .contains("not in this checkout")
    );
    assert!(
        landed_on_main(root, &"9".repeat(40)).is_err(),
        "a commit the checkout lacks is an error, never 'not landed'"
    );
}

fn info(id: u64, path: &str, status: &str, conclusion: &str) -> crate::ci_runs::client::RunInfo {
    crate::ci_runs::client::RunInfo::from_json(&serde_json::json!({
        "id": id, "path": path, "status": status, "conclusion": conclusion, "event": "schedule", "head_sha": "abc"
    }))
}

/// User decision 427: the escape monitor is a workflow of its own, and its red job is read as one more red job of the nightly it follows:
/// the newest finished monitor run above the nightly's id, never one before it, one still going or one that measured nothing.
#[test]
fn the_monitor_run_that_follows_a_nightly_is_found_and_no_other() {
    let m = "escape-monitor.yml@refs/heads/main";
    let runs = vec![
        info(130, m, "in_progress", ""),
        info(125, m, "completed", "skipped"),
        info(120, "nightly.yml@refs/heads/main", "completed", "failure"),
        info(115, m, "completed", "failure"),
        info(110, m, "completed", "success"),
    ];
    // The newest monitor run with a verdict above night 100 is 115: 130 is still going and 125 measured nothing (skipped).
    assert_eq!(monitor_run_after(&runs, 100).map(|r| r.id), Some(115));
    // Night 116: 115 is before it, so no monitor run has judged it yet.
    assert_eq!(monitor_run_after(&runs, 116).map(|r| r.id), None);
    // Positive control: a finished verdict above the night appears once it exists.
    let mut later = runs.clone();
    later.insert(0, info(140, m, "completed", "success"));
    assert_eq!(monitor_run_after(&later, 116).map(|r| r.id), Some(140));
    // Another workflow's runs never count.
    assert_eq!(
        monitor_run_after(&[info(200, "ci.yml@refs/heads/main", "completed", "failure")], 100).map(|r| r.id),
        None
    );
}
