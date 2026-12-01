//! Reproductions of live losses in Debrief's start-up and restart paths (ADR NEW-owned-records, revision 3, package P1; the
//! first four are the tests of `test/live-loss-repros`, 789cc4a53, with the sweep call changed to the start-up function). Each test states what a live owner needs and fails today when the loss is real; a test that passes says the
//! suspicion does not hold. Tests only: no product code is changed here. Time, ages and process tables are injected, nothing waits
//! (ER-12), every folder is a temp folder with invented data (ER-14).
//!
//! The process ids in a store's name are checked against the real process table by `sweep_scratch`, so the "dead" owner is a pid
//! no OS hands out ([`DEAD`], the same one `engine::tests` uses).

use crate::engine::{reopen_session_store, retire_own_stores, start_up_store_sweep, sweep_scratch, Engine, StoreKind};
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

    let args: Vec<String> = crate::lifecycle::relaunch_args(true, Some(&session))
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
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

    reopen_session_store(&engine, Some(&keep), &dir, 20).expect("reopens main's store");
    let other = crate::engine::local::host().create(&data.0.join("project"), &profile).unwrap();
    engine.replace(other, StoreKind::Project);
    assert!(
        dir.is_dir(),
        "opening another project deleted the store the separate instance reopened"
    );

    reopen_session_store(&engine, Some(&keep), &dir, 20).expect("reopens it again");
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
    reopen_session_store(&engine, Some(&main.keep_source()), &recovered, 30).unwrap();
    assert_eq!(engine.kind(), Some(StoreKind::Scratch));

    let own = root.join("main-20-1");
    drop(crate::engine::local::host().create(&own, &profile).unwrap());
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    let engine = Engine::new(crate::engine::local::host(), root, "main", profile);
    reopen_session_store(&engine, Some(&separate.keep_source()), &own, 20).unwrap();
    assert_eq!(engine.kind(), Some(StoreKind::Scratch), "made by this process");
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
    reopen_session_store(&engine, Some(&separate.keep_source()), &dir, 20).unwrap();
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
    let r = reopen_session_store(&engine, Some(&separate.keep_source()), &dir, 20);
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
    let (own, other) = (root.join("main-20-1"), root.join("main-21-1"));
    for d in [&own, &other] {
        std::fs::create_dir_all(d).unwrap();
    }
    let separate = Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Separate, 20, &only(20, 2_000));
    assert!(separate.retires_own_stores());
    assert_eq!(retire_own_stores(&root, 20), 1);
    assert!(!own.exists() && other.is_dir(), "only the stores of the exiting process go");

    separate.hand_over();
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
    old.hand_over();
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
