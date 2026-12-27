use super::*;

#[test]
fn a_branch_whose_due_generator_needs_ui_dist_is_measured_because_ready_check_made_it_first() {
    let r = repo();
    needs_ui_branch(&r);
    let ready = FakeReady {
        asked: Mutex::new(Vec::new()),
        exit: Exit::Ok,
    };
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(reads_ui_dist),
        &NoRelease,
        &ready,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(verdicts(&report), [("needs-ui".to_string(), "ok".to_string())]);
    // asked once for what the due generator needs, in the merged tree, and for nothing else
    assert_eq!(ready.asked.lock().unwrap().as_slice(), [vec!["ui-dist".to_string()]]);
}

#[test]
fn positive_control_without_the_preparation_the_same_branch_is_not_measured() {
    let r = repo();
    needs_ui_branch(&r);
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(reads_ui_dist),
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        verdicts(&report),
        [("needs-ui".to_string(), "not measured".to_string())],
        "{}",
        report.text
    );
}

#[test]
fn a_tree_that_cannot_be_made_ready_is_not_measured_with_the_cause_and_the_rows_do_not_run() {
    let r = repo();
    needs_ui_branch(&r);
    let ready = FakeReady {
        asked: Mutex::new(Vec::new()),
        exit: Exit::NotMeasured,
    };
    let never = Fake(|_: &Path| -> Result<GateRun, String> { panic!("rows on a tree that is not ready are not run") });
    let names = vec!["needs-ui".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &never,
        &NoRelease,
        &ready,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        verdicts(&report),
        [("needs-ui".to_string(), "not measured".to_string())],
        "{}",
        report.text
    );
    assert!(report.text.contains("ui-dist NOT MEASURED"), "{}", report.text);
}

#[test]
fn a_clean_branch_reports_ok() {
    let r = repo();
    let (report, _) = check(&r, &["clean"], &Fake(compiles), 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(
        report.text.lines().any(|l| l.split_whitespace().eq(["clean", "ok"])),
        "{}",
        report.text
    );
    assert_eq!(report.data["all_ok"], true);
}

/// Decision 364, the replay of trains bh and bi: `chore/gates-review-deletions` was measured at the main checkout's stale local branch
/// (behind origin), whose old head conflicts with main, while origin's head (which had merged main) is clean. Here `stale` is local at
/// its old head (`a.txt` line 2 is `X`: conflicts with main's `Y`) and origin's head has merged main. Ready-check measures origin's head,
/// says `ok`, and names the local copy with both commits and the fix. Red on the old resolver (local first): `conflict: a.txt`.
#[test]
fn a_stale_local_branch_behind_origin_is_not_measured_origins_head_is_and_the_line_names_both() {
    let r = repo();
    let d = r.path();
    git(d, &["checkout", "-q", "-b", "stale", "old"]);
    commit(d, &[("a.txt", "1\nX\n3\n")], "feat: stale's first head");
    let old = git(d, &["rev-parse", "HEAD"]);
    git(d, &["merge", "-q", "-X", "theirs", "--no-edit", "main"]);
    commit(d, &[("stale.txt", "s\n")], "feat: after merging main");
    let new = git(d, &["rev-parse", "HEAD"]);
    git(d, &["update-ref", "refs/remotes/origin/stale", &new]);
    git(d, &["checkout", "-q", "main"]);
    git(d, &["branch", "-f", "stale", &old]);
    // The shape: the local branch is an ancestor of origin's, its head conflicts with main and origin's does not.
    assert!(crate::git::Git::new(d).is_ancestor(&old, &new).unwrap().known().unwrap());
    let (report, _) = check(&r, &["stale"], &Fake(compiles), 1);
    assert_eq!(verdicts(&report), [("stale".to_string(), "ok".to_string())], "{}", report.text);
    assert_eq!(report.data["branches"][0]["sha"], json!(new));
    let line = report.text.lines().find(|l| l.starts_with("stale")).unwrap();
    assert!(
        line.contains(&old[..9]) && line.contains(&new[..9]) && line.contains("git branch -f stale origin/stale"),
        "{line}"
    );
    // Control: once the local copy is put right, nothing is noted.
    git(d, &["branch", "-f", "stale", &new]);
    let (fixed, _) = check(&r, &["stale"], &Fake(compiles), 1);
    assert!(!fixed.text.contains("git branch -f"), "{}", fixed.text);
}

#[test]
fn a_conflicting_branch_reports_conflict_with_its_paths() {
    let r = repo();
    let never = Fake(|_: &Path| -> Result<GateRun, String> { panic!("a conflicting branch is not run through the rows") });
    let (report, _) = check(&r, &["conflict"], &never, 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    assert!(report.text.contains("conflict  conflict: a.txt"), "{}", report.text);
    assert_eq!(report.data["branches"][0]["paths"], json!(["a.txt"]));
}

#[test]
fn a_branch_that_no_longer_builds_reports_red_with_the_row_and_its_first_error() {
    let r = repo();
    let (report, _) = check(&r, &["broken"], &Fake(compiles), 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    assert!(
        report
            .text
            .contains("broken  red: clippy crates: error[E0432]: unresolved import `gone` (log: /runs/clippy crates.log)"),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("second line"),
        "only the first error line is shown: {}",
        report.text
    );
    let b = &report.data["branches"][0];
    assert_eq!(
        (b["row"].as_str(), b["log"].as_str()),
        (Some("clippy crates"), Some("/runs/clippy crates.log"))
    );
}

/// Positive control (ER-33): hiding the signal is not a pass. Rows that cannot look, an unknown branch and a rows answer without the
/// required rows are `not measured`, exit 6, never `ok`.
#[test]
fn rows_that_cannot_look_and_unknown_branches_are_not_measured_never_ok() {
    let r = repo();
    let (report, _) = check(&r, &["clean", "nope"], &Fake(|_: &Path| Err("no tool".to_string())), 2);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    let v = verdicts(&report);
    assert_eq!(
        v,
        [
            ("clean".to_string(), "not measured".to_string()),
            ("nope".to_string(), "not measured".to_string())
        ]
    );
    assert!(
        flat(&report.text).contains("nope not measured: nope has no pushed copy"),
        "{}",
        report.text
    );
    let (dropped, _) = check(&r, &["clean"], &Fake(|_: &Path| answer(0, &GREEN[..2])), 1);
    assert_eq!(dropped.exit, Exit::NotMeasured, "{}", dropped.text);
}

#[test]
fn a_branch_already_in_the_base_is_ok_without_running_the_rows() {
    let r = repo();
    let calls = AtomicUsize::new(0);
    let rows = Fake(|_: &Path| {
        calls.fetch_add(1, Ordering::SeqCst);
        answer(0, &GREEN)
    });
    let (report, _) = check(&r, &["old"], &rows, 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(report.text.contains("old  ok (already in origin/main)"), "{}", report.text);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// One line per branch in the order given, whatever order the lanes finish in; the JSON says the same; any broken branch is non-zero.
#[test]
fn one_line_per_branch_in_the_order_given_and_the_json_agrees() {
    let r = repo();
    let names = ["broken", "clean", "conflict", "old", "nope"];
    let (report, _) = check(&r, &names, &Fake(compiles), 4);
    let lines: Vec<&str> = report
        .text
        .lines()
        .filter(|l| names.iter().any(|n| l.starts_with(&format!("{n} "))))
        .collect();
    let order: Vec<&str> = lines.iter().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(order, names, "{}", report.text);
    assert_eq!(report.exit, Exit::Findings);
    assert_eq!(report.data["all_ok"], false);
    let kinds: Vec<String> = verdicts(&report).into_iter().map(|(_, v)| v).collect();
    assert_eq!(kinds, ["red", "ok", "conflict", "ok", "not measured"]);
    assert_eq!(report.json()["ok"], true, "the report is one JSON object");
    assert!(
        report.text.contains("::error::merge ready-check: 3 of 5 branch(es) are not ready"),
        "{}",
        report.text
    );
}
