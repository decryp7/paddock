use super::*;
use crate::storage::walk::tests::write;
use crate::test_support::{test_app_with_commands, window, TempDir};
use crate::tools::tests::ipc;
use serde_json::json;

fn log_folders(d: &std::path::Path) -> Folders {
    Folders {
        bundles: Some(d.join("bundles")),
        webview: None,
        data: None,
        log: Some(d.join("logs")),
        active_log: Some(d.join("logs").join("debrief.2026-10-18.log")),
        session_start: None,
        main_instance: true,
        kept_sources: Some(plan::known(Vec::new())),
        keep_unknown: plan::SEPARATE_REFUSAL,
        previous_crash: false,
    }
}

#[test]
fn usage_sums_the_categories_and_reports_a_cap() {
    let d = TempDir::new("storage-usage");
    write(&d.0.join("logs").join("debrief.2026-10-17.log"), 40);
    write(&d.0.join("logs").join("snapshots").join("a.png"), 2);
    let cats = plan::categories(&log_folders(&d.0));
    let u = usage_of(&cats, &mut Budget::standard());
    assert_eq!(u.total_bytes, 42);
    assert!(!u.capped);
    let logs = u.categories.iter().find(|c| c.id == CategoryId::Logs).unwrap();
    assert_eq!((logs.bytes, logs.clearable_bytes, logs.exists), (40, 40, true));
    assert!(usage_of(&cats, &mut Budget::new(1, Duration::from_secs(60))).capped);
    let json = serde_json::to_value(&u).unwrap();
    assert_eq!(json["categories"][0]["id"], "bundle-extracts");
    assert_eq!(json["categories"][0]["kind"], "cache");
    assert!(json["categories"][0].get("clearableBytes").is_some());
}

#[test]
fn clearing_several_categories_reports_each_with_progress_and_stops_when_cancelled() {
    let d = TempDir::new("storage-clear-all");
    write(&d.0.join("logs").join("debrief.2026-10-16.log"), 10);
    write(&d.0.join("logs").join("debrief.2026-10-17.log"), 20);
    write(&d.0.join("logs").join("snapshots").join("a.png"), 5);
    let cats = plan::categories(&log_folders(&d.0));
    let ids = [CategoryId::Logs, CategoryId::ErrorSnapshots, CategoryId::Stores];
    let mut seen = Vec::new();
    let r = clear_all(&cats, &ids, &AtomicBool::new(false), &mut |f| seen.push(f));
    assert_eq!(r.freed_bytes, 35);
    assert!(!r.cancelled);
    assert_eq!(r.categories.iter().map(|c| c.id).collect::<Vec<_>>(), ids);
    assert_eq!(
        r.categories[2],
        CategoryClearResult::new(CategoryId::Stores),
        "absent categories have nothing to clear"
    );
    assert_eq!(seen.last().copied(), Some(1.0));
    assert!(seen.windows(2).all(|w| w[0] <= w[1]));

    write(&d.0.join("logs").join("debrief.2026-10-15.log"), 10);
    let cats = plan::categories(&log_folders(&d.0));
    let r = clear_all(&cats, &ids, &AtomicBool::new(true), &mut |_| {});
    assert!(r.cancelled);
    assert_eq!(r.freed_bytes, 0);
    assert!(d.0.join("logs").join("debrief.2026-10-15.log").is_file());
}

#[test]
fn one_clear_runs_at_a_time_as_a_maintenance_job() {
    let app = test_app_with_commands(None);
    let job = Job::begin(app.handle()).unwrap();
    assert!(Job::begin(app.handle()).err().is_some_and(|e| e.contains("already clearing")));
    assert!(!job.cancel.load(Ordering::Relaxed));
    drop(job);
    // The slot is free again, and a clear runs as a maintenance job.
    let ended = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let e = ended.clone();
    app.state::<crate::jobs::Jobs>().subscribe(move |ev| {
        if let crate::jobs::JobsEvent::Finished(f) = ev {
            e.lock().unwrap().push((f.job.kind, f.job.state()));
        }
    });
    let main = window(&app, "main");
    ipc(&main, "storage_clear", json!({ "ids": ["stores"] })).unwrap();
    crate::jobs::wait_until("the job", || !ended.lock().unwrap().is_empty());
    assert_eq!(
        ended.lock().unwrap()[0],
        (crate::jobs::JobKind::Maintenance, crate::jobs::JobState::Done)
    );
    drop(Job::begin(app.handle()).unwrap());
}

#[test]
fn commands_validate_what_the_ui_sends() {
    let app = test_app_with_commands(None);
    let main = window(&app, "main");
    let err = |v: Result<serde_json::Value, serde_json::Value>| v.unwrap_err()["message"].as_str().unwrap_or_default().to_string();
    assert!(err(ipc(&main, "storage_clear", json!({ "ids": [] }))).contains("choose what to clear"));
    assert!(err(ipc(&main, "storage_clear", json!({ "ids": ["../../etc"] }))).contains("unknown storage category"));
    assert!(ipc(&main, "storage_clear", json!({ "ids": "logs" })).is_err());
    assert!(err(ipc(&main, "storage_reveal", json!({ "id": "C:\\Windows" }))).contains("unknown storage category"));
    // Stores are never cleared from here (and are absent unless their folder exists).
    // The clear is a background job: the command returns it at once, its result says what was cleared.
    let id = ipc(&main, "storage_clear", json!({ "ids": ["stores"] })).unwrap();
    let end = ipc(&main, "jobs_wait", json!({ "id": id })).unwrap();
    assert_eq!(
        (end["state"].as_str(), end["result"]["type"].as_str()),
        (Some("done"), Some("storage"))
    );
    let r = &end["result"]["result"];
    assert_eq!(r["freedBytes"], 0);
    assert_eq!(r["categories"][0]["id"], "stores");
}

#[test]
fn usage_lists_every_category_through_ipc() {
    let app = test_app_with_commands(None);
    let main = window(&app, "main");
    let u = ipc(&main, "storage_usage", json!({})).unwrap();
    let ids: Vec<_> = u["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    for id in &CategoryId::ALL[..5] {
        assert!(ids.contains(&id.as_str().to_string()), "{id:?} in {ids:?}");
    }
    // Without the single-instance flag the sessions belong to another instance.
    let sessions = u["categories"].as_array().unwrap().iter().find(|c| c["id"] == "sessions").unwrap();
    assert_eq!(sessions["clearable"], false);
}

#[test]
fn the_message_line_says_what_was_freed_and_what_stayed() {
    assert_eq!(cleared_line(3 * 1024 * 1024, 0), "Freed 3 MB.");
    assert_eq!(cleared_line(0, 1), "Freed 0 bytes; 1 item stayed (in use or not allowed).");
    assert_eq!(
        cleared_line(1024 * 1024 / 2, 4),
        "Freed 512 KB; 4 items stayed (in use or not allowed)."
    );
}

/// A keep source for a lifecycle of `scope` for process `pid` in `data` (every pid below 100 runs).
fn keep_of(data: &std::path::Path, scope: crate::lifecycle::InstanceScope, pid: u32) -> crate::lifecycle::KeepSource {
    use crate::lifecycle::{Lifecycle, Look};
    let table = |p: u32| if p < 100 { Look::Started(1_000) } else { Look::Gone };
    Lifecycle::begin_with(Some(data.to_path_buf()), false, scope, pid, &table).keep_source()
}

/// A store folder of a dead owner, ten days old, and a policy that cleans after one day.
fn old_store_and_policy(d: &std::path::Path) -> (PathBuf, PathBuf) {
    let store = d.join("stores").join("main-4294967294-1");
    write(&store.join("data.duckdb"), 10);
    let ten_days = std::time::SystemTime::now() - Duration::from_secs(10 * 86_400);
    crate::app_dirs::set_folder_mtime(&store, ten_days).unwrap();
    crate::app_dirs::set_folder_mtime(&store.join("data.duckdb"), ten_days).unwrap();
    let config = d.join("config");
    crate::config_store::ConfigStore::new(Some(config.clone()))
        .save(POLICY_FILE, POLICY_VERSION, &stores::StoragePolicy { auto_clean_days: 1 })
        .unwrap();
    (store, config)
}

/// E5. The automatic clean-up (off unless the user sets days) in a separate instance would remove an idle store the main
/// instance's recovered session or another instance has open: it does not run there.
#[test]
fn auto_clean_is_not_reached_in_a_separate_instance() {
    use crate::lifecycle::InstanceScope;
    let d = TempDir::new("storage-auto-separate");
    let (store, config) = old_store_and_policy(&d.0);
    auto_clean_stores(Some(config), &d.0.join("stores"), &keep_of(&d.0, InstanceScope::Separate, 20));
    assert!(
        store.is_dir(),
        "the automatic clean-up ran in a separate instance and removed {}",
        store.display()
    );
}

/// Control: the main instance still cleans an old orphan up.
#[test]
fn auto_clean_still_removes_an_old_orphan_in_the_main_instance() {
    use crate::lifecycle::InstanceScope;
    let d = TempDir::new("storage-auto-main");
    let (store, config) = old_store_and_policy(&d.0);
    auto_clean_stores(Some(config), &d.0.join("stores"), &keep_of(&d.0, InstanceScope::Main, 30));
    assert!(!store.exists());
}

/// Settings ▸ Storage may not remove store folders from a separate instance, and not where the keep set is unknown.
#[test]
fn storage_clear_is_refused_in_a_separate_instance() {
    use crate::lifecycle::InstanceScope;
    let d = TempDir::new("storage-clear-refusal");
    let separate = keep_of(&d.0, InstanceScope::Separate, 20);
    let refusal = stores_clear_refusal(Some(&separate)).expect("refused in a separate instance");
    assert!(refusal.contains("start Debrief normally"), "{refusal}");
    assert!(stores_clear_refusal(None).is_some(), "no lifecycle: refused");
    assert!(stores_clear_refusal(Some(&keep_of(&d.0, InstanceScope::Main, 30))).is_none());
}

fn bundle_folders(d: &std::path::Path, main_instance: bool, kept: Option<Vec<PathBuf>>) -> Folders {
    Folders {
        main_instance,
        kept_sources: kept.map(plan::known),
        session_start: Some(SystemTime::now()),
        ..log_folders(d)
    }
}

/// "Clear extracted bundles" in a separate instance protects only its own run: it is refused there.
#[test]
fn clearing_bundles_is_refused_in_a_separate_instance() {
    let d = TempDir::new("storage-bundles-separate");
    write(&d.0.join("bundles").join("old").join("a.log"), 5);
    let cats = plan::categories(&bundle_folders(&d.0, false, Some(Vec::new())));
    let c = cats.iter().find(|c| c.id == CategoryId::BundleExtracts).unwrap();
    let e = c.clearable.clone().unwrap_err();
    assert!(e.contains("start Debrief normally"), "{e}");
}

/// In the main instance the extractions that any instance's saved session names stay, and an unknown keep set refuses.
#[test]
fn clearing_bundles_in_main_keeps_what_any_instances_session_names() {
    let d = TempDir::new("storage-bundles-main");
    let (held, free) = (d.0.join("bundles").join("held"), d.0.join("bundles").join("free"));
    write(&held.join("logs").join("a.log"), 5);
    write(&free.join("logs").join("b.log"), 5);
    let old = SystemTime::now() - Duration::from_secs(3 * 86_400);
    for f in [&held, &free] {
        crate::app_dirs::set_folder_mtime(&f.join("logs"), old).unwrap();
        crate::app_dirs::set_folder_mtime(&f.join("logs").join("a.log"), old).ok();
        crate::app_dirs::set_folder_mtime(f, old).unwrap();
    }
    let kept = Some(vec![held.join("logs")]);
    let cats = plan::categories(&bundle_folders(&d.0, true, kept));
    let c = cats.iter().find(|c| c.id == CategoryId::BundleExtracts).unwrap();
    assert!(c.clearable.is_ok());
    let protect = |name: &str| c.items.iter().find(|i| i.path.ends_with(name)).unwrap().protect.clone();
    assert!(protect("held").is_some(), "named by a saved session of another instance");
    let unknown = plan::categories(&bundle_folders(&d.0, true, None));
    assert!(unknown
        .iter()
        .find(|c| c.id == CategoryId::BundleExtracts)
        .unwrap()
        .clearable
        .is_err());
}

// ---- the store folders' commands, through the IPC the UI uses (review findings 9 and 10: guard the call sites) ----

/// An app with a lifecycle of `scope` managed; `data` first gets a main session naming the store folder `name` of the app's
/// stores folder (a dead owner's), which exists with a file in it. Returns the app and the store folder.
fn app_with_a_session_store(
    data: &std::path::Path,
    scope: crate::lifecycle::InstanceScope,
    pid: u32,
) -> (tauri::App<tauri::test::MockRuntime>, PathBuf) {
    use crate::lifecycle::{Lifecycle, Look, SessionStore};
    let app = test_app_with_commands(None);
    let root = app.state::<crate::AppState>().store_root.clone();
    let store = root.join("main-4294967294-1");
    write(&store.join("data.duckdb"), 10);
    let project = debrief_core::project::ProjectFile {
        version: 1,
        name: "x".into(),
        profile: "name = 'x'".into(),
        store: Some(store.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let table = |p: u32| if p == pid { Look::Started(1_000) } else { Look::Gone };
    SessionStore::new(data.to_path_buf()).save("main", &project).unwrap();
    // A separate instance reads only its own folder, so the session is saved there too when it is the asker.
    if scope == crate::lifecycle::InstanceScope::Main {
        app.manage(Lifecycle::begin_with(Some(data.to_path_buf()), false, scope, pid, &table));
    } else {
        let sep = Lifecycle::begin_with(Some(data.to_path_buf()), false, scope, pid, &table);
        SessionStore::new(data.join("instances").join(pid.to_string()))
            .save("main", &project)
            .unwrap();
        app.manage(sep);
    }
    (app, store)
}

fn state_of_store(listed: &serde_json::Value, store: &std::path::Path) -> String {
    let name = store.file_name().unwrap().to_string_lossy().into_owned();
    listed["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == name.as_str())
        .map(|f| f["state"].as_str().unwrap().to_string())
        .unwrap_or_default()
}

/// A store folder no session names, in a separate instance's stores list, is never called orphaned (it cannot read main's
/// sessions): `storage_stores` asks the keep set of the main instance only (M4).
#[test]
fn a_separate_instance_calls_no_store_orphaned() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-list-separate");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Separate, 20);
    // The separate instance's own session names a different store, so the dead owner's one names nothing it can read.
    std::fs::remove_dir_all(data.0.join("instances").join("20").join("sessions")).unwrap();
    let listed = ipc(&window(&app, "main"), "storage_stores", json!({})).unwrap();
    assert_ne!(state_of_store(&listed, &store), "orphaned", "{listed}");
}

/// Control: the main instance names the same folder orphaned when no session names it, and keeps it when one does.
#[test]
fn the_main_instance_lists_a_store_a_session_names_as_kept_and_one_nobody_names_as_orphaned() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-list-main");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Main, 30);
    let main = window(&app, "main");
    assert_eq!(state_of_store(&ipc(&main, "storage_stores", json!({})).unwrap(), &store), "session");
    let other = store.with_file_name("w-4294967294-2");
    write(&other.join("data.duckdb"), 10);
    assert_eq!(
        state_of_store(&ipc(&main, "storage_stores", json!({})).unwrap(), &other),
        "orphaned"
    );
}

/// M8: a separate instance's clear is refused whole, with the way out; nothing is removed.
#[test]
fn a_separate_instance_cannot_clear_stores() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-clear-separate");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Separate, 20);
    std::fs::remove_dir_all(data.0.join("instances").join("20").join("sessions")).unwrap();
    let err = ipc(
        &window(&app, "main"),
        "storage_stores_clear",
        json!({"ids": [store.file_name().unwrap().to_string_lossy()]}),
    )
    .unwrap_err();
    assert!(err["message"].as_str().unwrap().contains("start Debrief normally"), "{err}");
    assert!(store.is_dir(), "a separate instance's clear removed a store");
}

/// M9: the main instance's clear keeps the store a saved session names, and says why.
#[test]
fn the_main_instances_clear_keeps_the_store_a_session_names() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-clear-main");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Main, 30);
    let id = store.file_name().unwrap().to_string_lossy().into_owned();
    let done = ipc(&window(&app, "main"), "storage_stores_clear", json!({"ids": [id]})).unwrap();
    assert!(store.is_dir(), "the clear removed a store a saved session names: {done}");
    assert!(done["skipped"][0]["reason"].as_str().unwrap().contains("saved session"), "{done}");
}

/// M7: Settings ▸ Storage reads the sources of every instance's sessions, from the disk, in the main instance only.
#[test]
fn the_storage_folders_carry_the_sources_every_instances_sessions_name() {
    use crate::lifecycle::{InstanceScope, Lifecycle, Look, SessionStore};
    let data = TempDir::new("storage-folders-sources");
    let app = test_app_with_commands(None);
    let named = data.0.join("bundles").join("held").join("logs");
    let project = debrief_core::project::ProjectFile {
        version: 1,
        name: "x".into(),
        profile: "name = 'x'".into(),
        sources: vec![named.to_string_lossy().into_owned()],
        ..Default::default()
    };
    // A live separate instance's session, in its own folder.
    SessionStore::new(data.0.join("instances").join("20"))
        .save("main", &project)
        .unwrap();
    let table = |p: u32| if p == 20 || p == 30 { Look::Started(1_000) } else { Look::Gone };
    app.manage(Lifecycle::begin_with(Some(data.0.clone()), false, InstanceScope::Main, 30, &table));
    let read = folders(app.handle()).kept_sources.expect("the main instance reads them");
    assert_eq!(read().unwrap(), vec![named]);
}

/// E5 and finding 10: the main instance's automatic clean-up keeps an aged store a live separate instance adopted, and one a
/// session of the main instance names; an aged orphan goes (the control above).
#[test]
fn main_auto_clean_keeps_an_aged_store_a_live_separate_instance_adopted() {
    use crate::lifecycle::InstanceScope;
    let d = TempDir::new("storage-auto-adopted");
    let (store, config) = old_store_and_policy(&d.0);
    // A separate instance (pid 20, alive) adopted it; the dead owner's pid is in the name.
    let separate = keep_of(&d.0, InstanceScope::Separate, 20);
    separate.adopt_store(&store).unwrap();
    let main = keep_of(&d.0, InstanceScope::Main, 30);
    auto_clean_stores(Some(config), &d.0.join("stores"), &main);
    assert!(store.is_dir(), "the automatic clean-up removed a store a live instance adopted");
}

/// A bundle extraction folder `name` with a file in it, last touched `age` ago.
fn extraction(d: &std::path::Path, name: &str, age: Duration) -> PathBuf {
    let dir = d.join("bundles").join(name);
    write(&dir.join("logs").join("a.log"), 5);
    let when = SystemTime::now() - age;
    for p in [dir.join("logs").join("a.log"), dir.join("logs"), dir.clone()] {
        crate::app_dirs::set_folder_mtime(&p, when).ok();
    }
    dir
}

fn bundle_category(f: &Folders) -> plan::Category {
    plan::categories(f)
        .into_iter()
        .find(|c| c.id == CategoryId::BundleExtracts)
        .unwrap()
}

/// Review finding 5, scenario A: an extraction a separate instance opened a moment ago, named by no session yet (the first
/// autosave has not run), stays; an old one goes.
#[test]
fn an_extraction_touched_within_the_last_day_is_kept_though_no_session_names_it() {
    let d = TempDir::new("storage-bundles-recent");
    let (fresh, old) = (
        extraction(&d.0, "fresh", Duration::from_secs(60)),
        extraction(&d.0, "old", Duration::from_secs(3 * 86_400)),
    );
    let c = bundle_category(&Folders {
        session_start: Some(SystemTime::now()),
        ..bundle_folders(&d.0, true, Some(Vec::new()))
    });
    let r = plan::clear(&c, &AtomicBool::new(false), &mut || {});
    assert!(fresh.is_dir(), "the clear removed an extraction opened a minute ago: {r:?}");
    assert!(!old.exists());
}

/// Scenario B: the keep set is read again before each removal, so an extraction a session starts naming while a long clear
/// runs stays; one that cannot be read at that moment stays too.
#[test]
fn a_session_saved_while_the_bundle_clear_runs_keeps_its_extraction() {
    let d = TempDir::new("storage-bundles-during");
    let held = extraction(&d.0, "held", Duration::from_secs(3 * 86_400));
    let late = std::sync::Arc::new(AtomicBool::new(false));
    let (flag, named) = (late.clone(), held.join("logs"));
    let read: plan::KeptSources = std::sync::Arc::new(move || {
        Some(if flag.load(Ordering::SeqCst) {
            vec![named.clone()]
        } else {
            Vec::new()
        })
    });
    let f = Folders {
        session_start: Some(SystemTime::now()),
        kept_sources: Some(read),
        ..log_folders(&d.0)
    };
    let c = bundle_category(&f);
    assert!(
        c.items.iter().all(|i| i.protect.is_none()),
        "premise: nothing names it when the list is made"
    );
    late.store(true, Ordering::SeqCst);
    let r = plan::clear(&c, &AtomicBool::new(false), &mut || {});
    assert!(held.is_dir(), "the clear used the keep set read before it started: {r:?}");

    // Not known at the moment of the removal (the second read): kept.
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = reads.clone();
    let once: plan::KeptSources = std::sync::Arc::new(move || (counter.fetch_add(1, Ordering::SeqCst) == 0).then(Vec::new));
    let c = bundle_category(&Folders {
        session_start: Some(SystemTime::now()),
        kept_sources: Some(once),
        ..log_folders(&d.0)
    });
    plan::clear(&c, &AtomicBool::new(false), &mut || {});
    assert!(
        held.is_dir(),
        "a keep set that could not be read at the removal did not keep the extraction"
    );
}

/// Finding 6 (without a wire change): a separate instance, whose keep set is not known, still tells a store another process
/// is using from one it cannot judge, and its reasons name the way out.
#[test]
fn an_unknown_keep_set_still_reports_a_running_owner_and_names_the_way_out() {
    let d = TempDir::new("stores-unknown-running");
    write(&d.0.join("main-20-1").join("f"), 1);
    write(&d.0.join("main-21-1").join("f"), 1);
    let alive = |pid: u32| pid == 20;
    let unknown = || None;
    let n = stores::Needs {
        root: &d.0,
        open: &[],
        kept: &unknown,
        unknown: plan::SEPARATE_REFUSAL,
        alive: &alive,
    };
    let l = stores::list(&n, &mut Budget::standard());
    let of = |id: &str| l.folders.iter().find(|f| f.id == id).unwrap().state;
    assert_eq!(of("main-20-1"), stores::StoreState::Running);
    assert_eq!(of("main-21-1"), stores::StoreState::Session);
    let r = stores::clear(&n, &["main-21-1".into()], &AtomicBool::new(false));
    assert!(r.skipped[0].reason.contains("start Debrief normally"), "{r:?}");
}

// ---- what a store or bundle row says when the keep set is not known, one test per sentence (delta review D2) ----

/// A window folder with a session file that is not JSON, below `base` (`sessions/w-bad/session.json`).
fn corrupt_session_in(base: &std::path::Path) {
    std::fs::create_dir_all(base.join("sessions").join("w-bad")).unwrap();
    std::fs::write(
        base.join("sessions").join("w-bad").join(crate::lifecycle::SESSION_FILE),
        "{ not json",
    )
    .unwrap();
}

/// What the store clear and the bundles row of `app` say, and the folder name of the store the session names.
fn unknown_keep_texts(app: &tauri::App<tauri::test::MockRuntime>, store: &std::path::Path, data: &std::path::Path) -> (String, String) {
    let id = store.file_name().unwrap().to_string_lossy().into_owned();
    let done = ipc(&window(app, "main"), "storage_stores_clear", json!({"ids": [id]})).unwrap();
    assert!(store.is_dir(), "a store was removed while the keep set was not known: {done}");
    let reason = done["skipped"][0]["reason"].as_str().unwrap().to_string();
    // The mock app holds no single-instance lock; the main instance is the one under test.
    let f = Folders {
        main_instance: true,
        bundles: Some(data.join("bundles")),
        ..folders(app.handle())
    };
    let row = plan::categories(&f)
        .into_iter()
        .find(|c| c.id == CategoryId::BundleExtracts)
        .unwrap();
    (reason, row.clearable.unwrap_err())
}

/// Main, a saved session of its own cannot be read: the store reason and the bundles row say so and name Sessions ▸ Clear.
#[test]
fn main_says_a_saved_session_cannot_be_read_and_to_clear_sessions() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-unknown-own");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Main, 30);
    corrupt_session_in(&data.0);
    let (reason, row) = unknown_keep_texts(&app, &store, &data.0);
    assert_eq!(reason, plan::MAIN_OWN_UNREADABLE);
    assert_eq!(row, plan::MAIN_OWN_UNREADABLE);
    assert!(
        reason.contains("A saved session cannot be read") && reason.contains("Clear Sessions here (saved sessions are lost)"),
        "{reason}"
    );
    assert!(!reason.contains("Close this window"), "the user is in the main window: {reason}");
}

/// Main, another instance's session cannot be read: the sentence says to quit those windows, not to clear Sessions.
#[test]
fn main_says_another_windows_session_cannot_be_read_and_to_quit_it() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-unknown-other");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Main, 30);
    corrupt_session_in(&data.0.join("instances").join("20"));
    let (reason, row) = unknown_keep_texts(&app, &store, &data.0);
    assert_eq!(reason, plan::MAIN_OTHER_UNREADABLE);
    assert_eq!(row, plan::MAIN_OTHER_UNREADABLE);
    assert!(reason.contains("Quit the other Debrief windows"), "{reason}");
}

/// A separate instance keeps its own sentence, which names who clears and how.
#[test]
fn a_separate_instance_keeps_its_own_sentence_for_the_store_reason() {
    use crate::lifecycle::InstanceScope;
    let data = TempDir::new("storage-unknown-separate");
    let (app, store) = app_with_a_session_store(&data.0, InstanceScope::Separate, 20);
    std::fs::remove_dir_all(data.0.join("instances").join("20").join("sessions")).unwrap();
    let listed = ipc(&window(&app, "main"), "storage_stores", json!({})).unwrap();
    assert_eq!(state_of_store(&listed, &store), "session");
    let keep = app.state::<crate::lifecycle::Lifecycle>().keep_source();
    assert_eq!(plan::unknown_text(Some(&keep)), plan::SEPARATE_REFUSAL);
    assert!(plan::SEPARATE_REFUSAL.contains("start Debrief normally"));
}

/// Delta review D5, N9: a bundle whose own change time lies in the future (a clock set back) is kept, not removed by age.
#[test]
fn an_extraction_with_a_change_time_in_the_future_is_kept() {
    let d = TempDir::new("storage-bundles-future");
    let future = extraction(&d.0, "future", Duration::from_secs(60));
    crate::app_dirs::set_folder_mtime(&future, SystemTime::now() + Duration::from_secs(2 * 86_400)).unwrap();
    // A run start later still, so "opened in this session" does not hold it: only the change-time rule can.
    let c = bundle_category(&Folders {
        session_start: Some(SystemTime::now() + Duration::from_secs(10 * 86_400)),
        ..bundle_folders(&d.0, true, Some(Vec::new()))
    });
    let r = plan::clear(&c, &AtomicBool::new(false), &mut || {});
    assert!(future.is_dir(), "an extraction touched in the future was removed: {r:?}");
}
