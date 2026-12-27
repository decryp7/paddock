use super::*;

/// No ref moves, only lane folders are made, and every lock is free again on every way out: ok, conflict, red, rows that cannot look,
/// rows that panic.
#[test]
fn lanes_are_the_only_folders_no_ref_moves_and_every_lock_is_free_after_every_path() {
    let r = repo();
    let before = r.refs();
    let cases: [(&str, &(dyn StaticGates + Sync)); 5] = [
        ("clean", &Fake(compiles)),
        ("conflict", &Fake(compiles)),
        ("broken", &Fake(compiles)),
        ("clean", &Fake(|_: &Path| Err("no tool".to_string()))),
        (
            "clean",
            &Fake(|_: &Path| -> Result<GateRun, String> { panic!("a bug in the rows") }),
        ),
    ];
    for (name, rows) in cases {
        let (report, _) = check(&r, &[name], rows, 1);
        let (listed, folders) = r.left_behind();
        assert_eq!(
            (listed, folders.as_slice()),
            (2, &["ready-check-lane-0".to_string()][..]),
            "after {name}: {}",
            report.text
        );
        assert_eq!(r.refs(), before, "after {name}");
        assert!(lane_is_free(&r, 0), "the lane's lock is held after {name}");
    }
    // The panic is that branch's `not measured`, with its cause; the command goes on with the next branch in the same lane.
    let (report, _) = check(
        &r,
        &["clean", "broken"],
        &Fake(|_: &Path| -> Result<GateRun, String> { panic!("a bug in the rows") }),
        1,
    );
    assert!(
        flat(&report.text).contains("clean not measured: the check of this branch stopped on a bug of the tool: a bug in the rows"),
        "{}",
        report.text
    );
    assert!(
        flat(&report.text).contains("broken not measured: the check of this branch stopped"),
        "{}",
        report.text
    );
}

/// Nothing of the previous branch is in the next one: the file the first branch added (tracked, merged) and the file its rows left
/// (untracked, a nested repository too) are gone when the second branch starts in the same lane.
#[test]
fn no_state_of_the_previous_branch_leaks_into_the_next() {
    let r = repo();
    let seen = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        let has = |f: &str| root.join(f).try_exists().unwrap();
        seen.lock()
            .unwrap()
            .push((has("clean.txt"), has("uses.txt"), has("leak.txt"), has("nested")));
        std::fs::write(root.join("leak.txt"), "x").unwrap();
        std::fs::create_dir(root.join("nested")).unwrap();
        git(&root.join("nested"), &["init", "-q"]);
        compiles(root)
    });
    // `clean` adds clean.txt; `broken` adds uses.txt (needs gone.txt, so it is red, but only the starting state matters here).
    let (report, _) = check(&r, &["clean", "broken"], &rows, 1);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    let seen = seen.into_inner().unwrap();
    // First branch: its own file only. Second: its own file only, none of the first's, no leftover of the rows.
    assert_eq!(seen, [(true, false, false, false), (false, true, false, false)], "{}", report.text);
}

/// The lane is held under its lock for the whole use, a held lane is skipped, and a lane whose holder is gone (the kernel drops a
/// dead holder's lock, `paddock_proc::InstanceLock`) is taken over and its worktree reused, not made again.
#[test]
fn a_lane_is_locked_while_in_use_skipped_when_held_and_taken_over_when_its_holder_is_gone() {
    let r = repo();
    // While the rows run, a second claim of the lane in use is refused.
    let held_during = Mutex::new(None);
    let rows = Fake(|root: &Path| {
        *held_during.lock().unwrap() = Some(lane_is_free(&r, 0));
        assert!(root.ends_with("ready-check-lane-0"), "{}", root.display());
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    assert_eq!(
        held_during.into_inner().unwrap(),
        Some(false),
        "the lane's lock was free while its rows ran"
    );
    assert!(lane_is_free(&r, 0), "and free again after");
    // A live holder of lane 0 (another run): this run uses lane 1.
    let holder = match paddock_proc::InstanceLock::claim(&lock_of(&r, 0)).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    };
    let used = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        used.lock().unwrap().push(root.file_name().unwrap().to_string_lossy().into_owned());
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    assert_eq!(used.lock().unwrap().as_slice(), ["ready-check-lane-1"]);
    // The holder ends (the kernel frees its lock): the next run takes lane 0 over, with the worktree it already has.
    drop(holder);
    let before = r.left_behind();
    used.lock().unwrap().clear();
    let (report, _) = check(&r, &["clean"], &rows, 1);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(used.lock().unwrap().as_slice(), ["ready-check-lane-0"]);
    assert_eq!(r.left_behind(), before, "no new folder: the lane was reused");
}

/// A run that was killed leaves its lanes; the next run uses them and makes no new leftover.
///
/// How many lanes a run makes is the number of lanes it holds at once, which depends on how its threads interleave (a thread that
/// starts late may take a lane an early one already freed): one to three for three branches, and a later run that overlaps more may
/// rightly make one more. So the first run here holds all three lanes at the same time (each stand-in row waits for the other two to
/// arrive, no timing assumed, ER-12): it leaves exactly lanes 0 to 2, and the second run, however its threads interleave, can only
/// take those.
#[test]
fn a_second_run_reuses_the_lanes_of_the_first_and_makes_no_new_folder() {
    let r = repo();
    let meet = Meet::new();
    let together = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(3);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lanes never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean", "clean"], &together, 3);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(
        meet.peak.load(Ordering::SeqCst),
        3,
        "the three lanes were never inside the rows together"
    );
    let first = r.left_behind().1;
    assert_eq!(first.len(), 3, "{first:?}");
    check(&r, &["clean", "broken", "conflict"], &Fake(compiles), 3);
    let second = r.left_behind().1;
    assert!(
        second.iter().all(|f| first.contains(f)) && second.len() == first.len(),
        "a new folder was made: {first:?} then {second:?}"
    );
}

/// The interleaving the old assertion ("a second run makes no new folder") got wrong under load, made explicit: a first run that held one
/// lane at a time leaves lane 0 only; a second run that holds three at once reuses lane 0 and makes exactly the two it lacks, never a
/// second folder for a lane that exists and never more than the limit.
#[test]
fn a_run_that_holds_more_lanes_at_once_than_the_earlier_one_makes_only_the_missing_lanes() {
    let r = repo();
    check(&r, &["clean", "clean", "clean"], &Fake(compiles), 1);
    assert_eq!(r.left_behind().1, [scratch::lane_name(0)], "one lane at a time leaves one lane");
    let meet = Meet::new();
    let together = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(3);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lanes never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean", "clean"], &together, 3);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    let mut after = r.left_behind().1;
    after.sort();
    assert_eq!(after, [scratch::lane_name(0), scratch::lane_name(1), scratch::lane_name(2)]);
}

/// With every lane held by other runs nothing is measured, and the verdict says why (never a pass).
#[test]
fn with_every_lane_held_nothing_is_measured_and_the_run_says_why() {
    let r = repo();
    let _held: Vec<_> = (0..MAX_LANES)
        .map(|k| match paddock_proc::InstanceLock::claim(&lock_of(&r, k)).unwrap() {
            paddock_proc::Claim::Acquired(l) => l,
            other => panic!("{other:?}"),
        })
        .collect();
    let (report, _) = check(&r, &["clean"], &Fake(compiles), 2);
    assert_eq!(report.exit, Exit::NotMeasured, "{}", report.text);
    assert!(
        report
            .text
            .contains("every one of the 4 lanes is held by another `merge ready-check` run"),
        "{}",
        report.text
    );
}

/// The interleaving that made the lane test wait for its whole deadline under load, made explicit and single-threaded: the second lane
/// arrives, the first sees both and leaves, and only then does the second look. It must still see that both arrived.
#[test]
fn a_late_lane_still_sees_the_lane_that_already_left() {
    let m = Meet::new();
    m.arrive();
    m.arrive();
    assert!(m.all_here(2));
    m.leave();
    assert!(m.all_here(2), "the second lane would wait for a partner that is gone");
    m.leave();
}

/// The lanes really run side by side: two stand-ins that each wait for the other can only finish when two lanes run at once. No timing
/// is assumed (ER-12): the wait ends on the other lane's arrival, and its deadline only detects a hang.
#[test]
fn branches_run_in_parallel_lanes_up_to_the_limit() {
    let r = repo();
    let meet = Meet::new();
    let rows = Fake(|root: &Path| {
        meet.arrive();
        let met = meet.all_here(2);
        let done = if met {
            compiles(root)
        } else {
            Err("the other lane never arrived".into())
        };
        meet.leave();
        done
    });
    let (report, _) = check(&r, &["clean", "clean"], &rows, 2);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert_eq!(meet.peak.load(Ordering::SeqCst), 2, "two lanes were never inside the rows together");
    // With one lane the branches go one after the other.
    let inside = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let counting = Fake(|root: &Path| {
        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        let done = compiles(root);
        inside.fetch_sub(1, Ordering::SeqCst);
        done
    });
    let (_, _) = check(&r, &["clean", "clean", "clean"], &counting, 1);
    assert_eq!(peak.load(Ordering::SeqCst), 1);
}

/// Budget (rule 85): the refs and the base are read once however many branches there are, and each branch costs a fixed number of git
/// starts of its own: N branches cost `shared + N * K`, never N reads of the refs. The first version looked each branch up with its own
/// `git rev-parse`; this pins the shared reads at 2 (the base, the refs) and a branch at 6 (merge, MERGE_HEAD, commit, merge-base, then
/// the lane's reset and clean; a conflict: merge, diff, reset, clean = 4).
#[test]
fn the_git_starts_do_not_grow_with_the_number_of_branches_beyond_a_fixed_cost_each() {
    const SHARED: usize = 2;
    const PER_MERGED_BRANCH: usize = 4 + 2;
    const PER_CONFLICTED_BRANCH: usize = 2 + 2;
    let r = repo();
    for n in [2, 8] {
        let names: Vec<&str> = std::iter::repeat_n("clean", n).collect();
        let (_, spawns) = check(&r, &names, &Fake(compiles), 4);
        assert_eq!(spawns.shared, SHARED, "{n} branches: {spawns:?}");
        assert_eq!(spawns.per_branch, vec![PER_MERGED_BRANCH; n], "{n} branches: {spawns:?}");
    }
    let (_, spawns) = check(&r, &["conflict", "clean"], &Fake(compiles), 2);
    assert_eq!(spawns.per_branch, [PER_CONFLICTED_BRANCH, PER_MERGED_BRANCH], "{spawns:?}");
}

#[test]
fn a_list_file_gives_the_first_word_of_each_line_and_skips_comments_and_blanks() {
    let text = "# the queue\nfix/a c054e61a behind:122 trial of fix/a: run 9675 is red\n\n  fix/b  \nrefactor/c 98692e028\n";
    assert_eq!(parse_list(text), ["fix/a", "fix/b", "refactor/c"]);
}

/// A stop request ends the command with exit 130 and reaches no branch it had not started.
#[test]
fn a_stop_request_is_interrupted_and_starts_no_new_branch() {
    let r = repo();
    let names: Vec<String> = ["clean", "broken"].iter().map(|s| (*s).to_string()).collect();
    let stop = AtomicBool::new(true);
    let (report, spawns) = run(
        Some(r.path()),
        &names,
        "origin/main",
        &Fake(compiles),
        &NoRelease,
        &NoRegister,
        2,
        &stop,
    )
    .unwrap();
    assert_eq!(report.exit, Exit::Interrupted, "{}", report.text);
    assert_eq!(spawns.per_branch, [0, 0]);
    assert!(r.left_behind().1.iter().all(|f| f.starts_with("ready-check-lane-")));
}

/// Build folders that cannot be looked for (a name with a zero byte, for root too) are not none: the lane's log says that they were not cut.
#[test]
fn build_folders_that_cannot_be_looked_for_are_named() {
    let said = scratch::cap_builds_of(Path::new("a\0b"), 0, None);
    assert_eq!(said.len(), 3, "crates, tools and apps: {said:?}");
    assert!(
        said.iter()
            .all(|l| l.starts_with("::warning::") && l.contains("is not cut to its cap")),
        "{said:?}"
    );
}

/// A file beside the workspaces has no build folder, and nobody is told to give rights for it.
#[test]
fn a_file_beside_the_workspaces_is_no_folder_that_could_not_be_read() {
    let lane = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(lane.path().join("tools/dev/target")).unwrap();
    std::fs::write(lane.path().join("tools/dev/Cargo.toml"), "").unwrap();
    std::fs::write(lane.path().join("tools/mac-runner-move.sh"), "").unwrap();
    let found = crate::kept_folders::lanes::build_folders(lane.path());
    assert_eq!(found.folders, [lane.path().join("tools/dev/target")]);
    assert!(found.unread.is_empty(), "{:?}", found.unread);
}
