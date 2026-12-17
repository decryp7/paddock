use super::*;

#[test]
fn a_new_branch_cut_from_a_train_is_measured_against_the_train_not_main() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.git(&["checkout", "-q", "-b", "train"]);
    r.commit("t1");
    let t2 = r.commit("t2");
    r.remote("main", &c1);
    r.remote("train/2026-11-12-7", &t2);
    r.git(&["checkout", "-q", "-b", "fix"]);
    let f1 = r.commit("f1");
    let (base, why) = r.choose(&new_ref("fix", &f1));
    assert_eq!(base, t2, "{why}");
    assert!(
        why.contains("train/2026-11-12-7") && why.contains("fewest new commits, 1") && why.contains(" ms"),
        "{why}"
    );
}

#[test]
fn an_existing_remote_ref_is_measured_from_its_old_commit() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "fix"]);
    let f1 = r.commit("f1");
    let f2 = r.commit("f2");
    let p = super::super::Pushed {
        local_ref: "refs/heads/fix".into(),
        sha: f2,
        remote_ref: "refs/heads/fix".into(),
        remote_sha: f1.clone(),
    };
    let (base, why) = r.choose(&p);
    assert_eq!(base, f1);
    assert!(why.contains("on the remote: its old commit"), "{why}");
    // Its old commit is not here: say so and measure from the nearest live remote branch tip (main here).
    let gone = super::super::Pushed {
        remote_sha: "1".repeat(40),
        ..p
    };
    let (base, why) = r.choose(&gone);
    assert_eq!(base, c1);
    assert!(why.contains("not here (fetch it)"), "{why}");
}

#[test]
fn with_no_usable_remote_branch_the_base_is_main_and_says_so() {
    let r = Repo::new();
    let c1 = r.commit("a");
    // Nothing listed by the remote: origin/main, said so.
    let (base, why) = r.choose(&new_ref("main", &c1));
    assert_eq!(base, "origin/main");
    assert!(
        why.contains("no commit of origin that the pushed commit contains is usable") && why.contains("measuring from origin/main"),
        "{why}"
    );
    // A sibling feature branch is no candidate either.
    r.git(&["checkout", "-q", "--orphan", "other"]);
    let o1 = r.commit("o");
    r.git(&["checkout", "-q", "main"]);
    r.remote("other", &o1);
    let (base, _) = r.choose(&new_ref("main", &c1));
    assert_eq!(base, "origin/main");
}

#[test]
fn a_tracking_upstream_wins_only_a_tie() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "train"]);
    let t1 = r.commit("t1");
    r.remote("train/x", &t1);
    r.git(&["checkout", "-q", "-b", "fix"]);
    let f1 = r.commit("f1");
    // Tracking origin/main, but the train is nearer: the nearest wins, the upstream only breaks a tie.
    r.git(&["config", "remote.origin.url", "/nowhere"]);
    r.git(&["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"]);
    r.git(&["config", "branch.fix.remote", "origin"]);
    r.git(&["config", "branch.fix.merge", "refs/heads/main"]);
    let (base, why) = r.choose(&new_ref("fix", &f1));
    assert_eq!(base, t1, "an upstream that is main must not beat a nearer train: {why}");
    // At the same distance the tracking upstream wins.
    let r3 = Repo::new();
    let c3 = r3.commit("a");
    r3.remote("main", &c3);
    r3.remote("train/z", &c3);
    r3.git(&["config", "remote.origin.url", "/nowhere"]);
    r3.git(&["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"]);
    r3.git(&["checkout", "-q", "-b", "fix"]);
    let f3 = r3.commit("f");
    r3.git(&["config", "branch.fix.remote", "origin"]);
    r3.git(&["config", "branch.fix.merge", "refs/heads/main"]);
    let (base, why) = r3.choose(&new_ref("fix", &f3));
    assert_eq!(
        (
            base.as_str(),
            why.contains("origin/main (") && why.contains("its tracking upstream")
        ),
        (c3.as_str(), true),
        "{why}"
    );
}

#[test]
fn a_push_of_only_reservation_refs_has_nothing_to_check() {
    use super::super::push_shape::{Shape, classify};
    let zero = "0".repeat(40);
    let paddock = format!("refs/heads/x aaa refs/paddock/check-ids/C9 {zero}\n");
    let blob = |sha: &str| sha == "aaa";
    assert_eq!(classify(&paddock, &blob), Shape::Reservation);
    let deletion = format!("(delete) {zero} refs/paddock/check-ids/C9 aaa\n");
    assert_eq!(classify(&deletion, &blob), Shape::Reservation, "a deletion is a reservation push");
    let mixed = format!("{paddock}refs/heads/a bbb refs/heads/a {zero}\n");
    assert_eq!(classify(&mixed, &blob), Shape::Branch, "a branch in the same push is still checked");
    assert_eq!(classify("", &blob), Shape::Branch, "no lines is the full gate");
    let commit = format!("refs/heads/x ccc refs/paddock/check-ids/C9 {zero}\n");
    assert_eq!(
        classify(&commit, &blob),
        Shape::Branch,
        "a commit under check-ids goes through the gates"
    );
    let other = format!("refs/heads/x aaa refs/paddock/x {zero}\n");
    assert_eq!(classify(&other, &blob), Shape::Branch, "only refs/paddock/check-ids/ is exempt");
}

#[test]
fn git_pre_push_lines_become_pushed_refs_and_the_not_measured_ids_end_the_output() {
    let zero = "0".repeat(40);
    let input = format!("refs/heads/a aaa refs/heads/a {zero}\nrefs/heads/gone {zero} refs/heads/gone bbb\n");
    let got = super::super::parse_push(&input).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].sha.as_str(), got[0].remote_ref.as_str()), ("aaa", "refs/heads/a"));
    let nm = |id: &str| (id.to_string(), Row::not_measured("r", "n"));
    // Decision 268 (ER-33): a line git's pre-push input should not have is not measured and named, never dropped.
    let why = super::super::parse_push(&format!("refs/heads/a aaa refs/heads/a {zero}\nbad line\n")).unwrap_err();
    assert!(why.contains("bad line"), "{why}");
    let report = render(
        "h",
        &[
            nm("clippy-windows apps/dyno"),
            ("fmt crates".into(), ran_ok("fmt crates", 1.0)),
            nm("clippy crates"),
        ],
    );
    let last = report.text.lines().last().unwrap();
    assert_eq!(last, "NOT MEASURED (2): clippy-windows apps/dyno; clippy crates");
}

#[test]
fn a_branch_that_merged_its_train_in_is_measured_from_the_train_not_its_own_old_tip() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.git(&["checkout", "-q", "-b", "fix"]);
    let f1 = r.commit("f1");
    // The train moves on after the branch was pushed; the branch then merges it in and adds a commit.
    r.git(&["checkout", "-q", "-b", "train", &c1]);
    r.commit("t1");
    let t2 = r.commit("t2");
    r.remote("main", &c1);
    r.remote("train/9", &t2);
    r.git(&["checkout", "-q", "fix"]);
    r.git(&["merge", "-q", "--no-edit", "train"]);
    let m = r.commit("f2");
    let p = super::super::Pushed {
        local_ref: "refs/heads/fix".into(),
        sha: m,
        remote_ref: "refs/heads/fix".into(),
        remote_sha: f1,
    };
    let (base, why) = r.choose(&p);
    assert_eq!(base, t2, "the old tip would count t1 and t2 as new: {why}");
}

#[test]
fn queue_time_and_run_time_are_reported_apart_and_the_pass_counts_only_the_run() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let fake = Fake {
        timing: Some(Timing { queued: 12.0, ran: 3.0 }),
        ..Fake::default()
    };
    let (rows, timings) = run_all_timed(
        &planned,
        &fake,
        &RunOpts {
            workers: 2,
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    assert!(
        rows.iter()
            .all(|(_, v)| v.kind() == Kind::Skipped || (v.kind() == Kind::Passed && (v.secs - 3.0).abs() < 1e-9)),
        "a pass shows the run time, not the wall time: {rows:?}"
    );
    assert_eq!(timings["fmt crates"], Timing { queued: 12.0, ran: 3.0 });
    let report = render_timed("h", &rows, &timings);
    assert!(
        report.text.contains("ok            fmt crates") && report.text.contains("3.0 s run, 12.0 s queued"),
        "{}",
        report.text
    );
    let gate = report.data["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "fmt crates")
        .unwrap()
        .clone();
    assert_eq!((gate["run_secs"].as_f64(), gate["queued_secs"].as_f64()), (Some(3.0), Some(12.0)));
}

#[test]
fn a_step_that_never_got_a_slot_is_not_measured_with_its_queue_time_never_passed() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let fake = Fake {
        no_slot: vec!["clippy crates".into()],
        ..Fake::default()
    };
    let (rows, timings) = run_all_timed(
        &planned,
        &fake,
        &RunOpts {
            workers: 2,
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    let v = verdicts(&rows);
    let Some((reason, next)) = nm(&v["clippy crates"]) else {
        panic!("{:?}", v["clippy crates"])
    };
    assert!(
        reason.starts_with("queue stalled, held by") && reason.contains("31.0 s"),
        "{reason}"
    );
    assert!(next.contains("throttle status") && next.contains("PADDOCK_QUEUE_STALL"), "{next}");
    let report = render_timed("h", &rows, &timings);
    assert_eq!(report.exit, Exit::NotMeasured);
    assert!(report.text.contains("NOT MEASURED  clippy crates"), "{}", report.text);
}

/// 2026-11-21 (three refused pushes): a row's wait for the heavy slot is queue time, never run time. A long wait followed by a short
/// run passes, and the table shows both numbers. No clock: the numbers are what heavy's timing line would say.
#[test]
fn a_long_queue_wait_followed_by_a_short_run_passes() {
    let planned = vec![heavy_gate("clippy a", 1), heavy_gate("clippy b", 2), heavy_gate("clippy c", 3)];
    let fake = Fake {
        timing: Some(Timing { queued: 5400.0, ran: 3.0 }),
        ..Fake::default()
    };
    let (rows, timings) = run_all_timed(
        &planned,
        &fake,
        &RunOpts {
            workers: 3,
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    assert!(
        rows.iter().all(|(_, v)| passed(v) && (v.secs - 3.0).abs() < 1e-9),
        "an hour and a half queued is not run time: {rows:?}"
    );
    let report = render_timed("h", &rows, &timings);
    assert!(report.text.contains("3.0 s run, 5400.0 s queued"), "{}", report.text);
}

/// The other half of the same evidence: there is no total shared by the rows. Sixteen rows that each run 700 s (3 h 7 min together,
/// over the old 15-minute budget twelve times) all get to run and pass.
#[test]
fn rows_that_together_run_far_longer_than_the_old_total_all_pass() {
    let planned: Vec<Planned> = (0..16).map(|i| heavy_gate(&format!("clippy w{i}"), 1)).collect();
    let fake = Fake {
        timing: Some(Timing { queued: 30.0, ran: 700.0 }),
        ..Fake::default()
    };
    let rows = run_all_with(
        &planned,
        &fake,
        &RunOpts {
            workers: 3,
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    assert_eq!(rows.len(), 16);
    assert!(rows.iter().all(|(_, v)| passed(v)), "{rows:?}");
    assert_eq!(fake.ran.lock().unwrap().len(), 16, "every row started");
}

/// A queue that made no progress is "not measured" with the holder named and the next step, never a pass (ER-33).
#[test]
fn a_queue_with_no_progress_is_not_measured_and_names_the_holder() {
    let d = tempfile::tempdir().unwrap();
    let log = d.path().join("step.log");
    std::fs::write(
        &log,
        "pre-push-7-1 queue stalled: the queue made no progress for 1800 s (queued 1801.2 s, held by agent-9 (pid 4242)), so the command never ran\n",
    )
    .unwrap();
    let planned = vec![heavy_gate("clippy a", 1), heavy_gate("clippy b", 2)];
    let fake = Fake {
        stalled: Some((vec!["clippy a".into()], log.display().to_string())),
        ..Fake::default()
    };
    let (rows, timings) = run_all_timed(
        &planned,
        &fake,
        &RunOpts {
            workers: 1,
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    let v = verdicts(&rows);
    let Some((reason, next)) = nm(&v["clippy a"]) else {
        panic!("{:?}", v["clippy a"])
    };
    assert!(
        reason.starts_with("queue stalled, held by agent-9 (pid 4242)") && reason.contains("1801.2 s"),
        "{reason}"
    );
    assert!(
        next.contains("--only clippy") && next.contains("throttle status") && next.contains("30 min"),
        "{next}"
    );
    assert!(
        passed(&v["clippy b"]),
        "the control: the other row's queue moved, it ran: {:?}",
        v["clippy b"]
    );
    assert_eq!(render_timed("h", &rows, &timings).exit, Exit::NotMeasured);
}

/// A row that really runs past its own cap is not measured and is never a pass (ER-33): the cap is the guard that stays.
#[test]
fn a_row_over_its_own_cap_is_still_not_measured() {
    let planned = vec![heavy_gate("clippy a", 1), heavy_gate("clippy b", 2)];
    let fake = Fake {
        cut_short: vec!["clippy a".into()],
        ..Fake::default()
    };
    let rows = run_all(&planned, &fake, 1);
    let v = verdicts(&rows);
    let Some((reason, _)) = nm(&v["clippy a"]) else {
        panic!("{:?}", v["clippy a"])
    };
    assert!(reason.contains("timed out"), "{reason}");
    assert!(passed(&v["clippy b"]), "the control: the row that ended by itself passes");
}

/// ADR 0089 amendment A2: an environment that is not ready is not measured (exit 6), not a broken check (exit 7).
#[test]
fn an_environment_not_ready_ends_the_run_with_exit_6_not_7() {
    let mut f = facts();
    f.conformance_env = Some("node_modules/yaml is missing".into());
    let planned = plan_gates(&plan(), &change(&["conformance/a.mjs"]), &f);
    let rows = run_all(
        &planned.into_iter().filter(|p| !matches!(p, Planned::Run(_))).collect::<Vec<_>>(),
        &Fake::default(),
        1,
    );
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert!(
        report.text.contains("NOT MEASURED") && report.text.contains("not a finding in your change"),
        "{}",
        report.text
    );
}

/// A push runs as many heavy steps at once as it has workers (ADR 0102 amendment 2026-11-26: the user asked for parallel rows; heavy's
/// slots and the load decide the rest), and the run's own measure says what really ran. The executor counts the steps really in flight;
/// `peak_heavy` and each row's concurrency must agree, and reach the worker count (a positive control: a measure that never saw a step
/// would also read "never above the limit", ER-33). The queued seconds of a row stay apart from its run time (the row-timings table).
#[test]
fn a_push_runs_as_many_heavy_steps_at_once_as_it_has_workers_and_measures_it() {
    use crate::pre_push::exec::run_all_detailed;
    let fake = Queued::new(Duration::from_millis(30)).with_batch(3);
    let planned = vec![
        heavy_gate("clippy a", 1),
        heavy_gate("clippy b", 1),
        heavy_gate("clippy c", 1),
        heavy_gate("clippy d", 1),
    ];
    let detail = run_all_detailed(
        &planned,
        &fake,
        &RunOpts {
            workers: 3,
            queue_stall: Duration::from_secs(60),
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
    );
    assert!(detail.rows.iter().all(|(_, v)| v.kind() == Kind::Passed), "{:?}", detail.rows);
    let seen = fake.most.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(seen, 3, "three workers, three heavy steps in flight at once");
    assert_eq!(detail.peak_heavy, seen, "the run's measure agrees with what really ran");
    assert_eq!(detail.concurrency.len(), 4, "every row that ran has its concurrency");
    assert!(
        detail.concurrency.values().all(|&c| (1..=3).contains(&c)),
        "{:?}",
        detail.concurrency
    );
    assert_eq!(
        detail.concurrency.values().copied().max(),
        Some(3),
        "a row started beside two other heavy ones"
    );
    let lines = crate::pre_push::row_timings::lines(&detail);
    assert_eq!(lines.len(), 4);
    assert!(crate::pre_push::row_timings::table(&lines, 3).is_some_and(|t| t.contains("clippy d") && t.contains("at most 3")));
}

/// The limit is the worker count unless `PADDOCK_HEAVY_AT_ONCE` (1 or more) says otherwise, for a measurement; the run honours the limit
/// it is given, at 1 (the behaviour before 2026-11-26) and 2.
#[test]
fn the_heavy_limit_is_the_worker_count_unless_a_measurement_sets_it_and_is_honoured() {
    use crate::pre_push::exec::{heavy_limit, run_all_limited};
    let env = |v: &str| std::collections::HashMap::from([("PADDOCK_HEAVY_AT_ONCE".to_string(), v.to_string())]);
    assert_eq!(heavy_limit(&std::collections::HashMap::new(), 3), 3);
    assert_eq!(heavy_limit(&env("1"), 3), 1);
    assert_eq!(heavy_limit(&env("5"), 3), 5);
    for bad in ["0", "two", "", "-1"] {
        assert_eq!(heavy_limit(&env(bad), 3), 3, "{bad:?}");
    }
    assert_eq!(heavy_limit(&std::collections::HashMap::new(), 0), 1, "never below one");
    for limit in [1, 2] {
        let fake = Queued::new(Duration::from_millis(30)).with_batch(limit);
        let planned: Vec<Planned> = (0..5).map(|i| heavy_gate(&format!("clippy {i}"), 1)).collect();
        let detail = run_all_limited(
            &planned,
            &fake,
            &RunOpts {
                workers: 5,
                queue_stall: Duration::from_secs(60),
                stop: &AtomicBool::new(false),
                subject: &test_subject(),
                reuse: None,
            },
            limit,
        );
        assert_eq!(fake.most.load(std::sync::atomic::Ordering::SeqCst), limit);
        assert_eq!(detail.peak_heavy, limit);
    }
}

/// The 2026-11-14/15 shape: train 10 is being built locally (partly pushed or not at all), a fix branch is stacked on it. The push
/// sends train 10's unpushed commits too, so the check covers them: the base is the nearest commit of the remote (origin's train 9,
/// or train 10 as far as it is pushed), never the local train, whatever a local ref is called (review of c4e32e462, P1-1).
#[test]
fn a_branch_stacked_on_a_local_train_checks_the_trains_unpushed_commits_too() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "train/2026-11-13-9"]);
    let t1 = r.commit("t1");
    r.remote("train/2026-11-13-9", &t1);
    r.git(&["checkout", "-q", "-b", "train/2026-11-14-10"]);
    let t2 = r.commit("t2");
    r.commit("t3");
    r.git(&["checkout", "-q", "-b", "fix"]);
    let f1 = r.commit("f1");
    let (base, why) = r.choose(&new_ref("fix", &f1));
    assert_eq!(base, t1, "{why}");
    assert!(
        why.contains("origin/train/2026-11-13-9") && why.contains("fewest new commits, 3"),
        "{why}"
    );
    let (change, _, _) = super::super::discover(&r.root, &base, &[], std::slice::from_ref(&f1)).unwrap();
    assert_eq!(
        change.files,
        ["f1", "t2", "t3"].map(String::from).to_vec(),
        "the train's unpushed commits are checked"
    );
    // Partly pushed (origin has train 10 at t2): measured from there, t3 still checked.
    r.remote("train/2026-11-14-10", &t2);
    let (base, why) = r.choose(&new_ref("fix", &f1));
    assert_eq!(base, t2, "{why}");
    let (change, _, _) = super::super::discover(&r.root, &base, &[], std::slice::from_ref(&f1)).unwrap();
    assert_eq!(change.files, ["f1", "t3"].map(String::from).to_vec());
}

/// 2026-11-17: the remote's train was amended after the local train was cut (the two share t1, then differ), so `--merged` dropped
/// the remote train and the base fell back to main: 162 commits of unrelated work. The merge base of the pushed commit and a
/// remote main or train is on the remote too, so it is a candidate: the nearest one wins.
#[test]
fn a_remote_train_that_diverged_still_gives_its_merge_base_as_the_base() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "train/x"]);
    let t1 = r.commit("t1");
    let t2 = r.commit("t2");
    r.git(&["checkout", "-q", "-b", "train-remote", &t1]);
    let rt = r.commit("t2-amended");
    r.remote("train/2026-11-17-14", &rt);
    r.git(&["checkout", "-q", "-b", "fix", &t2]);
    let f1 = r.commit("f1");
    let (base, why) = r.choose(&new_ref("fix", &f1));
    assert_eq!(base, t1, "{why}");
    assert!(
        why.contains("merge base with origin/train/2026-11-17-14") && why.contains("fewest new commits, 2"),
        "{why}"
    );
    // Positive control: without the merge-base candidates (only refs the pushed commit contains) the base is the far one, main.
    let contained = r.git(&[
        "for-each-ref",
        &format!("--merged={f1}"),
        "--format=%(refname)",
        "refs/remotes/origin/",
    ]);
    assert_eq!(contained.trim(), "refs/remotes/origin/main", "the old selection sees only main");
    // A diverged remote branch that is neither main nor a train is no candidate.
    let r2 = Repo::new();
    let c = r2.commit("a");
    r2.remote("main", &c);
    r2.git(&["checkout", "-q", "-b", "feat/x"]);
    let x1 = r2.commit("x1");
    r2.git(&["checkout", "-q", "-b", "feat/y", &c]);
    let y1 = r2.commit("y1");
    r2.remote("feat/x", &x1);
    r2.git(&["checkout", "-q", "-b", "fix", &y1]);
    let f = r2.commit("f");
    let (base, why) = r2.choose(&new_ref("fix", &f));
    assert_eq!(base, c, "{why}");
}

#[test]
fn the_first_line_counts_the_commits_beyond_the_base() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.commit("b");
    r.commit("c");
    assert_eq!(super::super::commit_count(&r.root, &c1, "HEAD"), "2");
    assert_eq!(
        super::super::commit_count(&r.root, "no-such-ref", "HEAD"),
        "?",
        "an unreadable base is shown, not counted as 0"
    );
}

/// A branch stacked on another pushed branch is measured from that branch (a remote-tracking ref it contains), not from main.
#[test]
fn a_branch_stacked_on_a_pushed_sibling_is_measured_from_the_sibling() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "feat/a"]);
    r.commit("a1");
    let a2 = r.commit("a2");
    r.remote("feat/a", &a2);
    r.git(&["checkout", "-q", "-b", "feat/b"]);
    let b1 = r.commit("b1");
    let (base, why) = r.choose(&new_ref("feat/b", &b1));
    assert_eq!(base, a2, "{why}");
    assert!(why.contains("origin/feat/a (remote-tracking ref"), "{why}");
}

/// A person's run ahead of a push plans what the push will: HEAD's nearest commit of the remote, not always origin/main.
#[test]
fn a_persons_run_is_measured_from_the_nearest_base_like_its_push() {
    let r = Repo::new();
    let c1 = r.commit("a");
    r.remote("main", &c1);
    r.git(&["checkout", "-q", "-b", "train/2026-11-14-10"]);
    let t1 = r.commit("t1");
    r.remote("train/2026-11-14-10", &t1);
    r.git(&["checkout", "-q", "-b", "fix"]);
    r.commit("f1");
    let (base, why) = super::super::person_base(&r.root, None, "origin/main", &r.live());
    assert_eq!(base, t1, "{why}");
    assert!(
        why.starts_with("a person's run: HEAD of branch fix") && why.contains("origin/train/2026-11-14-10"),
        "{why}"
    );
    // Its own pushed copy at HEAD is the base (the uncommitted changes are what is checked), not a reason to measure from main.
    let f1 = r.git(&["rev-parse", "HEAD"]).trim().to_string();
    r.remote("fix", &f1);
    assert_eq!(super::super::person_base(&r.root, None, "origin/main", &r.live()).0, f1);
}

/// While a heavy step is in flight, a free worker runs the next light row instead of waiting on a heavy one (review P2-4); at a limit of
/// one heavy step (`PADDOCK_HEAVY_AT_ONCE=1`, the behaviour before the 2026-11-26 amendment) never two heavy steps at once.
#[test]
fn a_free_worker_runs_light_rows_while_a_heavy_step_is_in_flight() {
    let fake = Queued::new(Duration::from_millis(10));
    // Not a static row: a static row (`fmt`, `conformance`) is the one light row that heavy rows wait for (speed lever 4).
    let light = Planned::Run(Gate {
        heavy: false,
        ..match heavy_gate("job-model", 2) {
            Planned::Run(g) => g,
            _ => unreachable!(),
        }
    });
    let planned = vec![heavy_gate("clippy a", 1), heavy_gate("clippy b", 1), light];
    let rows = crate::pre_push::exec::run_all_limited(
        &planned,
        &fake,
        &RunOpts {
            workers: 2,
            queue_stall: Duration::from_secs(60),
            stop: &AtomicBool::new(false),
            subject: &test_subject(),
            reuse: None,
        },
        1,
    )
    .rows;
    assert!(rows.iter().all(|(_, v)| v.kind() == Kind::Passed), "{rows:?}");
    let beside = fake.beside.lock().unwrap().clone();
    // The first heavy step and the light row overlapped (whichever entered first); held behind the second heavy row, the
    // light row would start only after the first heavy step ended.
    let with = |a: &str, b: &str| beside.iter().any(|(id, w)| id == a && w.iter().any(|x| x == b));
    assert!(with("job-model", "clippy a") || with("clippy a", "job-model"), "{beside:?}");
    let heavy_beside: Vec<_> = beside.iter().filter(|(id, _)| id.starts_with("clippy")).collect();
    assert!(
        heavy_beside.iter().all(|(_, with)| !with.iter().any(|w| w.starts_with("clippy"))),
        "never two heavy steps at once: {beside:?}"
    );
}

#[test]
fn a_gate_ref_push_has_its_own_message_and_is_accepted_only_while_a_slow_run_is_under_way_for_its_commit() {
    use super::super::push_shape::Shape;
    let zero = "0".repeat(40);
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let line = format!("refs/heads/feat/x {sha} refs/heads/gate/feat/x/0123456789ab {zero}\n");
    let d = tempfile::tempdir().unwrap();
    // No slow run for the commit: the hook does not accept the push (the caller runs the full gate).
    assert!(!super::super::gate_push_started(d.path(), &line));
    crate::ci_runs::slow_record::start(d.path(), sha).unwrap();
    assert!(super::super::gate_push_started(d.path(), &line));
    // A second commit with no run, an unreadable line and an empty push are never accepted.
    let other = "ffffffffffffffffffffffffffffffffffffffff";
    let two = format!("{line}refs/heads/feat/y {other} refs/heads/gate/feat/y/ffffffffffff {zero}\n");
    assert!(!super::super::gate_push_started(d.path(), &two));
    assert!(!super::super::gate_push_started(d.path(), "garbage"));
    assert!(!super::super::gate_push_started(d.path(), ""));
    // The message names a gate ref, not a reservation.
    let gate = super::super::nothing_to_check(&Shape::Gate);
    assert!(
        gate.text.contains("gate ref") && !gate.text.contains("reservations"),
        "{}",
        gate.text
    );
    let reservation = super::super::nothing_to_check(&Shape::Reservation);
    assert!(reservation.text.contains("reservations"));
}
