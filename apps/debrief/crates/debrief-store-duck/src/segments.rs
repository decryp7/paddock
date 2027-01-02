//! Event segments (ADR 0014 R2b notes): events are stored as zstd-compressed Parquet files of about
//! [`SEGMENT_ROWS`] rows under `<store>/segments/`, written by the parse threads in parallel and listed in
//! the `segments` table. Each segment owns a contiguous block of event ids (`first_id .. end_id`), so the
//! ids of a segment are dense and a lookup by id prunes to one file; unused ids at a block's end are never
//! handed out again. A segment rewritten by compaction keeps its rows' ids and spans the blocks it merged.
//!
//! While writing, a segment decides its promoted fields from its first batch ([`crate::promote`]) and
//! collects its field catalog and minute histogram ([`crate::stats`]).
//!
//! A segment is written to `<name>.tmp` and renamed when complete, so a crash leaves no half-written file
//! that a query could read; files that are not in the manifest are deleted when the store is opened.

use crate::promote::Promotion;
use crate::stats::{Bucket, FieldStat, SegmentStats};
use anyhow::{Context, Result};
use debrief_core::batch::{EventBatch, EventSchema};
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Rows of a full segment (16 batches); also the size of the id block a segment reserves.
pub const SEGMENT_ROWS: u64 = 131_072;

/// Rows of a Parquet row group (the unit DuckDB prunes and reads in parallel).
pub const ROW_GROUP_ROWS: usize = 65_536;

/// A segment still being written is closed after this long, so a slow import becomes visible.
pub const SEGMENT_AGE: Duration = Duration::from_secs(2);

/// Folder of the segments in a store folder.
pub const SEGMENTS_DIR: &str = "segments";

/// Extension of a segment being written.
const TMP: &str = "tmp";

fn ordinal() -> u8 {
    crate::b4::ORDINAL.load(std::sync::atomic::Ordering::Relaxed)
}

fn with_ordinal(rb: duckdb::arrow::array::RecordBatch) -> Result<duckdb::arrow::array::RecordBatch> {
    use duckdb::arrow::{array, datatypes as dt};
    if ordinal() == 0 {
        return Ok(rb);
    }
    let line = rb.column_by_name("line").context("no line")?;
    let line = line.as_any().downcast_ref::<array::UInt32Array>().context("line is no u32")?;
    let own: array::UInt64Array = line.iter().map(|l| l.map(u64::from)).collect();
    let mut fields: Vec<dt::Field> = rb.schema().fields().iter().map(|f| f.as_ref().clone()).collect();
    fields.push(dt::Field::new("ordinal", dt::DataType::UInt64, false));
    let mut cols = rb.columns().to_vec();
    cols.push(Arc::new(own));
    Ok(array::RecordBatch::try_new(Arc::new(dt::Schema::new(fields)), cols)?)
}

fn props() -> WriterProperties {
    let b = WriterProperties::builder();
    let b = if ordinal() == 2 {
        let own = parquet::schema::types::ColumnPath::from("ordinal");
        b.set_column_dictionary_enabled(own.clone(), false)
            .set_column_encoding(own, parquet::basic::Encoding::DELTA_BINARY_PACKED)
    } else {
        b
    };
    b.set_compression(Compression::ZSTD(ZstdLevel::default()))
        .set_max_row_group_row_count(Some(ROW_GROUP_ROWS))
        .build()
}

/// The file name of the segment starting at `first_id` (`generation` tells rewritten segments apart).
pub fn file_name(first_id: u64, generation: u64) -> String {
    format!("seg-{first_id:016x}-{generation:04x}.parquet")
}

/// A complete segment, as listed in the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub file: String,
    pub first_id: u64,
    /// One past the last id of the blocks it spans.
    pub end_id: u64,
    pub rows: u64,
    /// Sources with rows in the segment.
    pub sources: BTreeSet<u32>,
    pub promotion: Promotion,
    pub fields: Vec<FieldStat>,
    pub histogram: Vec<(Bucket, u64)>,
    pub b4: crate::b4::Closed,
}

/// A segment being written (by one parse thread, or by compaction).
pub struct SegmentWriter {
    dir: PathBuf,
    file: String,
    schema: Arc<EventSchema>,
    /// Created with the first batch, which decides the promoted fields.
    writer: Option<(ArrowWriter<File>, Promotion)>,
    first_id: u64,
    next_id: u64,
    end_id: u64,
    rows: u64,
    sources: BTreeSet<u32>,
    stats: SegmentStats,
    opened: Instant,
}

impl SegmentWriter {
    /// Starts a segment in `dir` for the ids `first_id .. end_id`.
    pub fn create(dir: &Path, schema: &Arc<EventSchema>, first_id: u64, end_id: u64, generation: u64) -> Result<SegmentWriter> {
        let file = file_name(first_id, generation);
        let tmp = dir.join(&file).with_extension(TMP);
        File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        Ok(SegmentWriter {
            dir: dir.to_path_buf(),
            file,
            schema: schema.clone(),
            writer: None,
            first_id,
            next_id: first_id,
            end_id,
            rows: 0,
            sources: BTreeSet::new(),
            stats: SegmentStats::default(),
            opened: Instant::now(),
        })
    }

    /// Ids left in the block.
    pub fn remaining(&self) -> u64 {
        self.end_id - self.next_id
    }

    /// The first id the next batch gets.
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// Whether the segment has been open for `age`, long enough to be closed early.
    pub fn is_old(&self, age: Duration) -> bool {
        self.opened.elapsed() >= age
    }

    pub fn contains_source(&self, source: u32) -> bool {
        self.sources.contains(&source)
    }

    /// Appends a batch whose ids start at [`SegmentWriter::next_id`]; returns the sources that are new in
    /// this segment.
    pub fn write(&mut self, batch: &EventBatch) -> Result<Vec<u32>> {
        let n = batch.num_rows() as u64;
        anyhow::ensure!(n <= self.remaining(), "a batch of {n} rows does not fit the segment's id block");
        let new = self.append(batch)?;
        self.next_id += n;
        Ok(new)
    }

    /// Appends a batch that keeps its ids (compaction; ids within `first_id .. end_id`).
    pub fn write_existing(&mut self, batch: &EventBatch) -> Result<()> {
        self.append(batch).map(drop)
    }

    fn append(&mut self, batch: &EventBatch) -> Result<Vec<u32>> {
        if self.writer.is_none() {
            let promotion = Promotion::decide(batch);
            let tmp = self.dir.join(&self.file).with_extension(TMP);
            let f = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
            let first = with_ordinal(promotion.apply(batch)?)?;
            let w = ArrowWriter::try_new(f, first.schema(), Some(props())).context("starting a segment")?;
            self.writer = Some((w, promotion));
        }
        let Some((w, promotion)) = self.writer.as_mut() else {
            unreachable!("created above")
        };
        w.write(&with_ordinal(promotion.apply(batch)?)?).context("writing a segment")?;
        self.stats.add(batch);
        self.rows += batch.num_rows() as u64;
        let mut new = Vec::new();
        let mut last = None;
        for r in batch.rows() {
            let s = r.source().0;
            if last != Some(s) {
                last = Some(s);
                if self.sources.insert(s) {
                    new.push(s);
                }
            }
        }
        Ok(new)
    }

    /// Finishes the file and moves it into place.
    pub fn close(self) -> Result<Segment> {
        let tmp = self.dir.join(&self.file).with_extension(TMP);
        let promotion = match self.writer {
            Some((w, promotion)) => {
                let f = w.into_inner().context("finishing a segment")?;
                f.sync_all().context("flushing a segment")?;
                promotion
            }
            None => {
                // Nothing written: an empty segment with the plain schema.
                let f = File::create(&tmp)?;
                let w = ArrowWriter::try_new(f, self.schema.arrow().clone(), Some(props()))?;
                w.into_inner()?.sync_all().context("flushing a segment")?;
                Promotion::default()
            }
        };
        // conformance: write-atomic — a segment is streamed in pieces (never held whole in memory) under one name per writer, which the store lock gives one writer at a time
        std::fs::rename(&tmp, self.dir.join(&self.file)).with_context(|| format!("moving {} into place", tmp.display()))?;
        Ok(Segment {
            fields: self.stats.fields(),
            histogram: self.stats.histogram(),
            b4: self.stats.b4.close(),
            file: self.file,
            first_id: self.first_id,
            end_id: self.end_id,
            rows: self.rows,
            sources: self.sources,
            promotion,
        })
    }

    /// Drops an unfinished segment (an import that failed).
    pub fn discard(self) {
        let tmp = self.dir.join(&self.file).with_extension(TMP);
        drop(self.writer);
        let _ = paddock_env::remove_file(tmp);
    }
}

/// What became of a data file that the store no longer needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removal {
    Gone,
    /// It is still there, for example because a reader has it open: to be tried again.
    Stays,
    /// It is no data file of this store: nobody may delete it for the store.
    NotOurs,
}

/// Whether `name` is the name of a file, and no way to another folder.
pub(crate) fn is_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    !name.contains(['/', '\\']) && matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None))
}

/// Deletes the data file `name` of the store in `store`; the one place that does. A store comes from anywhere, so what its tables name is
/// looked at here, at the moment of the delete: only a file that lies in the store's own folder of data files goes, links resolved.
pub(crate) fn remove(store: &Path, name: &str) -> Removal {
    let own = store
        .canonicalize()
        .and_then(|store| Ok((store.join(SEGMENTS_DIR), store.join(SEGMENTS_DIR).canonicalize()?)));
    let folder = match own {
        Ok((expected, folder)) if expected == folder && is_file_name(name) => folder,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Removal::Gone,
        Err(why) => {
            log::warn!("the data files of a store could not be looked at, so none is deleted: {why}");
            return Removal::Stays;
        }
        Ok(_) => {
            log::warn!("a store names a file to delete that is not in its own folder; it is left alone: {name:?}");
            return Removal::NotOurs;
        }
    };
    // A link goes itself, never what it leads to.
    match paddock_env::remove_file(folder.join(name)) {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => Removal::Stays,
        _ => Removal::Gone,
    }
}

/// Deletes what a crash may have left among the data files of the store in `store`: unfinished segments and files that the manifest does
/// not list. Returns what is still there.
pub fn sweep(store: &Path, listed: &BTreeSet<String>) -> Vec<PathBuf> {
    let dir = store.join(SEGMENTS_DIR);
    let mut left = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(why) => {
            log::warn!("the data files of a store could not be listed, so none is swept: {why}");
            return left;
        }
    };
    for entry in entries {
        let name = match entry {
            Ok(entry) => entry.file_name().to_string_lossy().into_owned(),
            Err(why) => {
                log::warn!("not every data file of a store could be listed, so the rest is not swept: {why}");
                break;
            }
        };
        if !listed.contains(&name) && remove(store, &name) != Removal::Gone {
            left.push(dir.join(name));
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::batch::{EventBatchBuilder, EventId, EventTime, LevelCode, NewEvent, SourceId};

    pub(crate) fn batch(schema: &Arc<EventSchema>, source: u32, n: usize, first: u64) -> EventBatch {
        let mut b = EventBatchBuilder::new(schema.clone());
        for i in 0..n {
            let ev = NewEvent {
                time: EventTime::Parsed(i as i64),
                level: LevelCode::new(2).unwrap(),
                source: SourceId(source),
                line: i as u32 + 1,
                byte_offset: 0,
                message: "m",
                template: None,
                exception: None,
                markers: 0,
                raw: "raw m",
            };
            b.push(&ev, [("K", debrief_core::batch::FieldValue::Text("v"))]).unwrap();
        }
        b.finish().assign_ids(EventId::new(first).unwrap()).unwrap()
    }

    #[test]
    fn segments_are_written_whole_and_swept() {
        let dir_scratch = tempfile::tempdir().unwrap();
        let store = dir_scratch.path();
        let dir = store.join(SEGMENTS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let schema = Arc::new(EventSchema::plain());
        let mut w = SegmentWriter::create(&dir, &schema, 100, 110, 0).unwrap();
        assert_eq!(w.write(&batch(&schema, 3, 4, 100)).unwrap(), [3]);
        assert_eq!(w.write(&batch(&schema, 3, 2, 104)).unwrap(), Vec::<u32>::new());
        assert_eq!((w.next_id(), w.remaining(), w.rows()), (106, 4, 6));
        assert!(w.contains_source(3) && !w.is_old(Duration::MAX));
        assert!(w.write(&batch(&schema, 4, 5, 106)).is_err(), "does not fit the block");
        assert!(dir.join(file_name(100, 0)).with_extension(TMP).is_file(), "written as .tmp");
        let seg = w.close().unwrap();
        assert_eq!((seg.first_id, seg.end_id, seg.rows), (100, 110, 6));
        assert_eq!(seg.promotion.keys, [("K".to_string(), crate::promote::PType::Text)]);
        assert_eq!(seg.fields.len(), 1);
        assert_eq!(seg.histogram.iter().map(|(_, n)| n).sum::<u64>(), 6);
        assert!(dir.join(&seg.file).is_file());
        // An empty segment is a valid file; a discarded one leaves nothing; files not listed are swept.
        let empty = SegmentWriter::create(&dir, &schema, 300, 310, 0).unwrap().close().unwrap();
        assert_eq!(empty.rows, 0);
        SegmentWriter::create(&dir, &schema, 200, 210, 0).unwrap().discard();
        std::fs::write(dir.join("stray.tmp"), b"x").unwrap();
        assert!(sweep(store, &[seg.file.clone()].into()).is_empty());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(&seg.file)]);
    }

    /// What a store names is a file of its own or nothing that it may delete.
    #[test]
    fn only_a_file_among_the_stores_own_data_files_is_deleted() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        let outside = [root.path().join("outside.txt"), store.join("data.duckdb")];
        std::fs::create_dir_all(store.join(SEGMENTS_DIR)).unwrap();
        for file in &outside {
            std::fs::write(file, "x").unwrap();
        }
        let absolute = outside[0].to_string_lossy().into_owned();
        for name in [
            absolute.as_str(),
            "../../outside.txt",
            "../data.duckdb",
            r"..\data.duckdb",
            "..",
            ".",
            "",
            "a/../../data.duckdb",
        ] {
            assert_eq!(remove(&store, name), Removal::NotOurs, "{name}");
        }
        let own = store.join(SEGMENTS_DIR).join("seg.parquet");
        std::fs::write(&own, "x").unwrap();
        assert_eq!(remove(&store, "seg.parquet"), Removal::Gone);
        assert!(!own.try_exists().unwrap());
        assert_eq!(remove(&store, "seg.parquet"), Removal::Gone, "gone already");
        for file in &outside {
            assert!(file.try_exists().unwrap(), "{}", file.display());
        }
    }

    /// A link among the data files goes itself. When the folder of data files is a link, nothing behind it goes.
    #[cfg(unix)]
    #[test]
    fn nothing_behind_a_link_is_deleted() {
        let root = tempfile::tempdir().unwrap();
        let (store, other) = (root.path().join("store"), root.path().join("other"));
        for folder in [store.join(SEGMENTS_DIR), other.clone()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let file = other.join("theirs.parquet");
        std::fs::write(&file, "x").unwrap();
        let link = store.join(SEGMENTS_DIR).join("link.parquet");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(sweep(&store, &BTreeSet::new()).is_empty());
        assert!(link.symlink_metadata().is_err() && file.try_exists().unwrap());

        std::fs::remove_dir(store.join(SEGMENTS_DIR)).unwrap();
        std::os::unix::fs::symlink(&other, store.join(SEGMENTS_DIR)).unwrap();
        assert_eq!(remove(&store, "theirs.parquet"), Removal::NotOurs);
        assert_eq!(sweep(&store, &BTreeSet::new()).len(), 1);
        assert!(file.try_exists().unwrap());
    }
}
