//! Time-window import (ADR 0047): only events inside the window reach the store; old files are not opened.

use crate::common;
use debrief_core::time_span::TimeSpan;

use common::{store_with, TempDir};
use debrief_core::api::{FindingKind, Severity};
use debrief_core::ingest::{ImportWindow, ProblemKind};
use debrief_core::ports::in_logs::{in_logs, InLogs};
use debrief_core::ports::{Analysis, Diagnostics, Ingest, Query};
use debrief_core::PluginRegistry;
use debrief_core::Profile;
use debrief_store_duck::DuckStore;
use std::path::PathBuf;

const HOUR: i64 = 3_600_000;

fn log(dir: &TempDir, name: &str) -> PathBuf {
    let mut text = String::new();
    for h in 0..6 {
        for m in 0..10 {
            text.push_str(&format!("2026-10-14 {h:02}:{:02}:00.000 +00:00 [INF] tick {h}:{m}\n", m * 5));
        }
    }
    let p = dir.0.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

fn total(store: &DuckStore) -> usize {
    store.summary().unwrap().total
}

#[test]
fn only_events_inside_the_window_are_imported() {
    let data = TempDir::new("win-data");
    let file = log(&data, "a.log");
    let dir = TempDir::new("win-store");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    let from = DAY_OF_LOG + 2 * HOUR;
    let to = DAY_OF_LOG + 3 * HOUR + 30 * 60_000;
    store
        .set_import_window(&ImportWindow {
            span: Some(TimeSpan::holding(from, to)),
        })
        .unwrap();
    let report = store.open(std::slice::from_ref(&file)).unwrap().wait().unwrap();
    // 02:00 .. 03:30 inclusive at five-minute steps: 02:00-02:45 (10) + 03:00-03:30 (7).
    assert_eq!(report.events, 17);
    assert_eq!(total(&store), 17);
    let s = store.summary().unwrap();
    assert_eq!((s.from, s.to), (Some(from), Some(to)));
    assert_eq!(s.untimed, 0, "an event without a time is outside any window");
    // What was left out is said, as a note and not as a fault.
    let words = "43 events outside the time window of the import, from 2026-10-14 02:00:00 to 2026-10-14 03:30:00 UTC, were left out";
    let problems = store.problems().unwrap().into_parts().0;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!((problems[0].kind, problems[0].count), (ProblemKind::LeftOut, 43));
    assert_eq!((problems[0].severity, problems[0].detail.as_deref()), (Severity::Info, Some(words)));
    assert_eq!(s.sources[0].problems[0].detail.as_deref(), Some(words));
    // What was not read may hold the text; what was found is found.
    assert!(matches!(in_logs(&store, "tick 2:1"), InLogs::Found));
    match in_logs(&store, "tick 5:1") {
        InLogs::NotKnown(why) => assert!(why.ends_with(words), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// Such a log was read, and it is not a file that nobody could read.
#[test]
fn a_log_with_all_events_outside_the_window_is_there_and_says_why_it_is_empty() {
    let data = TempDir::new("win-data5");
    let file = log(&data, "a.log");
    let dir = TempDir::new("win-store5");
    let (store, _) = store_with(&dir, Profile::default_profile(), &[]).unwrap();
    store
        .set_import_window(&ImportWindow {
            span: Some(TimeSpan::up_to(DAY_OF_LOG - HOUR)),
        })
        .unwrap();
    let report = store.open(&[file]).unwrap().wait().unwrap();
    assert!(report.unrecognized.is_empty(), "{:?}", report.unrecognized);
    assert_eq!((report.sources.len(), report.events), (1, 0));
    let problems = store.problems().unwrap().into_parts().0;
    assert_eq!((problems[0].kind, problems[0].count), (ProblemKind::LeftOut, 60));
    assert!(
        problems[0].detail.as_deref().unwrap().contains("up to 2026-10-13 23:00:00 UTC"),
        "{problems:?}"
    );
}

#[test]
fn an_open_ended_window_and_clearing_it() {
    let data = TempDir::new("win-data2");
    let file = log(&data, "b.log");
    let dir = TempDir::new("win-store2");
    let (store, _) = store_with(&dir, Profile::default_profile(), &[]).unwrap();
    store
        .set_import_window(&ImportWindow {
            span: Some(TimeSpan::since(DAY_OF_LOG + 5 * HOUR)),
        })
        .unwrap();
    assert_eq!(store.open(std::slice::from_ref(&file)).unwrap().wait().unwrap().events, 10);
    store.clear().unwrap();
    store.set_import_window(&ImportWindow::default()).unwrap();
    assert_eq!(store.open(&[file]).unwrap().wait().unwrap().events, 60);
}

#[test]
fn files_that_stopped_growing_before_the_window_are_not_read() {
    let data = TempDir::new("win-data4");
    let old = log(&data, "old.log");
    let fresh = log(&data, "fresh.log");
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let dir = TempDir::new("win-store4");
    let (store, _) = store_with(&dir, Profile::default_profile(), &[]).unwrap();
    store
        .set_import_window(&ImportWindow {
            span: Some(TimeSpan::since(DAY_OF_LOG)),
        })
        .unwrap();
    let report = store.open(&[old, fresh]).unwrap().wait().unwrap();
    assert_eq!(
        report.sources.len(),
        1,
        "{:?}",
        report.sources.iter().map(|s| &s.name).collect::<Vec<_>>()
    );
    assert!(report.sources[0].name.ends_with("fresh.log"));
    assert!(report.unrecognized.is_empty(), "skipping by age is not a failure");
    assert_eq!(
        report.notices,
        [
            "files that were not opened, because they were last changed before the time window of the import, from 2026-10-14 00:00:00 UTC on: 1"
        ]
    );
}

/// The summary's number of files that were too old to be opened, and what a search for a text of the old one says.
fn old_file(store: &DuckStore) -> (usize, InLogs) {
    (store.summary().unwrap().too_old, in_logs(store, "only here"))
}

/// Nobody looked into a file that is too old, so nobody can say that a text doesn't stand in the logs. The store knows it after it
/// is opened again and after a reload that was cancelled, and until an import comes to the file.
#[test]
fn planted_age_in_logs() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn planted_age_finding() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn planted_age_notice() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn planted_age_kept() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn planted_age_forever() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn planted_age_aside() {
    a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at();
}

#[test]
fn a_file_that_was_too_old_to_be_opened_is_not_taken_for_looked_at() {
    let data = TempDir::new("win-data5");
    let (old, fresh) = (data.0.join("old.log"), log(&data, "fresh.log"));
    std::fs::write(&old, "2026-10-10 08:00:00.000 +00:00 [INF] only here\n").unwrap();
    let last_change = std::time::UNIX_EPOCH + std::time::Duration::from_millis((DAY_OF_LOG - 4 * 24 * HOUR) as u64);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(last_change)
        .unwrap();
    let dir = TempDir::new("win-store5");
    let not_known = |store: &DuckStore, when: &str| match old_file(store) {
        (1, InLogs::NotKnown(why)) => assert!(why.contains("because of their age: 1"), "{when}: {why}"),
        other => panic!("{when}: {other:?}"),
    };

    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    let since = |span| store.set_import_window(&ImportWindow { span }).unwrap();
    since(Some(TimeSpan::since(DAY_OF_LOG)));
    store.open(std::slice::from_ref(&data.0)).unwrap().wait().unwrap();
    not_known(&store, "after the import");
    let all = debrief_core::api::QueryRequest { query: Default::default() };
    let found = store.overview(&all).unwrap().into_parts().0;
    assert!(
        found
            .iter()
            .any(|f| f.kind == FindingKind::FileNotOpened && f.detail.ends_with("without the window") && f.detail.contains(": 1.")),
        "{found:?}"
    );
    let report = store.reload().unwrap().wait().unwrap();
    assert!(
        report.notices.iter().any(|n| n.starts_with("files that were not opened")),
        "{report:?}"
    );
    not_known(&store, "after a reload");
    let reload = store.reload().unwrap();
    store.progress().cancel();
    drop(reload.wait());
    not_known(&store, "after a reload that was cancelled");
    store.open(std::slice::from_ref(&fresh)).unwrap().wait().unwrap();
    not_known(&store, "after an import of another file");

    since(None);
    store.open(std::slice::from_ref(&data.0)).unwrap().wait().unwrap();
    assert!(matches!(old_file(&store), (0, InLogs::Found)), "{:?}", old_file(&store));
}

/// The store is opened again in another program.
#[test]
fn planted_age_loaded() {
    a_store_that_is_opened_again_knows_of_the_files_that_were_too_old();
}

#[test]
fn a_store_that_is_opened_again_knows_of_the_files_that_were_too_old() {
    let data = TempDir::new("win-data6");
    let old = log(&data, "old.log");
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let dir = TempDir::new("win-store6");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store
        .set_import_window(&ImportWindow {
            span: Some(TimeSpan::since(DAY_OF_LOG)),
        })
        .unwrap();
    store.open(std::slice::from_ref(&old)).unwrap().wait().unwrap();
    drop(store);
    let again = DuckStore::open(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    assert!(matches!(old_file(&again), (1, InLogs::NotKnown(_))), "{:?}", old_file(&again));
    assert!(again.summary().unwrap().unrecognized.is_empty(), "skipping by age is not a failure");
    again.clear().unwrap();
    assert_eq!(old_file(&again).0, 0);
}

/// 2026-10-14 00:00:00 UTC in epoch ms.
const DAY_OF_LOG: i64 = 1_791_936_000_000;
