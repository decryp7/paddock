use super::*;

/// Decision 387: a branch that reaches a release app with no trial of its head at all gets the apps-on trial dispatched by ready-check
/// itself, with the planner's apps, and says `waiting: trial <id>`; it is not `ok` (the trial is not green yet).
#[test]
fn a_branch_with_no_apps_on_trial_of_its_head_gets_one_dispatched_and_waits_for_it() {
    let r = repo();
    let start = FakeStart::answering(Ok(10120));
    let said = Said::default();
    let report = check_with(&r, &["clean"], &missing_look(), Some(&start), &said);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(
        start.calls.lock().unwrap().as_slice(),
        [("clean".to_string(), vec!["dyno".to_string(), "pitwall".to_string()])]
    );
    let line = flat(&report.text);
    assert!(line.contains("not measured: waiting: trial 10120"), "{line}");
    assert!(line.contains("dyno, pitwall"), "{line}");
}

/// "The planner and the trial reader" for a branch that reaches Debrief, whose whole CI is `debrief.yml` (no `ci.yml` leg), and Dyno,
/// a `ci.yml` leg: `ci` and `own` are what each workflow's trial of the head says.
struct OwnLook {
    ci: fn() -> MemberState,
    own: fn() -> MemberState,
}

impl Look for OwnLook {
    fn required(&self, _root: &Path, _head: &str, _bases: &[String]) -> Result<BTreeSet<String>, String> {
        Ok(["debrief", "dyno"].iter().map(|a| (*a).to_string()).collect())
    }

    fn state(&self, _root: &Path, _head: &str, _synced: Option<&str>, _bases: &[String]) -> MemberState {
        (self.ci)()
    }

    fn own_workflows(
        &self,
        _root: &Path,
        _head: &str,
        required: &BTreeSet<String>,
    ) -> Result<std::collections::BTreeMap<String, BTreeSet<String>>, String> {
        assert!(required.contains("debrief"), "{required:?}");
        Ok([("debrief.yml".to_string(), ["debrief".to_string()].into())].into())
    }

    fn own_state(&self, _root: &Path, branch: &str, _head: &str, apps: &BTreeSet<String>, _bases: &[String]) -> MemberState {
        assert_eq!(branch, "clean");
        assert_eq!(apps, &BTreeSet::from(["debrief".to_string()]));
        (self.own)()
    }
}

/// Decision 405: an app with no `ci.yml` leg (Debrief) gets its own workflow dispatched on the branch, through the same starter as the
/// apps-on `ci.yml` trial (which covers only the `ci.yml` legs), and the branch waits for both.
#[test]
fn an_app_with_its_own_workflow_gets_that_workflow_dispatched_beside_the_ci_trial() {
    let r = repo();
    let look = OwnLook {
        ci: || MemberState::Missing(BTreeSet::from(["dyno".to_string()])),
        own: || MemberState::Missing(BTreeSet::from(["debrief".to_string()])),
    };
    let start = FakeStart::answering(Ok(10400));
    let report = check_with(&r, &["clean"], &look, Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert_eq!(
        start.calls.lock().unwrap().as_slice(),
        [
            ("clean".to_string(), vec!["dyno".to_string()]),
            ("clean".to_string(), vec!["debrief".to_string()])
        ]
    );
    assert_eq!(start.workflows.lock().unwrap().as_slice(), ["ci.yml", "debrief.yml"]);
    let line = flat(&report.text);
    assert!(
        line.contains("waiting: trial 10400 (dyno switched on), trial 10400 (debrief switched on)"),
        "{line}"
    );
}

/// A held `ci.yml` trial does not stand for Debrief: while its `debrief.yml` run is going the branch says `waiting: trial <id>` and
/// starts nothing; once that run is green the branch is `ok`.
#[test]
fn a_branch_waits_for_its_own_workflow_trial_until_it_is_green() {
    let r = repo();
    let held = || MemberState::Held {
        run: Some(10255),
        required: BTreeSet::new(),
    };
    let start = FakeStart::answering(Ok(1));
    let running = OwnLook {
        ci: held,
        own: || MemberState::Running(Some(10258)),
    };
    let report = check_with(&r, &["clean"], &running, Some(&start), &Said::default());
    assert!(
        flat(&report.text).contains("not measured: waiting: trial 10258 (debrief switched on) is still running"),
        "{}",
        report.text
    );
    assert!(start.calls.lock().unwrap().is_empty());
    let green = OwnLook { ci: held, own: held };
    let report = check_with(&r, &["clean"], &green, Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(start.calls.lock().unwrap().is_empty());
}

/// One dispatch per head: a later ready-check that reads the trial as running says `waiting: trial <id>` and starts nothing; a red or
/// unreadable trial starts nothing either (a second trial of the same head is not the cure).
#[test]
fn a_running_red_or_unreadable_trial_starts_no_second_one() {
    let r = repo();
    let running = FakeLook {
        required: &["dyno"],
        state: |_| MemberState::Running(Some(10120)),
        asked: Mutex::new(Vec::new()),
    };
    let start = FakeStart::answering(Ok(1));
    let report = check_with(&r, &["clean"], &running, Some(&start), &Said::default());
    assert!(flat(&report.text).contains("not measured: waiting: trial 10120"), "{}", report.text);
    assert_eq!(report.exit, Exit::NotMeasured);
    for state in [
        (|_: &BTreeSet<String>| MemberState::Red(vec!["dyno".into()])) as fn(&BTreeSet<String>) -> MemberState,
        |_| MemberState::NotHeld("the trial was not measured".into()),
    ] {
        let look = FakeLook {
            required: &["dyno"],
            state,
            asked: Mutex::new(Vec::new()),
        };
        let report = check_with(&r, &["clean"], &look, Some(&start), &Said::default());
        assert!(flat(&report.text).contains("rule54: needed (dyno)"), "{}", report.text);
    }
    assert!(start.calls.lock().unwrap().is_empty(), "{:?}", start.calls.lock().unwrap());
}

/// A dispatch that fails is `not measured` with its cause and the command, never a pass and never silent.
#[test]
fn a_dispatch_that_fails_is_not_measured_with_its_cause_and_the_command() {
    let r = repo();
    let start = FakeStart::answering(Err("the runner stayed busy".into()));
    let report = check_with(&r, &["clean"], &missing_look(), Some(&start), &Said::default());
    assert_eq!(report.exit, Exit::NotMeasured);
    let line = flat(&report.text);
    assert!(line.contains("the trial was NOT dispatched: the runner stayed busy"), "{line}");
    assert!(line.contains("--trial clean --onto origin/main --activate dyno,pitwall"), "{line}");
}

/// Positive control: with no starter (the old behaviour) the same branch only names the command and starts nothing.
#[test]
fn positive_control_without_a_starter_the_branch_only_names_the_command() {
    let r = repo();
    let report = check_with(&r, &["clean"], &missing_look(), None, &Said::default());
    assert!(flat(&report.text).contains("rule54: needed (dyno, pitwall)"), "{}", report.text);
}

/// The trial is of origin's head, never a stale local branch (decision 364): the head ready-check measures and asks the trial reader
/// about is `origin/<branch>`.
#[test]
fn the_head_measured_is_origins_copy_not_a_stale_local_branch() {
    let r = repo();
    let local = git(r.path(), &["rev-parse", "clean"]);
    git(r.path(), &["checkout", "-q", "clean"]);
    commit(r.path(), &[("clean2.txt", "c2\n")], "feat: clean again");
    let pushed = git(r.path(), &["rev-parse", "HEAD"]);
    git(r.path(), &["update-ref", "refs/remotes/origin/clean", &pushed]);
    git(r.path(), &["reset", "-q", "--hard", &local]);
    git(r.path(), &["checkout", "-q", "main"]);
    let look = missing_look();
    let report = check_with(&r, &["clean"], &look, None, &Said::default());
    assert_eq!(report.data["branches"][0]["sha"], pushed, "{}", report.text);
    assert_eq!(look.asked.lock().unwrap().as_slice(), [("clean".to_string(), pushed)]);
}

/// Decision 386: a per-branch result line is said as each branch ends, and the report still lists every branch.
#[test]
fn each_branch_says_its_result_line_as_its_lane_ends() {
    let r = repo();
    let said = Said::default();
    let report = check_with(&r, &["clean", "conflict", "broken"], &NoRelease, None, &said);
    let lines = said.lines();
    for (branch, word) in [("clean", "ok"), ("conflict", "conflict:"), ("broken", "red:")] {
        assert!(lines.iter().any(|l| l.contains(branch) && l.contains(word)), "{branch}: {lines:?}");
    }
    assert_eq!(report.data["branches"].as_array().unwrap().len(), 3);
}

/// Decision 386: a second run finds all lanes held, says whom it waits behind, and goes on when one ends instead of returning
/// `not measured` at once.
#[test]
fn a_second_run_waits_for_a_free_lane_naming_the_holder_and_then_measures() {
    let r = repo();
    let held = hold_all_lanes(&r, "branches: other-a, other-b");
    let said = Said::default();
    let names = vec!["clean".to_string()];
    let say = |l: &str| said.put(l);
    let report = std::thread::scope(|s| {
        // The holder ends once the waiter has said it waits (a real event, not a sleep).
        s.spawn(|| {
            while !said.lines().iter().any(|l| l.contains("waiting for a free lane")) {
                std::thread::yield_now();
            }
            drop(held);
        });
        run_with(
            Some(r.path()),
            &names,
            "origin/main",
            &Fake(compiles),
            &NoRelease,
            &NoRegister,
            1,
            &AtomicBool::new(false),
            &Extras {
                starter: None,
                lane_wait: Duration::from_secs(120),
                poll: Duration::from_millis(5),
                heartbeat: Duration::from_millis(1),
                say: &say,
                ..Extras::quiet()
            },
        )
        .unwrap()
        .0
    });
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let waiting = said.lines().into_iter().find(|l| l.contains("waiting for a free lane")).unwrap();
    assert!(waiting.contains("pid "), "the holder is named by its pid: {waiting}");
    assert!(waiting.contains("other-a, other-b"), "and by what it checks: {waiting}");
}

/// The wait is bounded by `--max`: past it the verdict is `not measured` and says how long it waited and behind whom.
#[test]
fn the_lane_wait_ends_at_max_and_says_so() {
    let r = repo();
    let _held = hold_all_lanes(&r, "branches: other");
    let names = vec!["clean".to_string()];
    let say = |_: &str| {};
    let (report, _) = run_with(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            starter: None,
            lane_wait: Duration::from_millis(30),
            poll: Duration::from_millis(5),
            heartbeat: Duration::from_secs(3600),
            say: &say,
            ..Extras::quiet()
        },
    )
    .unwrap();
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    let line = flat(&report.text);
    assert!(
        line.contains("every one of the 4 lanes is held by another `merge ready-check` run"),
        "{line}"
    );
    assert!(line.contains("waited") && line.contains("--max"), "{line}");
}

/// Decision 386: while a branch's rows are queued or running the run says so on a heartbeat (train bk's phase 1 printed nothing for
/// 3 h), naming the branch and how long it has been in.
#[test]
fn a_branch_in_its_rows_is_said_on_a_heartbeat() {
    let r = repo();
    let said = Said::default();
    let slow = Fake(|root: &Path| {
        // the rows end once the heartbeat has been said (a real event)
        while !SAID_PROGRESS.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        compiles(root)
    });
    SAID_PROGRESS.store(false, Ordering::SeqCst);
    let names = vec!["clean".to_string()];
    let say = |l: &str| {
        if l.contains("still checking") {
            SAID_PROGRESS.store(true, Ordering::SeqCst);
        }
        said.put(l);
    };
    let (report, _) = run_with(
        Some(r.path()),
        &names,
        "origin/main",
        &slow,
        &NoRelease,
        &NoRegister,
        1,
        &AtomicBool::new(false),
        &Extras {
            starter: None,
            lane_wait: Duration::ZERO,
            poll: Duration::from_millis(2),
            heartbeat: Duration::from_millis(5),
            say: &say,
            ..Extras::quiet()
        },
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let beat = said.lines().into_iter().find(|l| l.contains("still checking")).unwrap();
    assert!(beat.contains("clean"), "{beat}");
}

/// Train bk: `merge ready-check` said "the trial was not measured (run null)" for three branches whose apps-on trials `ci trial-verdict`
/// read as green (10112, 10122, 10125). It reads trials through that same reader (`member_trial::Real`, ER-22); what differed was the
/// process: the reader answers `not-measured` when `GITEA_TOKEN` is not set, and the reason was not in the JSON the caller read. A green
/// apps-on trial of the head reads green (the branch is `ok`), a reader that could not look says why, and a run with no token says so
/// before it starts.
#[test]
fn a_green_apps_on_trial_of_the_head_reads_green_and_one_that_could_not_be_read_says_why() {
    use crate::merge_check::member_rule54::state_from_trial;
    let req: BTreeSet<String> = ["dyno".to_string()].into();
    let green = |state: &str, code: i32, extra: serde_json::Value| {
        let mut wire = json!({"ok": true, "state": state, "run": 10112, "branch": "chore/port-conformance-1"});
        if let (Some(w), Some(e)) = (wire.as_object_mut(), extra.as_object()) {
            w.extend(e.clone());
        }
        Ok(GateRun {
            code: Some(code),
            text: wire.to_string(),
            wire: Some(wire),
        })
    };
    assert_eq!(
        state_from_trial(green("green", 0, json!({})), &req),
        MemberState::Held {
            run: Some(10112),
            required: req.clone()
        }
    );
    match state_from_trial(
        green(
            "not-measured",
            6,
            json!({"run": null, "why": "GITEA_TOKEN is not set, so the runs cannot be read"}),
        ),
        &req,
    ) {
        MemberState::NotHeld(why) => assert!(why.contains("GITEA_TOKEN is not set") && !why.contains("\"state\""), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(token_warning(None).is_some_and(|w| w.contains("GITEA_TOKEN is not set") && w.contains("not measured")));
    assert!(token_warning(Some("")).is_some());
    assert_eq!(token_warning(Some("t")), None);
}
