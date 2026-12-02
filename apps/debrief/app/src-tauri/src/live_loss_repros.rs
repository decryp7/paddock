//! Reproductions of live losses in Debrief's start-up and restart paths (ADR NEW-owned-records, revision 3, package P1; the
//! first four are the tests of `test/live-loss-repros`, 789cc4a53, with the sweep call changed to the start-up function). Each test states what a live owner needs and fails today when the loss is real; a test that passes says the
//! suspicion does not hold. The tests of the fixes that ADR work package made. Time, ages and process tables are injected, nothing waits
//! (ER-12), every folder is a temp folder with invented data (ER-14).
//!
//! The process ids in a store's name are checked against the real process table by `sweep_scratch`, so the "dead" owner is a pid
//! no OS hands out ([`DEAD`], the same one `engine::tests` uses).

use crate::engine::{reopen_session_store, start_up_store_sweep, sweep_scratch, Engine, StoreKind};
use crate::lifecycle::{InstanceScope, Lifecycle, Look, SessionStore};
use crate::test_support::TempDir;
use debrief_core::project::ProjectFile;
use std::path::{Path, PathBuf};

/// A pid no process has: the owner that crashed.
const DEAD: u32 = 4_294_967_294;

/// The process table of a run in which only `pid` lives (started at `at`).
fn only(pid: u32, at: u64) -> impl Fn(u32) -> Look {
    move |p| if p == pid { Look::Started(at) } else { Look::Gone }
}

/// A scratch store folder of the crashed main instance: `<root>/main-<DEAD>-1` with a data file in it.
fn crashed_store(root: &Path) -> PathBuf {
    let dir = root.join(format!("main-{DEAD}-1"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("data.duckdb"), b"invented events").unwrap();
    dir
}

/// An autosaved session of the main window that names `store`.
fn session_naming(store: &Path) -> ProjectFile {
    ProjectFile {
        version: 1,
        name: "main work".into(),
        profile: "name = 'x'".into(),
        store: Some(store.to_string_lossy().into_owned()),
        ..Default::default()
    }
}

/// Case 1a. The main instance crashed with a session that names its scratch store. The user starts Debrief in safe mode (a
/// separate instance: its own `instances/<pid>/` session folder, so an empty keep list) before a normal start. Its start-up sweep
/// (`lib.rs`: `sweep_scratch(&root, &life.session_stores())`, in every instance) reads the same `<data>/stores` folder.
#[test]
fn a_safe_mode_start_after_a_crash_keeps_the_store_the_recovered_session_reopens() {
    let data = TempDir::new("loss-safe-mode-sweep");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    SessionStore::new(data.0.clone()).save("main", &session_naming(&store)).unwrap();
    // No `end()` of the main instance: it crashed.

    let safe = Lifecycle::begin_with(Some(data.0.clone()), true, InstanceScope::Separate, 20, &only(20, 2_000));
    assert!(safe.session_stores().is_empty(), "a separate instance lists only its own sessions");
    start_up_store_sweep(&safe.keep_source(), &root, None);

    // The next normal start still recovers that session and wants its store.
    let normal = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    assert!(
        normal.session_stores().contains(&store),
        "the recovered session names the store (premise of the case)"
    );
    assert!(
        store.is_dir(),
        "the safe-mode start swept the store the main instance's recovered session reopens: {}",
        store.display()
    );
}

/// Case 1b. Main reopened the store of its recovered session (it keeps the dead owner's pid in its name: `Engine::reopen` does
/// not rename it) and has it open. A `--new-instance` start (separate scope, empty keep list) sweeps the same folder.
#[test]
fn a_new_instance_start_does_not_delete_a_recovered_store_main_has_open() {
    let data = TempDir::new("loss-new-instance-sweep");
    let root = data.0.join("stores");
    let dir = root.join(format!("main-{DEAD}-1"));
    let profile = debrief_core::Profile::default_profile();
    let host = crate::engine::local::host();
    drop(host.create(&dir, &profile).expect("a store of the crashed run"));

    let engine = Engine::new(host, root.clone(), "main", profile);
    let open = engine.reopen(&dir, StoreKind::Scratch).expect("main reopens the recovered store");
    assert!(open.store_dir().is_dir());

    let other = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    start_up_store_sweep(&other.keep_source(), &root, None);

    assert!(
        open.store_dir().is_dir(),
        "the new instance's sweep deleted the folder of a store main has open: {}",
        dir.display()
    );
}

/// Case 1c. `restart_app` with a session to reopen: the new process gets `--safe-mode` and the session path (`relaunch_args`), the old
/// process ends, and the new one sweeps with the keep list of its own (empty) session folder while it reopens the session.
#[test]
fn restart_in_safe_mode_with_a_session_keeps_the_store_that_session_reopens() {
    let data = TempDir::new("loss-restart-safe");
    let root = data.0.join("stores");
    let store = crashed_store(&root); // the old process's store; it quit, so its pid is dead now
    let session = SessionStore::new(data.0.clone()).save("main", &session_naming(&store)).unwrap();

    // The arguments the one restart gives the new process (`start_successor`, which `restart_app` and `restart_elevated` use).
    let app = crate::test_support::test_app(None);
    let mut args: Vec<String> = Vec::new();
    crate::lifecycle::start_successor(app.handle(), true, Some(&session), |_, a| {
        args = a.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        Ok(())
    })
    .unwrap();
    let launch = crate::instance::parse_args(args, None);
    assert!(launch.safe_mode && launch.paths.len() == 1, "premise: {launch:?}");
    let reopened = ProjectFile::load(&launch.paths[0]).unwrap().store.map(PathBuf::from).unwrap();

    let new = Lifecycle::begin_with(Some(data.0.clone()), true, InstanceScope::Separate, 20, &only(20, 2_000));
    start_up_store_sweep(&new.keep_source(), &root, None);
    assert!(
        reopened.is_dir(),
        "the restarted safe-mode process swept the store of the session it was started to reopen: {}",
        reopened.display()
    );
}

/// Case 1c, control: the same restart without safe mode is the main instance, whose rotated `recovered/` sessions are its keep
/// list, so the store stays. (Expected to pass: it bounds the loss to the separate-instance scopes.)
#[test]
fn restart_without_safe_mode_with_a_session_keeps_the_store_that_session_reopens() {
    let data = TempDir::new("loss-restart-main");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    SessionStore::new(data.0.clone()).save("main", &session_naming(&store)).unwrap();

    let new = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    start_up_store_sweep(&new.keep_source(), &root, None);
    assert!(store.is_dir(), "the main instance keeps the stores its recovered sessions name");
}

/// The process table of a run in which nothing runs but the asking process.
fn nobody(_: u32) -> bool {
    false
}

/// E13. The store of a recovered session of main (a dead owner's pid in its name), closed by main, is reopened by a separate
/// instance through its own session or an opened project file. When that window then opens another project, or closes, the
/// store is not the instance's to delete: `retire` removed it when the store was opened as `Scratch`.
#[test]
fn a_separate_instance_never_deletes_a_store_it_reopened() {
    let data = TempDir::new("loss-reopen-separate");
    let root = data.0.join("stores");
    let dir = root.join(format!("main-{DEAD}-1"));
    let profile = debrief_core::Profile::default_profile();
    drop(crate::engine::local::host().create(&dir, &profile).expect("main's store, closed"));
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let keep = separate.keep_source();
    let engine = Engine::new(crate::engine::local::host(), root.clone(), "main", profile.clone());

    reopen_session_store(&engine, Some(&keep), &dir).expect("reopens main's store");
    let other = crate::engine::local::host().create(&data.0.join("project"), &profile).unwrap();
    engine.replace(other, StoreKind::Project);
    assert!(
        dir.is_dir(),
        "opening another project deleted the store the separate instance reopened"
    );

    reopen_session_store(&engine, Some(&keep), &dir).expect("reopens it again");
    engine.shutdown(false);
    assert!(dir.is_dir(), "closing the window deleted the store the separate instance reopened");
}

/// The main instance still owns its recovered store: closing its window removes it (the scratch behaviour, unchanged), and a
/// separate instance's own store (its own pid in the name) is scratch too.
#[test]
fn the_main_instance_and_the_owner_still_delete_their_scratch_store() {
    let data = TempDir::new("loss-reopen-main");
    let root = data.0.join("stores");
    let profile = debrief_core::Profile::default_profile();
    let recovered = root.join(format!("main-{DEAD}-1"));
    drop(crate::engine::local::host().create(&recovered, &profile).unwrap());
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    let engine = Engine::new(crate::engine::local::host(), root.clone(), "main", profile.clone());
    reopen_session_store(&engine, Some(&main.keep_source()), &recovered).unwrap();
    assert_eq!(engine.kind(), Some(StoreKind::Scratch));

    // A separate instance's own store: made by its engine, so it is scratch for it.
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let engine = Engine::new(crate::engine::local::host(), root, "main", profile);
    let own = engine.store().unwrap().store_dir();
    engine.shutdown(true);
    assert!(engine.made().contains(&own));
    reopen_session_store(&engine, Some(&separate.keep_source()), &own).unwrap();
    assert_eq!(engine.kind(), Some(StoreKind::Scratch), "made by this process");
}

/// Finding 2 (review of the sweep branch): a pid in a folder's name is not ownership. The crashed main instance's store carries
/// the pid this separate instance got (a reused pid): it is not this process's, so it is opened as a project, adopted, and
/// neither `retire` nor the clean exit deletes it.
#[test]
fn a_store_with_this_processs_pid_in_its_name_that_it_did_not_make_is_not_its_own() {
    let data = TempDir::new("loss-reused-pid");
    let root = data.0.join("stores");
    let profile = debrief_core::Profile::default_profile();
    let crashed = root.join(format!("main-{}-1", std::process::id()));
    drop(crate::engine::local::host().create(&crashed, &profile).unwrap());
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let engine = Engine::new(crate::engine::local::host(), root.clone(), "main", profile.clone());
    assert!(!engine.made().contains(&crashed));

    reopen_session_store(&engine, Some(&separate.keep_source()), &crashed).unwrap();
    assert_eq!(engine.kind(), Some(StoreKind::Project), "not made here: never scratch");
    let other = crate::engine::local::host().create(&data.0.join("project"), &profile).unwrap();
    engine.replace(other, StoreKind::Project);
    assert!(crashed.is_dir(), "replacing the store deleted a folder this process did not make");

    // A new store never takes the name of a folder that exists, and the clean exit removes only what was made here.
    let fresh = Engine::new(crate::engine::local::host(), root, "main", profile);
    let made = fresh.store().unwrap().store_dir();
    assert_ne!(made, crashed);
    assert!(fresh.made().contains(&made));
    fresh.shutdown(true);
    assert_eq!(fresh.made().retire(), 1);
    assert!(!made.exists() && crashed.is_dir(), "the exit removed {}", crashed.display());
}

/// Finding 8: another spelling of the stores folder (a link) is the same place: a separate instance that reopens a store through
/// it adopts it just the same.
#[cfg(unix)]
#[test]
fn a_store_reached_through_a_link_is_adopted_all_the_same() {
    let data = TempDir::new("loss-linked-root");
    let root = data.0.join("stores");
    let profile = debrief_core::Profile::default_profile();
    let dir = root.join(format!("main-{DEAD}-1"));
    drop(crate::engine::local::host().create(&dir, &profile).unwrap());
    let link = data.0.join("linked");
    std::os::unix::fs::symlink(&data.0, &link).unwrap();
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let engine = Engine::new(crate::engine::local::host(), root, "main", profile);
    let through = link.join("stores").join(format!("main-{DEAD}-1"));
    reopen_session_store(&engine, Some(&separate.keep_source()), &through).unwrap();
    let adopted = std::fs::read_to_string(data.0.join("instances").join("20").join("adopted-stores")).unwrap();
    assert!(adopted.contains(&*through.to_string_lossy()), "{adopted}");
    assert_eq!(engine.kind(), Some(StoreKind::Project));
}

/// A store host that checks, when the store is opened, that the adoption is already on disk.
struct CheckingHost {
    inner: std::sync::Arc<dyn crate::engine::StoreHost>,
    adopted: PathBuf,
    on_disk_at_open: std::sync::atomic::AtomicBool,
}

impl crate::engine::StoreHost for CheckingHost {
    fn create(&self, dir: &Path, profile: &debrief_core::Profile) -> debrief_core::ports::StoreResult<crate::engine::SharedStore> {
        self.inner.create(dir, profile)
    }
    fn open(&self, dir: &Path, profile: &debrief_core::Profile) -> debrief_core::ports::StoreResult<crate::engine::SharedStore> {
        let text = std::fs::read_to_string(&self.adopted).unwrap_or_default();
        self.on_disk_at_open
            .store(text.lines().any(|l| Path::new(l) == dir), std::sync::atomic::Ordering::SeqCst);
        self.inner.open(dir, profile)
    }
    fn open_project(
        &self,
        path: &Path,
        dest_root: &Path,
        profile: &debrief_core::Profile,
    ) -> debrief_core::ports::StoreResult<(crate::engine::SharedStore, debrief_core::package::ProjectManifest)> {
        self.inner.open_project(path, dest_root, profile)
    }
}

/// The adoption is written before the store is opened: a sweep of the main instance between the two would otherwise find
/// no session naming it.
#[test]
fn the_adoption_is_on_disk_when_reopen_is_called() {
    let data = TempDir::new("loss-adopt-first");
    let root = data.0.join("stores");
    let dir = root.join(format!("main-{DEAD}-1"));
    let profile = debrief_core::Profile::default_profile();
    drop(crate::engine::local::host().create(&dir, &profile).unwrap());
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let host = std::sync::Arc::new(CheckingHost {
        inner: crate::engine::local::host(),
        adopted: data.0.join("instances").join("20").join("adopted-stores"),
        on_disk_at_open: false.into(),
    });
    let engine = Engine::new(host.clone(), root, "main", profile);
    reopen_session_store(&engine, Some(&separate.keep_source()), &dir).unwrap();
    assert!(
        host.on_disk_at_open.load(std::sync::atomic::Ordering::SeqCst),
        "the store was opened before its adoption was written"
    );
}

/// When the adoption cannot be written the store is not opened (the session's files are imported instead).
#[test]
fn a_failed_adoption_write_imports() {
    let data = TempDir::new("loss-adopt-fails");
    let root = data.0.join("stores");
    let dir = root.join(format!("main-{DEAD}-1"));
    let profile = debrief_core::Profile::default_profile();
    drop(crate::engine::local::host().create(&dir, &profile).unwrap());
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    // The instance's folder is replaced by a file: nothing can be written in it.
    std::fs::remove_dir_all(data.0.join("instances").join("20")).unwrap();
    std::fs::write(data.0.join("instances").join("20"), b"in the way").unwrap();
    let engine = Engine::new(crate::engine::local::host(), root, "main", profile);
    let r = reopen_session_store(&engine, Some(&separate.keep_source()), &dir);
    assert!(
        r.is_err() && engine.opened().is_none(),
        "the store was opened without its adoption on disk"
    );
}

/// The adopted store, named in the file the instance wrote, is in main's keep set even before the instance's first autosave,
/// and the main instance's start-up sweep keeps it.
#[test]
fn main_keeps_the_store_a_live_separate_instance_adopted_before_its_first_autosave() {
    let data = TempDir::new("loss-adopted-kept");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    separate.keep_source().adopt_store(&store).unwrap();
    let table = |p: u32| if p == 20 || p == 30 { Look::Started(2_000) } else { Look::Gone };
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &table);
    start_up_store_sweep(&main.keep_source(), &root, None);
    assert!(store.is_dir(), "main's sweep removed the store the live separate instance adopted");
}

/// The union: a store only a separate instance's session names (not main's) stays.
#[test]
fn main_keeps_a_store_only_a_separate_session_names() {
    let data = TempDir::new("loss-union-store");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    SessionStore::new(data.0.join("instances").join("20"))
        .save("main", &session_naming(&store))
        .unwrap();
    let table = |p: u32| if p == 20 || p == 30 { Look::Started(2_000) } else { Look::Gone };
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &table);
    assert_eq!(main.keep_source().stores().unwrap(), vec![store.clone()]);
    start_up_store_sweep(&main.keep_source(), &root, None);
    assert!(store.is_dir(), "the store a live separate instance's session names was swept");
}

/// A session saved while the sweep runs: the keep set is read again before each removal, so of two orphans the one that gets
/// named after the first removal stays.
#[test]
fn a_session_saved_during_the_sweep_keeps_its_store() {
    let data = TempDir::new("loss-saved-during-sweep");
    let root = data.0.join("stores");
    let (a, b) = (root.join(format!("w-{DEAD}-1")), root.join(format!("w-{DEAD}-2")));
    for d in [&a, &b] {
        std::fs::create_dir_all(d).unwrap();
    }
    // Whichever folder is removed first, the other one is named by a session by the time it is looked at.
    let keep = || {
        let left: Vec<PathBuf> = [&a, &b].into_iter().filter(|d| d.is_dir()).cloned().collect();
        Some(if left.len() == 1 { left } else { Vec::new() })
    };
    sweep_scratch(&root, &keep, 1, &nobody);
    assert_eq!(
        [&a, &b].into_iter().filter(|d| d.is_dir()).count(),
        1,
        "the keep set was read once, before every removal"
    );
}

/// An unknown keep set stops the sweep: nothing is removed on a guess.
#[test]
fn a_keep_set_that_is_not_known_sweeps_nothing() {
    let data = TempDir::new("loss-unknown-keep");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    sweep_scratch(&root, &|| None, 1, &nobody);
    assert!(store.is_dir());
}

/// The sweep's own-pid exception: a store this process made stays when the process table says nobody runs (its first window
/// may create one while the sweep thread looks), and a store of a dead owner goes.
#[test]
fn a_store_of_this_process_stays_whatever_the_process_table_says() {
    let data = TempDir::new("loss-own-pid");
    let root = data.0.join("stores");
    let (mine, dead) = (root.join("main-77-1"), crashed_store(&root));
    std::fs::create_dir_all(&mine).unwrap();
    sweep_scratch(&root, &|| Some(Vec::new()), 77, &nobody);
    assert!(mine.is_dir(), "the process's own store was swept");
    assert!(!dead.exists(), "a dead owner's store stays");
}

/// A clean exit of a separate instance removes the scratch stores it made (and no one else's); one that handed a session over
/// to its successor keeps them.
#[test]
fn a_clean_exit_of_a_separate_instance_retires_its_own_scratch_stores_unless_it_handed_a_session_over() {
    let data = TempDir::new("loss-retire-own");
    let root = data.0.join("stores");
    let other = root.join("main-21-1");
    std::fs::create_dir_all(&other).unwrap();
    let profile = debrief_core::Profile::default_profile();
    let engine = Engine::new(crate::engine::local::host(), root, "main", profile);
    let own = engine.store().unwrap().store_dir();
    engine.shutdown(true);
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    assert!(separate.retires_own_stores());
    assert_eq!(engine.made().retire(), 1);
    assert!(!own.exists() && other.is_dir(), "only the stores this process made go");

    separate.hand_over().unwrap();
    assert!(
        !separate.retires_own_stores(),
        "a restart with a session keeps the stores it reopens"
    );
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    assert!(
        !main.retires_own_stores(),
        "the main instance leaves its stores to the session restore"
    );
}

/// A restart with a session from a separate instance (`lifecycle.service.ts` `restartKeepingSession`): the new process opens the
/// session file from the old one's folder maybe after the old one ended. `end()` must not remove it then.
#[test]
fn a_restart_with_a_session_from_a_separate_instance_leaves_the_session_for_the_new_process() {
    let data = TempDir::new("loss-restart-session-folder");
    let store = crashed_store(&data.0.join("stores"));
    let old = Lifecycle::begin_with(Some(data.0.clone()), true, InstanceScope::Separate, 20, &only(20, 2_000));
    let session = SessionStore::new(data.0.join("instances").join("20"))
        .save("main", &session_naming(&store))
        .unwrap();
    old.hand_over().unwrap();
    old.end();
    assert!(
        session.is_file(),
        "the old instance's end removed the session the new process was started to open"
    );

    // Without a hand-over the folder goes as before.
    let plain = Lifecycle::begin_with(Some(data.0.clone()), true, InstanceScope::Separate, 21, &only(21, 2_100));
    let own = data.0.join("instances").join("21");
    assert!(own.is_dir());
    plain.end();
    assert!(!own.exists());
}

/// Finding 1 (review of the sweep branch): the successor of a restart starts after the old process ended, so the old process's
/// pid is gone at its `begin` (which prunes) and, as main, at its sweep. The session, and the store it names, stay, whichever
/// scope the successor has and whichever start comes between.
#[test]
fn the_successor_of_a_restart_keeps_the_handed_over_session_and_its_store_in_both_scopes() {
    for (scope, pid) in [(InstanceScope::Main, 30), (InstanceScope::Separate, 31)] {
        let data = TempDir::new("loss-successor");
        let root = data.0.join("stores");
        let store = crashed_store(&root);
        let old = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
        let session = SessionStore::new(data.0.join("instances").join("20"))
            .save("main", &session_naming(&store))
            .unwrap();
        old.hand_over().unwrap();
        old.end();

        // Pid 20 is gone now. A third start comes in between, then the successor.
        let third = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 40, &only(40, 2_500));
        start_up_store_sweep(&third.keep_source(), &root, None);
        let successor = Lifecycle::begin_with(Some(data.0.clone()), false, scope, pid, &only(pid, 3_000));
        start_up_store_sweep(&successor.keep_source(), &root, None);
        assert!(
            session.is_file(),
            "{scope:?}: a start removed the session the successor was started to open"
        );
        assert!(store.is_dir(), "{scope:?}: a sweep removed the store that session names");
    }
}

/// The hand-over is bounded: the clock is passed in, a folder handed over more than a day before goes, a younger one stays,
/// a stamp that is garbled or far in the future holds nothing.
#[test]
fn a_hand_over_holds_the_folder_for_a_day_only() {
    use std::time::{Duration, SystemTime};
    let data = TempDir::new("loss-hand-over-age");
    let old = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    old.hand_over().unwrap();
    old.end();
    let folder = data.0.join("instances").join("20");
    let gone = |_: u32| Look::Gone;
    let now = SystemTime::now();
    assert_eq!(
        crate::lifecycle::prune_instances_at(&data.0, 99, &gone, now + Duration::from_secs(23 * 3600)),
        0
    );
    assert!(folder.is_dir(), "kept inside the bound");
    assert_eq!(
        crate::lifecycle::prune_instances_at(&data.0, 99, &gone, now + Duration::from_secs(25 * 3600)),
        1
    );
    assert!(!folder.exists(), "pruned after the bound");

    for stamp in ["not a number", "99999999999999999"] {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("handed-over"), stamp).unwrap();
        assert_eq!(crate::lifecycle::prune_instances_at(&data.0, 99, &gone, now), 1, "{stamp}");
    }
}

/// A failed hand-over write stops the restart (`Err`), and cancelling one puts the instance back as it was.
#[test]
fn a_hand_over_that_cannot_be_written_is_an_error_and_a_cancelled_one_is_undone() {
    let data = TempDir::new("loss-hand-over-write");
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let folder = data.0.join("instances").join("20");
    separate.hand_over().unwrap();
    assert!(folder.join("handed-over").is_file() && !separate.retires_own_stores());
    separate.cancel_hand_over();
    assert!(
        !folder.join("handed-over").exists() && separate.retires_own_stores(),
        "cancel restores the exit"
    );
    separate.end();
    assert!(!folder.exists(), "after a cancel the quit removes the folder as usual");

    let blocked = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 21, &only(21, 2_100));
    std::fs::remove_dir_all(data.0.join("instances").join("21")).unwrap();
    std::fs::write(data.0.join("instances").join("21"), b"in the way").unwrap();
    assert!(blocked.hand_over().is_err());
    assert!(blocked.retires_own_stores(), "a failed hand-over leaves the flag unset");
}

/// The sweep's alive check: a store of a live other instance stays, one of a dead owner goes.
#[test]
fn the_sweep_keeps_the_stores_of_a_live_other_instance() {
    let data = TempDir::new("loss-sweep-alive");
    let root = data.0.join("stores");
    let (live, dead) = (root.join("main-20-1"), root.join("main-21-1"));
    for d in [&live, &dead] {
        std::fs::create_dir_all(d).unwrap();
    }
    sweep_scratch(&root, &|| Some(Vec::new()), 99, &|pid| pid == 20);
    assert!(live.is_dir(), "the sweep removed the store of a live instance");
    assert!(!dead.exists());
}

/// Finding 4: a half-written session of the main instance's own (a crash during an autosave) is not "names nothing": the keep
/// set is not known, and the sweep removes nothing. The same for a sessions folder that cannot be listed.
#[test]
fn an_own_session_that_cannot_be_read_stops_the_sweep() {
    let data = TempDir::new("loss-own-unreadable");
    let root = data.0.join("stores");
    let store = crashed_store(&root);
    let session = SessionStore::new(data.0.clone()).save("main", &session_naming(&store)).unwrap();
    std::fs::write(&session, b"{ \"version\": 1, \"na").unwrap();
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    assert_eq!(main.keep_source().stores(), None);
    start_up_store_sweep(&main.keep_source(), &root, None);
    assert!(store.is_dir(), "main swept the store after exactly the crash recovery is for");
}

#[cfg(unix)]
#[test]
fn an_own_sessions_folder_that_cannot_be_listed_is_not_known() {
    use std::os::unix::fs::PermissionsExt;
    let data = TempDir::new("loss-own-unlistable");
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    let sessions = data.0.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
    let listable = std::fs::read_dir(&sessions).is_ok(); // true when running as root
    let stores = main.keep_source().stores();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !listable {
        assert_eq!(stores, None, "an unlistable sessions folder read as an empty keep set");
    }
}

/// A session without its `session.json` folder entry or a missing folder is empty, not an error.
#[test]
fn missing_session_folders_are_an_empty_listing() {
    let data = TempDir::new("loss-no-sessions");
    assert!(SessionStore::new(data.0.join("nothing")).all_files().unwrap().is_empty());
}

/// Review finding 5: a performance capture a session has open is named by it like a source.
#[test]
fn a_session_names_the_captures_its_profiling_state_has_open() {
    let data = TempDir::new("loss-captures");
    let capture = data.0.join("bundles").join("held").join("trace.json");
    let mut project = session_naming(&data.0.join("stores").join("x"));
    project.ui = serde_json::json!({"profiling": {"captures": [capture], "profile": capture}});
    SessionStore::new(data.0.clone()).save("main", &project).unwrap();
    let main = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &only(30, 3_000));
    assert_eq!(main.keep_source().sources().unwrap(), vec![capture]);
}

/// Delta review D5, N5: a store whose place cannot be told (the folder cannot be resolved) is adopted all the same: the record
/// is written before the open, which then fails because there is no store.
#[test]
fn a_store_whose_place_cannot_be_told_is_adopted_before_the_open_fails() {
    let data = TempDir::new("loss-adopt-unresolved");
    let root = data.0.join("stores");
    let missing = root.join(format!("main-{DEAD}-9"));
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let engine = Engine::new(crate::engine::local::host(), root, "main", debrief_core::Profile::default_profile());
    assert!(
        reopen_session_store(&engine, Some(&separate.keep_source()), &missing).is_err(),
        "premise: no store there"
    );
    let adopted = std::fs::read_to_string(data.0.join("instances").join("20").join("adopted-stores")).unwrap_or_default();
    assert!(adopted.contains(&*missing.to_string_lossy()), "not adopted: {adopted:?}");
}

/// D5, N7: a session file whose entry cannot be read is an error, never "no session" (the keep set is built from the list).
#[cfg(unix)]
#[test]
fn a_session_entry_that_cannot_be_read_is_an_error_not_an_empty_list() {
    use std::os::unix::fs::PermissionsExt;
    let data = TempDir::new("loss-entry-unreadable");
    let store = SessionStore::new(data.0.clone());
    let window = data.0.join("sessions").join("w-1");
    std::fs::create_dir_all(&window).unwrap();
    std::fs::write(window.join("last-session.debriefproj"), "{}").unwrap();
    std::fs::set_permissions(&window, std::fs::Permissions::from_mode(0o000)).unwrap();
    let probe = std::fs::metadata(window.join("last-session.debriefproj"));
    let listed = store.all_files();
    std::fs::set_permissions(&window, std::fs::Permissions::from_mode(0o755)).unwrap();
    if probe.is_err() {
        assert!(listed.is_err(), "an unreadable entry was listed as no session: {listed:?}");
    }
}

/// Delta review D1: a stores folder that cannot be looked at (a file where it belongs, or one that cannot be searched) ends in
/// an error the first time a window asks for its store; the name search does not loop on it, with the slot locked.
fn store_of_a_window_ends_within(root: PathBuf) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let engine = Engine::new(crate::engine::local::host(), root, "main", debrief_core::Profile::default_profile());
        let failed = engine.store().is_err();
        // The name that could not be checked is returned, not recorded as made here.
        let _ = tx.send(failed && engine.made().is_empty());
    });
    rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap_or(false)
}

#[test]
fn a_stores_folder_that_is_a_file_ends_in_an_error_not_a_loop() {
    let data = TempDir::new("loss-stores-file");
    std::fs::write(data.0.join("stores"), b"in the way").unwrap();
    assert!(store_of_a_window_ends_within(data.0.join("stores")), "no error within the bound");
}

#[cfg(unix)]
#[test]
fn a_stores_folder_that_cannot_be_searched_ends_in_an_error_not_a_loop() {
    use std::os::unix::fs::PermissionsExt;
    let data = TempDir::new("loss-stores-mode0");
    let root = data.0.join("stores");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    let searchable = std::fs::metadata(root.join("x")).is_ok() || std::fs::read_dir(&root).is_ok(); // true as root
    let ended = store_of_a_window_ends_within(root.clone());
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !searchable {
        assert!(ended, "no error within the bound");
    }
}
