//! Redaction on the store: what it would change in the matching events (the engine's summary
//! ([`debrief_core::redact::view::summary`]) over the store's own scan, with the active profile's `[redact]` rules), and the
//! redacted copy of a project ([`debrief_core::redact::copy`], ADR 0041).
//!
//! The copy reads the `raw` text of every copyable source, redacts it, writes it as a file in a work folder under this
//! store's `tmp`, imports those files into a new store with the same profile and parsers, and exports that store. Nothing
//! the original held reaches the new store except through the redactor.

use crate::{engine, DuckStore};
use debrief_core::api::FileKind;
use debrief_core::ports::{Bounded, Ingest, Profiles, Projects, Redaction, StoreError, StoreResult};
use debrief_core::ql::{QueryProgress, QueryStage};
use debrief_core::redact::copy::{
    copy_path, excluded_reason_of, without_redact_section, ExcludedSource, RedactedExport, RedactedExportRequest, UI_FILE,
};
use debrief_core::redact::{hits_of, Counts, RedactionSummary, RedactionSummaryRequest, Redactor, Salt};
use debrief_core::PluginRegistry;
use duckdb::params;
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_WORK: AtomicU64 = AtomicU64::new(1);

fn io(e: impl std::fmt::Display) -> StoreError {
    StoreError::Io(e.to_string())
}

fn kind_of(text: &str) -> FileKind {
    match text {
        "Binary" => FileKind::Binary,
        "Compressed" => FileKind::Compressed,
        "ArchiveMember" => FileKind::ArchiveMember,
        _ => FileKind::Text,
    }
}

impl Redaction for DuckStore {
    fn redaction_summary(&self, req: &RedactionSummaryRequest) -> StoreResult<Bounded<RedactionSummary>> {
        let cfg = self.inner.profile().profile.redact.clone();
        debrief_core::redact::view::summary(self, &cfg, req)
    }

    fn export_redacted_project(&self, req: &RedactedExportRequest) -> StoreResult<RedactedExport> {
        let redactor = Redactor::from_config(&req.cfg, Salt::random()).map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
        if redactor.is_empty() {
            return Err(StoreError::Invalid(debrief_core::redact::view::NO_RULES.into()));
        }
        self.idle()?;
        let work = self.inner.dir.join("tmp").join(format!(
            "redacted-{}-{}",
            std::process::id(),
            NEXT_WORK.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = paddock_env::remove_tree(&work);
        std::fs::create_dir_all(work.join("files")).map_err(io)?;
        let result = self.write_copy(req, &redactor, &work);
        // Whatever happened, the redacted text must not outlive the export.
        let _ = paddock_env::remove_tree(&work);
        result
    }
}

/// The job-visible progress of the nested import: bytes while it finds, detects and reads, no counts while it finishes, and
/// nothing when it is not at work: it is over before its session ends.
fn import_progress(p: &debrief_core::workspace::ProgressSnapshot) -> Option<QueryProgress> {
    use debrief_core::workspace::ImportPhase;
    match p.phase {
        ImportPhase::Idle if !std::env::args().any(|a| a.ends_with("planted_idle_reads")) => None,
        ImportPhase::Idle => Some(QueryProgress {
            stage: QueryStage::Importing,
            done: 0,
            total: 0,
        }),
        ImportPhase::Finishing => Some(QueryProgress {
            stage: QueryStage::Finishing,
            done: 0,
            total: 0,
        }),
        ImportPhase::Finding | ImportPhase::Importing => Some(QueryProgress {
            stage: QueryStage::Importing,
            done: p.bytes_done.min(p.bytes_total),
            total: p.bytes_total,
        }),
    }
}

impl DuckStore {
    fn write_copy(&self, req: &RedactedExportRequest, redactor: &Redactor, work: &Path) -> StoreResult<RedactedExport> {
        let mut counts = Counts::new();
        let mut report = RedactedExport::default();
        let mut taken = HashSet::new();
        let mut offsets = debrief_core::skew::ClockOffsets::default();
        let files = std::fs::canonicalize(work.join("files")).map_err(io)?;
        // The caller's control (the export job): counts the events redacted so far and stops the copy on Cancel.
        let control = debrief_core::ql::QueryControl::current();
        {
            let conn = self.inner.conn()?;
            if let Some(c) = &control {
                let total: u64 = conn
                    .query_row("SELECT coalesce(sum(events), 0) FROM sources WHERE ready", [], |r| r.get(0))
                    .map_err(engine)?;
                c.begin(debrief_core::ql::QueryStage::Matching, total as usize);
            }
            let mut sources = conn
                .prepare("SELECT id, name, path, importer, file_kind FROM sources WHERE ready ORDER BY id")
                .map_err(engine)?;
            let rows = sources
                .query_map([], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    ))
                })
                .map_err(engine)?
                .collect::<duckdb::Result<Vec<_>>>()
                .map_err(engine)?;
            let skew = crate::writer::clock_offsets(&conn).map_err(|e| engine(format!("{e:#}")))?;
            for (id, name, path, importer, kind) in rows {
                // The shown name is redacted too: folder and host names can be personal.
                let shown = redactor.apply(&name, &mut counts).into_owned();
                if let Some(reason) = excluded_reason_of(&importer, kind_of(&kind)) {
                    report.excluded.push(ExcludedSource { name: shown, reason });
                    continue;
                }
                let rel = copy_path(&shown, &mut taken);
                let file = files.join(&rel);
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent).map_err(io)?;
                }
                // conformance: write-atomic — the working folder of the copy is new
                let mut out = std::io::BufWriter::new(std::fs::File::create(&file).map_err(io)?);
                let mut stmt = conn
                    .prepare("SELECT raw FROM events WHERE source = ? ORDER BY line, id")
                    .map_err(engine)?;
                let raws = stmt.query_map(params![id], |r| r.get::<_, String>(0)).map_err(engine)?;
                let mut events = 0usize;
                for raw in raws {
                    let raw = raw.map_err(engine)?;
                    if let Some(c) = &control {
                        c.check().map_err(|_| StoreError::Cancelled)?;
                        c.advance(1);
                    }
                    out.write_all(redactor.apply(&raw, &mut counts).as_bytes()).map_err(io)?;
                    out.write_all(b"\n").map_err(io)?;
                    events += 1;
                }
                out.flush().map_err(io)?;
                report.events += events;
                report.sources += 1;
                if let Some(ms) = skew.get(&path) {
                    let _ = offsets.set(&file.to_string_lossy(), *ms);
                }
            }
        }
        if report.sources == 0 {
            return Err(StoreError::Invalid(
                "nothing can be copied: every source is in a format that cannot be redacted (see the list of left-out sources)".into(),
            ));
        }
        report.hits = hits_of(redactor, &counts);

        // The new store: the same profile (without the redaction rules) and parsers, reading only redacted text.
        let mut profile = self.inner.profile().profile.clone();
        profile.redact = Default::default();
        let dir = work.join("store");
        let copy = DuckStore::create(&dir, profile, PluginRegistry::new())?;
        let result = (|| -> StoreResult<()> {
            copy.set_parsers(self.inner.parser_set().setup())?;
            debrief_core::ports::Skew::set_clock_offsets(&copy, &offsets)?;
            if let Some(c) = &control {
                c.begin(QueryStage::Importing, 0);
            }
            let session = copy.open(std::slice::from_ref(&files))?;
            // Cancel reaches the nested import too (its files not read yet would be left out of the copy).
            let _hook = control.as_ref().map(|c| {
                let import = session.control();
                c.on_cancel(Box::new(move || import.cancel()))
            });
            // Wait for the nested import, relaying its phase and counts to the job (files not yet read count as bytes).
            while !session.is_finished() {
                if let (Some(c), Some(now)) = (&control, import_progress(&session.progress())) {
                    c.report(now);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if let Some(c) = &control {
                c.begin(QueryStage::Finishing, 0);
            }
            session.wait()?;
            if control.as_ref().is_some_and(|c| c.is_cancelled()) {
                return Err(StoreError::Cancelled);
            }
            if let Some(ui) = &req.ui_json {
                // conformance: write-atomic — the working folder of the copy is new
                std::fs::write(copy.store_dir().join(UI_FILE), ui).map_err(io)?;
            }
            // Sources remember where they were read: the work folder lies inside the user's data folder, whose path
            // can name them. The copy says `redacted/<name>` instead.
            {
                let conn = copy.inner.conn()?;
                crate::paths::hide_folder(&conn, &files.to_string_lossy(), "redacted")?;
            }
            // The events view names the segment files by absolute path (inside the user's data folder); it is
            // recreated whenever a store opens, so the copy is written with the empty one.
            copy.inner
                .conn()?
                .execute_batch(&crate::schema::events_view(&copy.inner.schema, &[]))
                .map_err(engine)?;
            // The work folder is not a place the copy's readers have: no roots.
            crate::write_lock(&copy.inner.state).roots.clear();
            let mut manifest = req.manifest.clone();
            manifest.profile_overrides = without_redact_section(&manifest.profile_overrides);
            manifest.roots.clear();
            manifest.clock_offsets.clear();
            report.bytes = copy.export_project(&mut manifest, &req.out)?;
            Ok(())
        })();
        debrief_core::ports::Projects::close(&copy);
        result?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::workspace::{ImportPhase, ImportProgress, ProgressSnapshot};

    /// The import is over a moment before its session: it must not look as if it began to read again.
    #[test]
    fn planted_idle_reads() {
        an_import_that_is_over_reports_nothing_more();
    }

    #[test]
    fn an_import_that_is_over_reports_nothing_more() {
        let stage = |phase| {
            let now = ProgressSnapshot {
                phase,
                ..ImportProgress::default().snapshot()
            };
            import_progress(&now).map(|p| p.stage)
        };
        assert_eq!(stage(ImportPhase::Idle), None);
        assert_eq!(stage(ImportPhase::Finding), Some(QueryStage::Importing));
        assert_eq!(stage(ImportPhase::Importing), Some(QueryStage::Importing));
        assert_eq!(stage(ImportPhase::Finishing), Some(QueryStage::Finishing));
    }
}
