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
/// error (fetch), never "no rule". The repository (two commits, the second adds the rule file) is built once per machine and recipe
/// (`paddock_testkit::git_fixture::template`, rule 102) and copied; the two commit ids are kept in a file of the template, so the test
/// starts no git of its own.
#[test]
fn the_rule_is_read_from_the_nightlys_commit() {
    let template = paddock_testkit::git_fixture::template("nightly-hold-rule", include_str!("tests.rs"), |build, _ready| {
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
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        paddock_testkit::git_fixture::lf_only(build);
        std::fs::write(build.join("a.txt"), "a").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "before"]);
        let before = git(&["rev-parse", "HEAD"]);
        let rule = build.join(RULE_FILE);
        std::fs::create_dir_all(rule.parent().unwrap()).unwrap();
        std::fs::write(&rule, "//").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "the rule"]);
        let after = git(&["rev-parse", "HEAD"]);
        std::fs::write(build.join("commits.txt"), format!("{before}\n{after}\n")).unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    paddock_testkit::git_fixture::copy_tree(&template, root);
    let commits = std::fs::read_to_string(root.join("commits.txt")).unwrap();
    let (before, after) = commits.split_once('\n').map(|(b, a)| (b, a.trim())).unwrap();
    assert_eq!(has_rule(root, before), Ok(false));
    assert_eq!(has_rule(root, after), Ok(true));
    assert!(has_rule(root, &"f".repeat(40)).unwrap_err().contains("git fetch origin"));
}
