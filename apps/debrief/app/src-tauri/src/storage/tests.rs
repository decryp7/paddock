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
        previous_crash: false,
        bundle_sources: Ok(Vec::new()),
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

/// A data folder with the store of a process that is gone, which the saved session `w-5` names. `damage` changes the session's file.
fn data_with_a_named_store(name: &str, damage: impl Fn(&std::path::Path)) -> (TempDir, crate::lifecycle::Lifecycle, PathBuf) {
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
    let life = crate::lifecycle::Lifecycle::begin(Some(d.0.clone()), false);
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
    use tauri::Manager as _;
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
        let app = test_app_with_commands(None);
        assert!(app.manage(crate::lifecycle::Lifecycle::begin(Some(d.0.clone()), false)));
        (d.0.join("a.log"), folders(app.handle()).bundle_sources)
    };
    let (named, given) = sources(|_| {});
    assert_eq!(given, Ok(vec![named]));
    let (_, unread) = sources(damaged);
    assert!(unread.unwrap_err().to_string().contains("w-5"));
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
        clean_stores_at_start(None, &d.0.join("stores"), life.session_stores());
        assert!(store.try_exists().unwrap(), "{name}: the session that could not be read needs it");
    }
}

#[test]
fn a_start_removes_the_stores_no_saved_session_names() {
    let (d, life, store) = data_with_a_named_store("storage-start", |_| {});
    let left = d.0.join("stores").join("w-6-4294967294-1");
    std::fs::create_dir_all(&left).unwrap();
    clean_stores_at_start(None, &d.0.join("stores"), life.session_stores());
    assert!(store.try_exists().unwrap(), "named by the session");
    assert!(!left.try_exists().unwrap(), "named by nobody");
}

/// The way out: the user's own clean-up names the session that is in the way, and without it the store goes.
#[test]
fn a_clean_up_keeps_the_stores_and_names_the_session_that_cannot_be_read() {
    let (d, life, store) = data_with_a_named_store("storage-clean-up", damaged);
    let root = d.0.join("stores");
    let ids = [store.file_name().unwrap().to_str().unwrap().to_string()];
    let clear = |kept: &Result<Vec<PathBuf>, SessionUnread>| {
        let needs = stores::Needs {
            root: &root,
            open: &[],
            kept: kept.as_deref(),
            alive: &process_alive,
        };
        stores::clear(&needs, &ids, &AtomicBool::new(false))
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
