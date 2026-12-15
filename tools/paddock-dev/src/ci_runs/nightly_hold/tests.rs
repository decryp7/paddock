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

fn no_acks(_: u64) -> Result<BTreeMap<String, String>, String> {
    Ok(BTreeMap::new())
}

fn judged(latest: Result<Option<Nightly>, String>, acks: &[(&str, &str)]) -> Hold {
    let acks: BTreeMap<String, String> = acks.iter().map(|(j, b)| (j.to_string(), b.to_string())).collect();
    judge(latest, &mut |_| Ok(true), &mut |_| Ok(acks.clone()))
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
    assert!(matches!(judge(Ok(Some(green)), &mut |_| Ok(true), &mut no_acks), Hold::Clear(_)));
}

/// ER-33: a nightly that cannot be read, none at all, one whose commit predates the rule, a commit the checkout lacks and unreadable
/// records are all not measured, never clear.
#[test]
fn what_cannot_be_read_is_not_measured() {
    let not = |h: Hold, phrase: &str| match h {
        Hold::NotMeasured(why) => assert!(why.contains(phrase), "{why}"),
        other => panic!("{phrase}: {other:?}"),
    };
    not(judge(Err("HTTP 500".into()), &mut |_| Ok(true), &mut no_acks), "HTTP 500");
    not(judge(Ok(None), &mut |_| Ok(true), &mut no_acks), "no finished scheduled");
    not(
        judge(Ok(Some(red(10023))), &mut |_| Ok(false), &mut no_acks),
        "no nightly has run since the rule landed",
    );
    not(
        judge(Ok(Some(red(10023))), &mut |_| Err("no commit".into()), &mut no_acks),
        "no commit",
    );
    not(
        judge(Ok(Some(red(10023))), &mut |_| Ok(true), &mut |_| Err("not JSON".into())),
        "not JSON",
    );
    // Positive control: the rule's own commit, readable records, a red run: held.
    assert!(matches!(
        judge(Ok(Some(red(10023))), &mut |_| Ok(true), &mut no_acks),
        Hold::Held { .. }
    ));
}

#[test]
fn a_fix_branch_is_recorded_per_run_and_only_for_a_red_job() {
    let dir = tempfile::tempdir().unwrap();
    let n = red(10023);
    assert!(read_acks(dir.path(), 10023).unwrap().is_empty(), "no file: nothing recorded");
    record_ack(dir.path(), &n, "crate (windows-latest)", "fix/x").unwrap();
    record_ack(dir.path(), &n, "e2e (webkit)", "fix/y").unwrap();
    let got = read_acks(dir.path(), 10023).unwrap();
    assert_eq!(got.get("crate (windows-latest)").map(String::as_str), Some("fix/x"));
    assert_eq!(got.get("e2e (webkit)").map(String::as_str), Some("fix/y"));
    let why = record_ack(dir.path(), &n, "ui", "fix/z").unwrap_err();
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
