use super::*;

/// User decision 340 (ER-21, third instance): a queued branch that reaches a release app and has no green apps-on trial of its head is
/// `not measured: rule54: needed (<apps>)` with the command that makes the trial, never `ok`; with the trial held it is `ok`; a branch that
/// is red keeps its verdict and reads no trial.
#[test]
fn a_clean_branch_that_reaches_a_release_app_without_its_apps_on_trial_is_not_measured_with_the_trial_command() {
    let r = repo();
    let missing = FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Missing(req.clone()),
        asked: Mutex::new(Vec::new()),
    };
    let names = vec!["clean".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &missing,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(verdicts(&report), [("clean".to_string(), "not measured".to_string())]);
    let line = flat(&report.text);
    assert!(line.contains("rule54: needed (dyno, pitwall)"), "{line}");
    assert!(
        line.contains("./dev ci dispatch ci.yml --trial clean --onto origin/main --activate dyno,pitwall --max 2h"),
        "{line}"
    );
    // its own trial, `trial/<branch>`, of its own head
    let head = git(r.path(), &["rev-parse", "clean"]);
    assert_eq!(missing.asked.lock().unwrap().as_slice(), [("clean".to_string(), head)]);

    // with the green apps-on trial held, the same branch is ok
    let held = FakeLook {
        required: &["dyno", "pitwall"],
        state: |req| MemberState::Held {
            run: Some(9),
            required: req.clone(),
        },
        asked: Mutex::new(Vec::new()),
    };
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &held,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);

    // a red branch stays red and reads no trial
    let names = vec!["broken".to_string()];
    let (report, _) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &missing,
        &NoRegister,
        1,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(verdicts(&report), [("broken".to_string(), "red".to_string())], "{}", report.text);
    assert_eq!(missing.asked.lock().unwrap().len(), 1, "only the clean branch read a trial");
}

// ---- The lanes' build folders (user decision 368; docs/kept-folders.toml, `ready-check-lane-builds`) ----
