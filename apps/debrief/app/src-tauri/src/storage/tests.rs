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
        kept_sources: Some(Vec::new()),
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
    assert!(refusal.contains("start Debrief normally and clear there"), "{refusal}");
    assert!(stores_clear_refusal(None).is_some(), "no lifecycle: refused");
    assert!(stores_clear_refusal(Some(&keep_of(&d.0, InstanceScope::Main, 30))).is_none());
}

fn bundle_folders(d: &std::path::Path, main_instance: bool, kept: Option<Vec<PathBuf>>) -> Folders {
    Folders {
        main_instance,
        kept_sources: kept,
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
    assert!(e.contains("start Debrief normally and clear there"), "{e}");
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
