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
        main_instance: Some(true),
        waiting_sessions: Vec::new().into(),
        bundle_sources: Ok(Vec::new().into()),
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
    let r = clear_all(&cats, &ids, &AtomicBool::new(false), &mut |s| seen.push(s));
    assert_eq!(r.freed_bytes, 35);
    assert!(!r.cancelled);
    assert_eq!(r.categories.iter().map(|c| c.id).collect::<Vec<_>>(), ids);
    assert_eq!(
        r.categories[2],
        CategoryClearResult::new(CategoryId::Stores),
        "absent categories have nothing to clear"
    );
    let steps = [Step::Looked(1), Step::Item].repeat(items_of(&cats, &ids));
    assert_eq!((seen.len(), seen), (6, steps), "each item is looked at, then done");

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
    let id = ipc(&main, "storage_stores_clear", json!({ "ids": ["not-there"] })).unwrap();
    let end = ipc(&main, "jobs_wait", json!({ "id": id })).unwrap();
    assert_eq!(end["result"]["value"]["skipped"][0]["reason"], "already gone", "{end}");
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

/// A data folder with the store of a process that is gone, which the saved session `w-5` names. `damage` changes the session's file.
fn data_with_a_named_store(name: &str, damage: impl Fn(&std::path::Path)) -> (TempDir, Lifecycle, PathBuf) {
    let d = TempDir::new(name);
    let store = d.0.join("stores").join("w-5-4294967294-1");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("data.duckdb"), "events").unwrap();
    let project = debrief_core::project::ProjectFile {
        version: 1,
        name: "saved".into(),
        profile: "name = 'x'".into(),
        store: Some(store.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let saved = crate::lifecycle::SessionStore::new(d.0.clone()).save("w-5", &project).unwrap();
    damage(&saved);
    let life = Lifecycle::begin(Some(d.0.clone()), false);
    (d, life, store)
}

/// Which bundle a damaged session needs nobody can say, so the bundle of a healthy one is not in danger either.
#[test]
fn no_bundle_is_cleared_while_a_saved_session_cannot_be_read() {
    let (d, life, _) = data_with_a_named_store("storage-bundles", damaged);
    let bundle = d.0.join("bundles").join("old");
    write(&bundle.join("manifest.json"), 40);
    let mut f = log_folders(&d.0);
    f.session_start = Some(SystemTime::now() + Duration::from_secs(60));
    f.bundle_sources = life.session_sources();
    let ids = [CategoryId::BundleExtracts];
    let r = clear_all(&plan::categories(&f), &ids, &AtomicBool::new(false), &mut |_| {});
    let why = r.categories[0].error.clone().unwrap();
    assert!(why.contains("w-5") && why.contains("Session backups"), "{why}");
    assert!(bundle.join("manifest.json").try_exists().unwrap());
    // The way out.
    for folder in ["sessions", "recovered"] {
        std::fs::remove_dir_all(d.0.join(folder)).unwrap();
    }
    f.bundle_sources = life.session_sources();
    let r = clear_all(&plan::categories(&f), &ids, &AtomicBool::new(false), &mut |_| {});
    assert_eq!(r.categories[0].freed_bytes, 40, "{r:?}");
}

/// Through the app's own state: what the clean-up of bundles is given.
#[test]
fn the_clean_up_of_bundles_is_given_what_the_saved_sessions_open() {
    let sources = |damage: fn(&std::path::Path)| {
        let d = TempDir::new("storage-sources");
        let project = debrief_core::project::ProjectFile {
            version: 1,
            name: "saved".into(),
            sources: vec![d.0.join("a.log").to_string_lossy().into_owned()],
            profile: "name = 'x'".into(),
            ..Default::default()
        };
        damage(&crate::lifecycle::SessionStore::new(d.0.clone()).save("w-5", &project).unwrap());
        let life = Lifecycle::begin(Some(d.0.clone()), false);
        let app = crate::test_support::test_app_with(None, |p| p.lifecycle = life);
        (d.0.join("a.log"), folders(app.handle()).bundle_sources)
    };
    let (named, given) = sources(|_| {});
    assert_eq!(given, Ok(vec![named].into()));
    let (_, unread) = sources(damaged);
    assert!(unread.unwrap_err().to_string().contains("w-5"));
}

/// [`clean_stores_at_start`], until its thread has ended: before that a store is there whatever the clean-up does.
fn cleaned_at_start(config: Option<PathBuf>, root: &std::path::Path, life: &Lifecycle) {
    if let Some(started) = clean_stores_at_start(config, root, life) {
        started.join().unwrap();
    }
}

fn damaged(file: &std::path::Path) {
    std::fs::write(file, "{ not json").unwrap();
}

/// Nobody can read a folder as a file, an administrator neither.
fn unreadable(file: &std::path::Path) {
    std::fs::remove_file(file).unwrap();
    std::fs::create_dir(file).unwrap();
}

#[test]
fn a_start_removes_no_store_while_a_saved_session_cannot_be_read() {
    for (name, damage) in [
        ("storage-start-damaged", damaged as fn(&std::path::Path)),
        ("storage-start-unread", unreadable),
    ] {
        let (d, life, store) = data_with_a_named_store(name, damage);
        cleaned_at_start(None, &d.0.join("stores"), &life);
        assert!(store.try_exists().unwrap(), "{name}: the session that could not be read needs it");
    }
}

#[test]
fn a_start_removes_the_stores_no_saved_session_names() {
    let (d, life, store) = data_with_a_named_store("storage-start", |_| {});
    let left = d.0.join("stores").join("w-6-4294967294-1");
    std::fs::create_dir_all(&left).unwrap();
    cleaned_at_start(None, &d.0.join("stores"), &life);
    assert!(store.try_exists().unwrap(), "named by the session");
    assert!(!left.try_exists().unwrap(), "named by nobody");
}

/// When its store can't be reopened, a session goes on in a new one, and what the user pasted stays in the old one as its source.
#[test]
fn a_store_stays_while_a_saved_session_reads_text_that_was_pasted_into_it() {
    let d = TempDir::new("storage-pasted");
    let root = d.0.join("stores");
    let [old, new, left] = ["w-5-4294967294-1", "w-5-4294967294-2", "w-6-4294967294-1"].map(|name| root.join(name));
    let pasted = old.join(debrief_core::paste::PASTE_DIR).join("notes.log");
    for file in [&pasted, &new.join("data.duckdb"), &left.join("data.duckdb")] {
        write(file, 10);
    }
    let project = debrief_core::project::ProjectFile {
        version: 1,
        name: "saved".into(),
        sources: vec![pasted.to_string_lossy().into_owned()],
        profile: "name = 'x'".into(),
        store: Some(new.to_string_lossy().into_owned()),
        ..Default::default()
    };
    crate::lifecycle::SessionStore::new(d.0.clone()).save("w-5", &project).unwrap();
    let life = Lifecycle::begin(Some(d.0.clone()), false);
    cleaned_at_start(None, &root, &life);
    assert!(pasted.try_exists().unwrap(), "the session reads it");
    assert!(new.try_exists().unwrap(), "the session's store");
    assert!(!left.try_exists().unwrap(), "needed by nobody");
    let by_hand = clear_stores(&root, life.session_stores(), &["w-5-4294967294-1".to_string()]);
    assert!(by_hand.removed.is_empty() && pasted.try_exists().unwrap(), "{by_hand:?}");
}

/// The way out: the user's own clean-up names the session that is in the way, and without it the store goes.
#[test]
fn a_clean_up_keeps_the_stores_and_names_the_session_that_cannot_be_read() {
    let (d, life, store) = data_with_a_named_store("storage-clean-up", damaged);
    let root = d.0.join("stores");
    let ids = [store.file_name().unwrap().to_str().unwrap().to_string()];
    let clear = |kept: &Result<NeededStores, SessionUnread>| {
        let needs = stores::Needs {
            root: &root,
            open: Some(&[]),
            kept: kept.as_ref(),
            alive: &process_alive,
        };
        stores::clear(&needs, &ids, &AtomicBool::new(false), &mut |_| {})
    };
    let r = clear(&life.session_stores());
    assert!(r.removed.is_empty() && store.try_exists().unwrap(), "{r:?}");
    let why = &r.skipped[0].reason;
    assert!(why.contains("w-5") && why.contains("Session backups"), "{why}");
    for folder in ["sessions", "recovered"] {
        std::fs::remove_dir_all(d.0.join(folder)).unwrap();
    }
    assert_eq!(clear(&life.session_stores()).removed, ids);
}

/// Clears `ids` as a click does, given what the saved sessions need.
fn clear_stores(root: &std::path::Path, kept: Result<NeededStores, SessionUnread>, ids: &[String]) -> stores::StoreClearResult {
    let needs = stores::Needs {
        root,
        open: Some(&[]),
        kept: kept.as_ref(),
        alive: &process_alive,
    };
    stores::clear(&needs, ids, &AtomicBool::new(false), &mut |_| {})
}

/// A second Debrief beside the main one has sessions of its own and shares the stores folder: neither its start, nor the automatic
/// clean-up, nor a click removes what a session of the main one names.
#[test]
fn a_separate_instance_removes_no_store() {
    use crate::lifecycle::InstanceScope;
    let (d, main, store) = data_with_a_named_store("storage-separate", |_| {});
    let root = d.0.join("stores");
    // Named by no process and unused for long: what the automatic clean-up takes.
    let old = root.join("old-store");
    std::fs::create_dir(&old).unwrap();
    let long_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    crate::app_dirs::set_folder_mtime(&old, long_ago).unwrap();
    let config = d.0.join("config");
    crate::config_store::ConfigStore::new(Some(config.clone()))
        .save(POLICY_FILE, POLICY_VERSION, &stores::StoragePolicy { auto_clean_days: 1 })
        .unwrap();
    let ids = [store.file_name().unwrap().to_str().unwrap().to_string(), "old-store".into()];

    let second = Lifecycle::begin_in(Some(d.0.clone()), false, InstanceScope::Separate);
    let by_hand = clear_stores(&root, second.session_stores(), &ids);
    cleaned_at_start(Some(config.clone()), &root, &second);
    let left = [store.try_exists().unwrap(), old.try_exists().unwrap()];
    assert_eq!(
        (left, by_hand.removed.len()),
        ([true, true], 0),
        "a session of the main instance may name them: {by_hand:?}"
    );
    for kept in &by_hand.skipped {
        assert!(kept.reason.contains("clear them from the other window"), "{kept:?}");
    }

    cleaned_at_start(Some(config), &root, &main);
    assert!(
        store.try_exists().unwrap() && !old.try_exists().unwrap(),
        "the main instance knows its sessions"
    );
}

/// A store that a separate instance left behind does not stay for ever: the next start of the main one removes it once no session
/// names it.
#[test]
fn the_main_instance_removes_the_store_a_separate_one_left() {
    let (d, main, named) = data_with_a_named_store("storage-left-behind", |_| {});
    let root = d.0.join("stores");
    let left = root.join("w-2-4294967293-1");
    std::fs::create_dir(&left).unwrap();
    cleaned_at_start(None, &root, &main);
    assert_eq!((left.try_exists().unwrap(), named.try_exists().unwrap()), (false, true));
}

/// The same for the unpacked bundles, by hand.
#[test]
fn a_separate_instance_clears_no_bundle() {
    use crate::lifecycle::InstanceScope;
    let (d, _main, _) = data_with_a_named_store("storage-separate-bundle", |_| {});
    let bundle = d.0.join("bundles").join("old");
    write(&bundle.join("manifest.json"), 40);
    let mut f = log_folders(&d.0);
    f.session_start = Some(SystemTime::now() + Duration::from_secs(60));
    f.bundle_sources = Lifecycle::begin_in(Some(d.0.clone()), false, InstanceScope::Separate).session_sources();
    let r = clear_all(
        &plan::categories(&f),
        &[CategoryId::BundleExtracts],
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(
        bundle.join("manifest.json").try_exists().unwrap(),
        "a session of the main instance may name it: {r:?}"
    );
    let why = r.categories[0].error.clone().unwrap();
    assert!(why.contains("clear them from the other window"), "{why}");
}

/// The count goes on from one item to the next, and never back.
#[test]
fn the_count_of_what_was_looked_at_never_goes_back() {
    let mut looked = Looked::default();
    let said = [1, 1_001, 2_001, 1, 1_001, 1, 1].map(|n| looked.in_all(n));
    assert_eq!(said, [1, 1_001, 2_001, 2_002, 3_002, 3_003, 3_004]);
}

/// Cancel after the last item was done left nothing out.
#[test]
fn a_cancel_after_the_last_item_is_no_cancelled_clean_up() {
    let d = TempDir::new("storage-late-cancel");
    write(&d.0.join("logs").join("debrief.2026-01-01.log"), 1);
    let cats = plan::categories(&log_folders(&d.0));
    let cancel = AtomicBool::new(false);
    let r = clear_all(&cats, &[CategoryId::Logs], &cancel, &mut |s| {
        cancel.store(s == Step::Item, Ordering::Relaxed);
    });
    assert!(!r.cancelled, "{r:?}");

    let store = d.0.join("stores").join("w-3-1");
    write(&store.join("data.duckdb"), 4);
    let (none, stop) = (NeededStores::from(Vec::new()), AtomicBool::new(false));
    let needs = stores::Needs {
        root: &d.0.join("stores"),
        open: Some(&[]),
        kept: Ok(&none),
        // The look at the last folder: its process runs, so it stays, and nothing is left to do.
        alive: &|_| {
            stop.store(true, Ordering::Relaxed);
            true
        },
    };
    let r = stores::clear(&needs, &["w-3-1".into()], &stop, &mut |_| {});
    assert!(!r.cancelled && r.skipped.len() == 1, "{r:?}");
}
