use super::*;

/// A second ready-check builds in the build folder the first left in its lane: only a lane's first build is cold.
#[test]
fn a_second_ready_check_reuses_the_build_folder_the_first_left_in_its_lane() {
    let r = repo();
    with_workspace(&r);
    let seen = Mutex::new(Vec::new());
    let rows = Fake(|root: &Path| {
        seen.lock().unwrap().push(root.join("crates/target/debug/warm.rlib").exists());
        put(root, "crates/target/debug/warm.rlib", 16);
        compiles(root)
    });
    check(&r, &["clean"], &rows, 1);
    check(&r, &["clean"], &rows, 1);
    assert_eq!(
        seen.into_inner().unwrap(),
        [false, true],
        "the second run found no build of the first"
    );
}

/// When the lane is done, still under its lock, a build folder over its cap loses its incremental caches first; one under it is left whole.
#[test]
fn a_lane_build_folder_over_its_cap_loses_its_incremental_caches_when_the_lane_is_done() {
    let r = repo();
    with_workspace(&r);
    let rows = Fake(|root: &Path| {
        put(root, "crates/target/debug/incremental/c-1/s.bin", 64 * 1024);
        put(root, "crates/target/debug/kept/c.rlib", 64 * 1024);
        compiles(root)
    });
    let target = lane0(&r).join("crates/target/debug");
    // The lane's gen-check folder (outside the checkout, found by its owner record) holds a workspace folder over the cap too.
    let first = capped(&r, &["clean"], &rows, u64::MAX);
    assert_eq!(first.exit, Exit::Ok, "{}", first.text);
    let gen_ws = r
        .wt_root
        .parent()
        .unwrap()
        .join("gen-check")
        .join(crate::kept_folders::worktree_key(&lane0(&r)))
        .join("crates");
    crate::kept_folders::record_owner(gen_ws.parent().unwrap(), "dev:gen-check", &lane0(&r)).unwrap();
    put(&gen_ws, "debug/incremental/g-1/s.bin", 64 * 1024);
    put(&gen_ws, "debug/kept/g.rlib", 64 * 1024);
    // Positive control: under the cap nothing goes.
    let report = capped(&r, &["clean"], &rows, u64::MAX);
    assert!(target.join("incremental").exists(), "{}", report.text);
    assert!(gen_ws.join("debug/incremental").exists(), "{}", report.text);
    // 100 KiB: over with the incremental caches (128 KiB), under without them (64 KiB).
    let report = capped(&r, &["clean"], &rows, 100 * 1024);
    assert_eq!(report.exit, Exit::Ok, "{}", report.text);
    assert!(
        !target.join("incremental").exists(),
        "the folder over its cap kept its incremental caches"
    );
    assert!(
        target.join("kept/c.rlib").exists(),
        "the cap removed more than the incremental caches"
    );
    assert!(
        !gen_ws.join("debug/incremental").exists() && gen_ws.join("debug/kept/g.rlib").exists(),
        "the lane's gen-check workspace folder was not cut to its cap"
    );
    assert!(lane_is_free(&r, 0), "the lane's lock is held after the run");
}

/// A lane a run holds keeps its folders from every eviction, whatever its worktree's git lock says.
#[test]
fn a_lane_a_run_holds_is_held_for_eviction_whatever_its_git_lock_says() {
    let r = repo();
    check(&r, &["clean"], &Fake(compiles), 1);
    unlock(&r);
    let none: crate::safe_remove::ProcessFolders = Ok(Vec::new());
    // Positive control: unlocked, unheld, nothing working in it: it may lose its folders.
    assert_eq!(crate::worktree::expiry::held_reason(&lane0(&r), &none), None);
    let _holder = match paddock_proc::InstanceLock::claim(&lock_of(&r, 0)).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    };
    let why = crate::worktree::expiry::held_reason(&lane0(&r), &none);
    assert!(why.as_deref().is_some_and(|w| w.contains("ready-check")), "{why:?}");
}
