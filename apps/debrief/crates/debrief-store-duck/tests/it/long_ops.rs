//! Long store operations: saving the project (export), compacting and rebuilding the index report progress, can be
//! cancelled, and leave the store consistent.

use crate::common;

use common::{samples, store_with, TempDir};
use debrief_core::package::{part_path, ProjectManifest};
use debrief_core::ports::{Ingest, Maintain, MaintenanceAction, Query, Search, StoreError};
use debrief_core::ql::QueryControl;
use debrief_core::Profile;
use std::time::Duration;

fn opened(tag: &str) -> (TempDir, debrief_store_duck::DuckStore, usize) {
    let dir = TempDir::new(tag);
    let (store, report) = store_with(&dir, Profile::default_profile(), &[samples().join("serilog-clef")]).unwrap();
    store.wait_for_index(Duration::from_secs(60)).unwrap();
    (dir, store, report.events)
}

#[test]
fn a_cancelled_save_leaves_no_partial_file_and_the_store_still_works() {
    let (dir, store, events) = opened("save-cancel");
    let out = dir.0.join("saved.debriefz");
    let control = QueryControl::new();
    control.cancel();
    let mut manifest = ProjectManifest::default();
    let err = control.scope(|| store.export_project(&mut manifest, &out)).unwrap_err();
    assert_eq!(err, StoreError::Cancelled);
    assert!(!out.exists() && !part_path(&out).exists(), "no partial file");
    assert!(
        !dir.0
            .join("tmp")
            .read_dir()
            .is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("export-")))),
        "the working copy is gone"
    );
    assert_eq!(store.summary().unwrap().total, events);
    // A later save is not affected, reports its bytes and writes the archive.
    let control = QueryControl::new();
    let bytes = control.scope(|| store.export_project(&mut manifest, &out)).unwrap();
    assert!(bytes > 0 && out.exists() && !part_path(&out).exists());
    assert!(control.progress().done > 0, "the archive's bytes were counted");
}

#[test]
fn cancelled_maintenance_changes_nothing() {
    let (_dir, store, events) = opened("maintain-cancel");
    let control = QueryControl::new();
    control.cancel();
    for action in [MaintenanceAction::Compact, MaintenanceAction::RebuildIndex] {
        let err = control.scope(|| store.maintain(action)).unwrap_err();
        assert_eq!(err, StoreError::Cancelled, "{action:?}");
    }
    // The index was not emptied by the cancelled rebuild.
    let status = store.index_status().unwrap();
    assert!(status.ready && status.indexed as usize == events, "{status:?}");
    assert_eq!(store.summary().unwrap().total, events);
}

#[test]
fn a_rebuild_reports_progress_until_the_index_covers_every_event() {
    let (_dir, store, events) = opened("rebuild-progress");
    let r = store.maintain(MaintenanceAction::RebuildIndex).unwrap();
    assert!(r.message.contains("again"), "{r:?}");
    let mut last = 0;
    let started = std::time::Instant::now();
    loop {
        let s = store.index_status().unwrap();
        assert_eq!(s.total as usize, events);
        assert!(s.indexed <= s.total, "{s:?}");
        if s.ready {
            // Ready is only reported once every event is searchable.
            assert_eq!(s.indexed as usize, events, "{s:?}");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "indexing did not finish: {s:?}");
        last = last.max(s.indexed);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(last as usize <= events);
}

/// Writes the first event, and then the user cancels.
struct CancelledHalfway;
impl debrief_core::export::Exporter for CancelledHalfway {
    fn id(&self) -> &'static str {
        "halfway"
    }
    fn name(&self) -> &'static str {
        "Cancelled halfway"
    }
    fn extension(&self) -> &'static str {
        "txt"
    }
    fn export(
        &self,
        rows: &mut dyn Iterator<Item = debrief_core::export::ExportRow<'_>>,
        out: &mut dyn std::io::Write,
    ) -> anyhow::Result<usize> {
        out.write_all(rows.next().unwrap().record.message.repeat(10_000).as_bytes())?;
        QueryControl::current().unwrap().cancel();
        Ok(1 + rows.count())
    }
}

#[test]
fn planted_cancel_says() {
    a_cancelled_export_leaves_the_older_file_as_it_is();
}

#[test]
fn a_cancelled_export_leaves_the_older_file_as_it_is() {
    let logs = TempDir::new("export-cancel-logs");
    let line = "2026-10-14 10:00:00 INFO a request was handled\n";
    std::fs::write(logs.0.join("app.log"), line.repeat(5_000)).unwrap();
    let dir = TempDir::new("export-cancel-store");
    let mut registry = debrief_core::PluginRegistry::new();
    registry.add_exporter(std::sync::Arc::new(CancelledHalfway)).unwrap();
    let notes = TempDir::new("export-cancel-notes");
    let options = debrief_store_duck::StoreOptions {
        part_notes: Some(paddock_env::PartNotes::watch(&notes.0, |_| ())),
        ..Default::default()
    };
    let store = debrief_store_duck::DuckStore::create_with(&dir.0, Profile::default_profile(), registry, options).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let out_dir = TempDir::new("export-cancel-out");
    let out = out_dir.0.join("events.txt");
    std::fs::write(&out, "older").unwrap();
    let request = debrief_core::api::ExportRequest {
        query: Default::default(),
        format: "halfway".into(),
        path: out.to_string_lossy().into_owned(),
        descending: false,
        redact: false,
        overwrite: true,
    };
    let stopped = QueryControl::new().scope(|| store.export(&request));
    assert_eq!(stopped.map(|_| ()), Err(debrief_core::ports::StoreError::Cancelled));
    assert_eq!(std::fs::read(&out).unwrap(), b"older");
    assert_eq!(std::fs::read_dir(&out_dir.0).unwrap().count(), 1);
}
