use super::*;
use crate::storage::model::Kind;
#[cfg(not(target_os = "macos"))]
use crate::storage::walk::tests::{hold, release};
use crate::storage::walk::tests::{link_dir, write, write_too_deep};
use crate::test_support::TempDir;
use std::time::Duration;

/// The file name of an autosaved session (`lifecycle`).
const SESSION_FILE: &str = "last-session.debriefproj";

/// Sets a file's modification time.
/// Who may remove a session is not the plan's to say: `lifecycle::keep` has those tests.
fn unguarded(_: CategoryId, _: &Path, remove: &mut dyn FnMut()) -> Result<(), String> {
    remove();
    Ok(())
}

fn touch(path: &Path, t: SystemTime) {
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(t).unwrap();
}

/// A file written before (`old`) or during this run.
fn file_at(path: &Path, bytes: usize, t: SystemTime) {
    write(path, bytes);
    touch(path, t);
}

struct Clock {
    start: SystemTime,
    old: SystemTime,
    new: SystemTime,
}

fn clock() -> Clock {
    let start = SystemTime::now();
    Clock {
        start,
        old: start - Duration::from_secs(3600),
        new: start + Duration::from_secs(60),
    }
}

fn folders(d: &Path, start: Option<SystemTime>) -> Folders {
    Folders {
        bundles: Some(d.join("tmp").join("debrief-bundles")),
        webview: Some(d.join("local")),
        data: Some(d.join("data")),
        log: Some(d.join("logs")),
        active_log: Some(d.join("logs").join("debrief.2026-10-18.log")),
        session_start: start,
        main_instance: Some(true),
        waiting_sessions: Ok(Vec::new().into()),
        bundle_sources: Ok(Vec::new().into()),
    }
}

/// The bundle folder `name` was last marked as in use at `when`.
fn marked(root: &Path, name: &str, when: SystemTime) {
    crate::app_dirs::set_folder_mtime(&root.join(name), when).unwrap();
}

fn find(cats: &[Category], id: CategoryId) -> &Category {
    cats.iter().find(|c| c.id == id).unwrap()
}

fn clear_one(f: &Folders, id: CategoryId) -> CategoryClearResult {
    let cats = categories(f);
    clear(find(&cats, id), &AtomicBool::new(false), &mut |_| {}, &unguarded)
}

#[test]
fn every_category_resolves_from_the_app_folders() {
    let d = TempDir::new("storage-plan-folders");
    let f = folders(&d.0, Some(SystemTime::now()));
    let cats = categories(&f);
    let ids: Vec<_> = cats.iter().map(|c| c.id).collect();
    assert_eq!(ids, CategoryId::ALL[..5], "stores are listed only once their folder exists");
    let shown = |id| find(&cats, id).shown.clone().unwrap();
    assert_eq!(shown(CategoryId::BundleExtracts), d.0.join("tmp").join("debrief-bundles"));
    assert_eq!(shown(CategoryId::WebviewCache), d.0.join("local"));
    assert_eq!(shown(CategoryId::Logs), d.0.join("logs"));
    assert_eq!(shown(CategoryId::ErrorSnapshots), d.0.join("logs").join("snapshots"));
    assert_eq!(shown(CategoryId::Sessions), d.0.join("data").join("sessions"));
    // Sessions are removed only inside the data folder.
    assert_eq!(find(&cats, CategoryId::Sessions).root, Some(d.0.join("data")));

    std::fs::create_dir_all(d.0.join("data").join("stores")).unwrap();
    let cats = categories(&f);
    let stores = find(&cats, CategoryId::Stores);
    assert!(stores.clearable.is_err(), "stores are listed, not cleared, until ADR 0010 lands");
    assert!(clear(stores, &AtomicBool::new(false), &mut |_| {}, &unguarded).error.is_some());
}

#[test]
fn unresolved_folders_are_listed_but_not_clearable() {
    let f = Folders {
        bundles: None,
        webview: None,
        data: None,
        log: None,
        active_log: None,
        session_start: None,
        main_instance: Some(true),
        waiting_sessions: Ok(Vec::new().into()),
        bundle_sources: Ok(Vec::new().into()),
    };
    let cats = categories(&f);
    assert_eq!(cats.len(), 5);
    for c in &cats {
        assert!(c.shown.is_none(), "{:?}", c.id);
        assert!(c.clearable.is_err(), "{:?}", c.id);
        let row = usage(c, &mut Budget::standard());
        assert!(!row.clearable && row.note.is_some() && !row.exists);
        assert!(clear(c, &AtomicBool::new(false), &mut |_| {}, &unguarded).error.is_some());
    }
}

#[test]
fn the_current_log_file_is_never_removed() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-logs");
    let logs = d.0.join("logs");
    write(&logs.join("debrief.2026-10-18.log"), 10);
    write(&logs.join("debrief.2026-10-17.log"), 20);
    write(&logs.join("debrief.2026-10-16.log"), 30);
    write(&logs.join("debrief.log"), 5);
    write(&logs.join("other.txt"), 7);
    write(&logs.join("snapshots").join("a.png"), 1);
    let f = folders(&d.0, None);
    let cats = categories(&f);
    let row = usage(find(&cats, CategoryId::Logs), &mut Budget::standard());
    assert_eq!((row.bytes, row.files, row.clearable_bytes), (65, 4, 50));
    let r = clear_one(&f, CategoryId::Logs);
    assert_eq!(r.freed_bytes, 50);
    assert!(logs.join("debrief.2026-10-18.log").is_file(), "today's log stays");
    assert!(logs.join("debrief.log").is_file());
    assert!(logs.join("other.txt").is_file(), "only Debrief's logs are listed");
    assert!(!logs.join("debrief.2026-10-17.log").exists());
    assert_eq!(r.skipped_count, 2);
    assert_eq!(r.skipped[0].reason, "Debrief is writing to it");
}

#[test]
fn error_snapshots_are_cleared_but_the_notice_marker_stays() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-snapshots");
    let dir = d.0.join("logs").join("snapshots");
    write(&dir.join("20261017T000000000-aa.png"), 100);
    write(&dir.join("20261017T000000000-aa.json"), 10);
    write(&dir.join("notice-shown"), 1);
    let f = folders(&d.0, None);
    let r = clear_one(&f, CategoryId::ErrorSnapshots);
    assert_eq!((r.freed_bytes, r.removed_files), (110, 2));
    assert!(dir.join("notice-shown").is_file());
}

#[test]
fn session_backups_older_than_this_run_are_cleared_and_this_runs_are_kept() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-sessions");
    let t = clock();
    let data = d.0.join("data");
    file_at(&data.join("sessions").join("main").join(SESSION_FILE), 10, t.new);
    file_at(&data.join("sessions").join("w-2").join(SESSION_FILE), 20, t.old);
    file_at(&data.join("recovered").join("main").join(SESSION_FILE), 30, t.old);
    write(&data.join("sessions").join("manifest.json"), 1);
    write(&data.join("running.marker"), 1);

    let f = folders(&d.0, Some(t.start));
    let r = clear_one(&f, CategoryId::Sessions);
    assert_eq!(r.freed_bytes, 50);
    assert!(
        data.join("sessions").join("main").join(SESSION_FILE).is_file(),
        "this run's session stays"
    );
    assert!(r.skipped.iter().any(|s| s.reason == "saved in this session"));
    assert!(!data.join("sessions").join("w-2").exists());
    assert!(
        data.join("sessions").join("manifest.json").is_file(),
        "only session folders are removed"
    );
    assert!(data.join("running.marker").is_file());
}

#[test]
fn sessions_are_kept_when_the_run_start_is_unknown_or_another_instance_owns_them() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-sessions-safe");
    let t = clock();
    let data = d.0.join("data");
    file_at(&data.join("sessions").join("w-2").join(SESSION_FILE), 20, t.old);
    let f = folders(&d.0, None);
    let r = clear_one(&f, CategoryId::Sessions);
    assert_eq!((r.freed_bytes, r.skipped_count), (0, 1));
    let mut f = folders(&d.0, Some(t.start));
    f.main_instance = Some(false);
    assert!(clear_one(&f, CategoryId::Sessions).error.is_some());
    assert!(data.join("sessions").join("w-2").join(SESSION_FILE).is_file());
}

/// Sessions go only when it is known that they are this instance's.
#[test]
fn what_is_not_known_keeps_the_sessions() {
    paddock_testkit::only_on_ci!("cleans up folders");
    for (main_instance, left) in [(Some(true), false), (Some(false), true), (None, true)] {
        let d = TempDir::new("storage-plan-not-known");
        let t = clock();
        let saved = d.0.join("data").join("sessions").join("w-2").join(SESSION_FILE);
        file_at(&saved, 10, t.old);
        let mut f = folders(&d.0, Some(t.start));
        f.main_instance = main_instance;
        clear_one(&f, CategoryId::Sessions);
        assert_eq!(saved.is_file(), left, "main {main_instance:?}");
    }
}

/// Which sessions wait is not known: then none of them goes, and the line says why.
#[test]
fn while_it_is_not_known_which_sessions_wait_none_is_cleared() {
    let d = TempDir::new("storage-plan-waiting-unknown");
    let t = clock();
    let saved = d.0.join("data").join("recovered").join("main").join(SESSION_FILE);
    file_at(&saved, 10, t.old);
    let mut f = folders(&d.0, Some(t.start));
    f.waiting_sessions = Err(SessionUnread::Folder {
        folder: "recovered".into(),
        why: "not permitted".into(),
    });
    let r = clear_one(&f, CategoryId::Sessions);
    assert!(r.error.unwrap().contains("which of them still wait"), "{:?}", r.skipped);
    assert!(saved.is_file());
    assert!(categories(&f).iter().all(|c| c.id != CategoryId::WaitingSessions));
}

/// What the guard keeps stays, whatever the plan said, and the result says why.
#[test]
fn an_item_that_may_not_go_any_more_stays() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-guard");
    let t = clock();
    let saved = d.0.join("data").join("recovered").join("main").join(SESSION_FILE);
    file_at(&saved, 10, t.old);
    let cats = categories(&folders(&d.0, Some(t.start)));
    let guard = |_: CategoryId, _: &Path, _: &mut dyn FnMut()| Err("a window is opening it".to_string());
    let r = clear(find(&cats, CategoryId::Sessions), &AtomicBool::new(false), &mut |_| {}, &guard);
    assert_eq!((r.freed_bytes, r.skipped[0].reason.as_str()), (0, "a window is opening it"));
    assert!(saved.is_file());
}

/// What was not restored yet is no session backup: it has a line of its own, and only that one clears it.
#[test]
fn sessions_that_wait_to_be_restored_go_only_by_their_own_line() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-waiting");
    let t = clock();
    let data = d.0.join("data");
    let [restored, waits, stayed] = [("recovered", "main"), ("recovered", "w-2"), ("sessions", "w-3")].map(|(folder, name)| {
        let folder = data.join(folder).join(name);
        file_at(&folder.join(SESSION_FILE), 10, t.old);
        folder
    });
    let mut f = folders(&d.0, Some(t.start));
    f.waiting_sessions = Ok(vec![waits.clone(), stayed.clone()].into());
    let cats = categories(&f);
    let row = usage(find(&cats, CategoryId::WaitingSessions), &mut Budget::standard());
    assert!(row.clearable && row.exists);
    assert_eq!((row.bytes, row.clearable_bytes, row.files), (20, 20, 2));
    assert!(row.note.unwrap().starts_with("2 sessions that you have not restored yet"));
    assert_eq!(usage(find(&cats, CategoryId::Sessions), &mut Budget::standard()).bytes, 10);

    assert_eq!(clear_one(&f, CategoryId::Sessions).freed_bytes, 10);
    assert!(!restored.exists() && waits.is_dir() && stayed.is_dir());
    assert_eq!(clear_one(&f, CategoryId::WaitingSessions).freed_bytes, 20);
    assert!(!waits.exists() && !stayed.exists());

    f.waiting_sessions = Ok(Vec::new().into());
    assert!(categories(&f).iter().all(|c| c.id != CategoryId::WaitingSessions));
    let mixed = ["sessions", "waiting-sessions"].map(String::from);
    assert!(parse_ids(&mixed).unwrap_err().contains("only by themselves"));
    assert_eq!(parse_ids(&mixed[1..]), Ok(vec![CategoryId::WaitingSessions]));
}

#[test]
fn bundles_opened_in_this_run_are_kept() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-bundles");
    let t = clock();
    let root = d.0.join("tmp").join("debrief-bundles");
    file_at(&root.join("old-1").join("project.debriefproj"), 50, t.old);
    file_at(&root.join("open-now").join("project.debriefproj"), 70, t.new);
    for name in ["old-1", "open-now"] {
        marked(&root, name, t.old);
    }
    let f = folders(&d.0, Some(t.start));
    let cats = categories(&f);
    let row = usage(find(&cats, CategoryId::BundleExtracts), &mut Budget::standard());
    assert_eq!((row.bytes, row.clearable_bytes, row.kind), (120, 50, Kind::Cache));
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert_eq!(r.freed_bytes, 50);
    assert!(!root.join("old-1").exists());
    assert!(root.join("open-now").join("project.debriefproj").is_file());
    assert_eq!(r.skipped[0].reason, "opened in this session");
}

/// The files of an unpacked bundle keep their old times: the folder's own is the mark of its last use, whatever lies on top.
#[test]
fn a_bundle_marked_as_used_in_this_run_is_kept() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-marked");
    let t = clock();
    let root = d.0.join("tmp").join("debrief-bundles");
    file_at(&root.join("used").join("manifest.json"), 50, t.old);
    marked(&root, "used", t.new);
    let r = clear_one(&folders(&d.0, Some(t.start)), CategoryId::BundleExtracts);
    assert_eq!((r.freed_bytes, r.skipped_count), (0, 1), "{r:?}");
    assert_eq!(r.skipped[0].reason, "opened in this session");
}

#[test]
fn a_bundle_that_a_saved_session_names_is_kept() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-named");
    let t = clock();
    let root = d.0.join("tmp").join("debrief-bundles");
    for name in ["named", "linked", "nobody"] {
        file_at(&root.join(name).join("manifest.json"), 50, t.old);
        marked(&root, name, t.old);
    }
    let mut sources = vec![root.join("named").join("logs.zip!").join("a.log"), d.0.join("elsewhere")];
    let link = d.0.join("link");
    let linked = link_dir(&root.join("linked"), &link);
    sources.push(if linked { link } else { root.join("linked") }.join("manifest.json"));
    let mut f = folders(&d.0, Some(t.start));
    f.bundle_sources = Ok(sources.into());
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert_eq!((r.freed_bytes, r.skipped_count), (50, 2), "{r:?}");
    assert!(r.skipped.iter().all(|s| s.reason.contains("saved session")), "{r:?}");
    assert!(!root.join("nobody").try_exists().unwrap());
}

/// Where a link that leads to itself ends nobody can say: it may be the bundle that a session names.
#[cfg(unix)]
#[test]
fn a_bundle_whose_place_cannot_be_found_out_is_kept() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-round");
    let root = d.0.join("tmp").join("debrief-bundles");
    std::fs::create_dir_all(&root).unwrap();
    let round = root.join("round");
    std::os::unix::fs::symlink(&round, &round).unwrap();
    // No bundle is of this run.
    let mut f = folders(&d.0, Some(SystemTime::now() + Duration::from_secs(3600)));
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert!(r.skipped[0].reason.contains("could not look at it"), "{r:?}");
    f.bundle_sources = Ok(vec![round.join("a.log")].into());
    let why = clear_one(&f, CategoryId::BundleExtracts).error.unwrap();
    assert!(why.contains("a bundle that a saved session needs"), "{why}");
    assert!(round.symlink_metadata().is_ok());
}

#[test]
fn only_the_webview_caches_are_cleared_never_its_storage() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-webview");
    let local = d.0.join("local");
    let caches = webview_cache_dirs(&local);
    for c in &caches {
        write(&c.join("data_0"), 8);
    }
    let keep = local.join("EBWebView").join("Default").join("Local Storage").join("leveldb.ldb");
    write(&keep, 9);
    let f = folders(&d.0, None);
    let r = clear_one(&f, CategoryId::WebviewCache);
    if cfg!(target_os = "macos") {
        assert!(r.error.is_some());
        return;
    }
    assert_eq!(r.freed_bytes, 8 * caches.len() as u64);
    assert!(caches.iter().all(|c| !c.exists()));
    assert!(keep.is_file(), "local storage holds the UI's preferences");
}

// On macOS the web view's caches are not below Debrief's folder.
#[cfg(not(target_os = "macos"))]
#[test]
fn files_in_use_are_skipped_and_the_rest_is_cleared() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-in-use");
    let local = d.0.join("local");
    let cache = webview_cache_dirs(&local).into_iter().next().unwrap();
    let busy = cache.join("index").join("busy");
    write(&busy, 3);
    write(&cache.join("free"), 5);
    let Some(_hold) = hold(&busy) else {
        paddock_testkit::not_measured!(
            "what a folder's rights forbid is allowed here (an administrator)",
            "run the test as a user whose file rights hold"
        );
    };
    let r = clear_one(&folders(&d.0, None), CategoryId::WebviewCache);
    release(&busy);
    assert!(busy.is_file());
    assert_eq!(r.freed_bytes, 5);
    assert!(r.skipped_count >= 1 && r.skipped[0].reason.contains("in use"), "{r:?}");
    assert!(r.error.is_none());
}

#[test]
fn clearing_refuses_anything_outside_the_category_root() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-refuse");
    let root = d.0.join("root");
    write(&root.join("ok.bin"), 1);
    let victim = d.0.join("victim.bin");
    write(&victim, 1);
    let c = Category {
        id: CategoryId::BundleExtracts,
        shown: Some(root.clone()),
        root: Some(root.clone()),
        items: vec![
            Item::path(victim.clone()),
            Item::path(root.join("..").join("victim.bin")),
            Item::path(root.join("ok.bin")),
        ],
        clearable: Ok(()),
        note: None,
        partial: false,
    };
    let r = clear(&c, &AtomicBool::new(false), &mut |_| {}, &unguarded);
    assert!(victim.is_file());
    assert_eq!(r.skipped_count, 2);
    assert!(r.skipped.iter().all(|s| s.reason.contains("outside")));
    assert_eq!(r.removed_files, 1);
}

#[test]
fn a_link_inside_a_category_is_removed_without_touching_its_target() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-link");
    let t = clock();
    let outside = d.0.join("precious");
    write(&outside.join("keep.bin"), 9);
    let root = d.0.join("tmp").join("debrief-bundles");
    std::fs::create_dir_all(&root).unwrap();
    if !link_dir(&outside, &root.join("evil")) {
        paddock_testkit::not_measured!("no link can be made here", "run the test as a user who may make links");
    }
    let f = folders(&d.0, Some(t.new + Duration::from_secs(3600)));
    let cats = categories(&f);
    let row = usage(find(&cats, CategoryId::BundleExtracts), &mut Budget::standard());
    assert_eq!(row.bytes, 0, "the link is not followed when sizing");
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert!(outside.join("keep.bin").is_file());
    assert_eq!(r.freed_bytes, 0);
}

#[test]
fn a_missing_folder_has_nothing_to_clear_and_progress_steps_per_item() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-missing");
    let f = folders(&d.0, None);
    let r = clear_one(&f, CategoryId::Logs);
    assert_eq!((r.freed_bytes, r.skipped_count, r.error.clone()), (0, 0, None));

    write(&d.0.join("logs").join("debrief.2026-01-01.log"), 1);
    write(&d.0.join("logs").join("debrief.2026-01-02.log"), 1);
    let cats = categories(&f);
    let mut steps = 0;
    clear(
        find(&cats, CategoryId::Logs),
        &AtomicBool::new(false),
        &mut |s| steps += usize::from(s == Step::Item),
        &unguarded,
    );
    assert_eq!(steps, 2);
}

#[test]
fn usage_is_capped_by_the_budget() {
    let d = TempDir::new("storage-plan-capped");
    for i in 0..10 {
        write(&d.0.join("logs").join(format!("debrief.2026-01-{i:02}.log")), 1);
    }
    let cats = categories(&folders(&d.0, None));
    let row = usage(find(&cats, CategoryId::Logs), &mut Budget::new(3, Duration::from_secs(60)));
    assert!(row.capped);
    assert!(row.files < 10);
}

#[test]
fn ids_from_the_ui_are_parsed_and_unknown_ones_refused() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        parse_ids(&s(&["logs", "webview-cache", "logs"])).unwrap(),
        [CategoryId::Logs, CategoryId::WebviewCache]
    );
    assert!(parse_ids(&[]).is_err());
    assert!(parse_ids(&s(&["logs", "C:\\Windows"]))
        .unwrap_err()
        .contains("unknown storage category"));
    assert!(parse_ids(&vec!["logs".to_string(); 100]).is_err());
}

/// A file in the place of a folder: reading it as one fails on every system, for an administrator too. The file stands in the
/// place of the category's own folder: below a file, Windows says that there is nothing.
#[test]
fn a_category_whose_folder_cannot_be_read_is_not_empty_and_cannot_be_cleared() {
    for (id, place) in [
        (CategoryId::BundleExtracts, "tmp/debrief-bundles"),
        (CategoryId::Logs, "logs"),
        (CategoryId::ErrorSnapshots, "logs/snapshots"),
    ] {
        let d = TempDir::new("storage-plan-unread");
        let f = folders(&d.0, Some(SystemTime::now()));
        write(&d.0.join(place), 1);
        let cats = categories(&f);
        let row = usage(find(&cats, id), &mut Budget::standard());
        assert!(!row.clearable && row.capped, "{row:?}");
        assert!(row.note.unwrap().contains("is not known"), "{id:?}");
        assert!(clear_one(&f, id).error.unwrap().contains("is not known"), "{id:?}");
    }
}

#[test]
fn one_unreadable_session_folder_stays_and_the_other_is_cleared() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-unread-sessions");
    let t = clock();
    let data = d.0.join("data");
    write(&data.join("sessions"), 1);
    file_at(&data.join("recovered").join("main").join(SESSION_FILE), 30, t.old);
    let r = clear_one(&folders(&d.0, Some(t.start)), CategoryId::Sessions);
    assert_eq!((r.freed_bytes, r.skipped_count), (30, 1));
    assert!(r.skipped[0].reason.contains("could not look at it"), "{r:?}");
    assert!(data.join("sessions").is_file());
}

/// What is inside a shut folder may have been written in this run.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_is_kept_and_named() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-shut");
    let t = clock();
    let root = d.0.join("tmp").join("debrief-bundles");
    let (shut, old) = (root.join("shut"), root.join("old"));
    file_at(&old.join("project.debriefproj"), 50, t.old);
    file_at(&shut.join("project.debriefproj"), 70, t.new);
    // The folder's own time is old: the only thing that an empty-looking folder has to tell.
    for name in ["shut", "old"] {
        marked(&root, name, t.old);
    }
    // It may be written and entered, so a delete would succeed for a file whose name is known.
    let _rights = paddock_testkit::shut_folder(&shut, 0o300);
    if std::fs::read_dir(&shut).is_ok() {
        paddock_testkit::not_measured!("this user (root) reads what nobody may read");
    }
    let f = folders(&d.0, Some(t.start));
    let row = usage(find(&categories(&f), CategoryId::BundleExtracts), &mut Budget::standard());
    assert_eq!((row.clearable_bytes, row.capped), (50, true));
    assert!(row.note.unwrap().contains("could not be read"));
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert_eq!((r.freed_bytes, r.skipped_count), (50, 1));
    assert!(r.skipped[0].reason.contains("could not look at it"), "{r:?}");
}

#[test]
fn a_folder_with_more_files_than_are_looked_at_is_kept() {
    let d = TempDir::new("storage-plan-many");
    let bundle = d.0.join("tmp").join("debrief-bundles").join("many");
    std::fs::create_dir_all(&bundle).unwrap();
    for i in 0..=MAX_ITEMS {
        std::fs::File::create(bundle.join(i.to_string())).unwrap();
    }
    let later = SystemTime::now() + Duration::from_secs(60);
    let f = folders(&d.0, Some(later));
    let cats = categories(&f);
    let keep = find(&cats, CategoryId::BundleExtracts).items[0].protect.clone();
    assert!(
        keep.unwrap().contains("more than"),
        "the newest file may be one that was not looked at"
    );
}

#[test]
fn a_stores_folder_that_cannot_be_read_is_listed() {
    let d = TempDir::new("storage-plan-unread-stores");
    let data = d.0.join("data");
    std::fs::create_dir_all(data.join("stores")).unwrap();
    let f = folders(&d.0, None);
    #[cfg(unix)]
    {
        let _rights = paddock_testkit::shut_folder(&data, 0o000);
        if std::fs::read_dir(&data).is_ok() {
            paddock_testkit::not_measured!("this user (root) reads what nobody may read");
        }
        let cats = categories(&f);
        let row = usage(find(&cats, CategoryId::Stores), &mut Budget::standard());
        assert!(row.capped && !row.clearable && row.exists, "{row:?}");
        assert!(row.note.unwrap().contains("is not known"));
    }
    assert!(categories(&f).iter().any(|c| c.id == CategoryId::Stores));
}

/// Two levels down, where the look at the ages does not come: all of it stays, not only the part that cannot be read.
#[cfg(unix)]
#[test]
fn an_item_with_an_unreadable_part_deep_inside_stays_whole() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-deep");
    let t = clock();
    let item = d.0.join("tmp").join("debrief-bundles").join("old");
    file_at(&item.join("project.debriefproj"), 50, t.old);
    let shut = item.join("logs").join("shut");
    std::fs::create_dir_all(&shut).unwrap();
    marked(&d.0.join("tmp").join("debrief-bundles"), "old", t.old);
    let _rights = paddock_testkit::shut_folder(&shut, 0o300);
    if std::fs::read_dir(&shut).is_ok() {
        paddock_testkit::not_measured!("this user (root) reads what nobody may read");
    }
    let f = folders(&d.0, Some(t.start));
    let row = usage(find(&categories(&f), CategoryId::BundleExtracts), &mut Budget::standard());
    assert_eq!((row.bytes, row.clearable_bytes, row.capped), (50, 0, true));
    let r = clear_one(&f, CategoryId::BundleExtracts);
    assert_eq!((r.freed_bytes, r.skipped_count), (0, 1), "{r:?}");
    assert!(item.join("project.debriefproj").try_exists().unwrap());
}

/// An item that is nested deeper than is looked at was not looked at in full: nothing of it goes.
#[test]
fn an_item_over_the_depth_limit_stays_whole() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-too-deep");
    let t = clock();
    let bundles = d.0.join("tmp").join("debrief-bundles");
    file_at(&bundles.join("old").join("project.debriefproj"), 50, t.old);
    let deep = write_too_deep(&bundles.join("old"));
    marked(&bundles, "old", t.old);
    let r = clear_one(
        &folders(&d.0, Some(SystemTime::now() + Duration::from_secs(60))),
        CategoryId::BundleExtracts,
    );
    assert_eq!((r.freed_bytes, r.skipped_count), (0, 1), "{r:?}");
    assert!(r.skipped[0].reason.contains("nested too deeply"), "{r:?}");
    assert!(bundles.join("old").join("project.debriefproj").is_file() && deep.is_file());
}

/// Cancel while the first item is looked at: nothing was removed, and nothing is called skipped.
#[test]
fn a_clean_up_cancelled_during_the_look_removes_nothing() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("storage-plan-cancel-look");
    for day in 1..=3 {
        write(&d.0.join("logs").join(format!("debrief.2026-01-0{day}.log")), 1);
    }
    let cats = categories(&folders(&d.0, None));
    let cancel = AtomicBool::new(false);
    let mut steps = Vec::new();
    let r = clear(
        find(&cats, CategoryId::Logs),
        &cancel,
        &mut |s| {
            cancel.store(true, Ordering::Relaxed);
            steps.push(s);
        },
        &unguarded,
    );
    assert_eq!((steps, r.removed_files, r.skipped_count), (vec![Step::Looked(1)], 0, 0));
}
