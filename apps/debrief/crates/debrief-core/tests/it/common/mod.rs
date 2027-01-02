//! A small invented store behind the `Query` port (fixed events served by `scan` and `page`), shared by the
//! integration tests of code that reads a store only through its ports.
#![allow(dead_code)]

pub mod delegate;

use debrief_core::api::{
    ChartData, ChartRequest, CompletionRequest, ContextRequest, ExportRequest, ExportResult, Facet, FacetRequest, FieldStatsRequest,
    QueryRequest, SourceContext, SourceInfo,
};
use debrief_core::batch::{
    ColumnType, EventBatch, EventBatchBuilder, EventId, EventSchema, EventTime, FieldValue, LevelCode, NewEvent, SourceId,
};
use debrief_core::ports::page::{DataVersion, Earlier, Look, PageKey, Standing};
use debrief_core::ports::{
    BarsReply, BarsRequest, Bounded, EventView, EventsRequest, Filter, LanesReply, LanesRequest, Query, ReadQuery, ReadReply, StoreError,
    StoreResult, SummaryReply, Total,
};
use debrief_core::ql::{Completion, QlError, QlResult, QueryControl};
use debrief_core::{Profile, Workspace};
use serde_json::Map;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

/// One invented event: (ts, level code, source, message, correlation id).
pub type Ev = (Option<i64>, u8, u32, &'static str, Option<&'static str>);

pub fn source_info(id: u32, name: &str, offset_ms: i64) -> SourceInfo {
    let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/serilog-clef");
    let mut ws = Workspace::new(Profile::default_profile()).unwrap();
    ws.open(&[samples]).unwrap();
    let mut info = ws.summary().sources[0].clone();
    info.id = id;
    info.name = name.into();
    info.offset_ms = offset_ms;
    info
}

pub fn batch_of(events: &[Ev], first_id: u64) -> EventBatch {
    let schema = Arc::new(EventSchema::new([("CorrelationId", ColumnType::Utf8)]).unwrap());
    let mut b = EventBatchBuilder::new(schema);
    for (ts, level, source, message, corr) in events {
        let ev = NewEvent {
            time: EventTime::parsed(*ts),
            level: LevelCode::new(*level).unwrap(),
            source: SourceId(*source),
            line: 1,
            ordinal: 1,
            byte_offset: 0,
            message,
            template: None,
            exception: None,
            markers: 0,
            raw: "",
        };
        let fields: Vec<(&str, FieldValue)> = corr.iter().map(|c| ("CorrelationId", FieldValue::Text(c))).collect();
        b.push(&ev, fields).unwrap();
    }
    b.finish().assign_ids(EventId::new(first_id).unwrap()).unwrap()
}

/// A store serving fixed batches (two events per batch) and recording how it was scanned.
pub struct Fake {
    pub events: Vec<Ev>,
    pub sources: Vec<SourceInfo>,
    pub group_by: Vec<String>,
    pub fail_scan: bool,
    pub fail_page: bool,
    pub chunk: usize,
}

impl Fake {
    pub fn new(events: Vec<Ev>) -> Fake {
        Fake {
            events,
            sources: vec![source_info(0, "a.log", 0), source_info(1, "b.log", 0)],
            group_by: vec!["@source".into()],
            fail_scan: false,
            fail_page: false,
            chunk: 2,
        }
    }
}

pub fn unsupported<T>() -> StoreResult<T> {
    Err(StoreError::unsupported("the fake store", "none"))
}

impl Query for Fake {
    fn summary(&self) -> StoreResult<SummaryReply> {
        let timed: Vec<i64> = self.events.iter().filter_map(|e| e.0).collect();
        Ok(SummaryReply {
            total: self.events.len(),
            untimed: self.events.iter().filter(|e| e.0.is_none()).count(),
            from: timed.iter().min().copied(),
            to: timed.iter().max().copied(),
            levels: Default::default(),
            sources: self.sources.clone(),
            unrecognized: vec![],
            too_old: 0,
            fields: debrief_core::ports::Bounded::complete(vec![]),
            default_group_by: self.group_by.clone(),
            marker_kinds: vec![],
            profile_name: String::new(),
        })
    }
    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply> {
        if self.fail_page {
            return Err(StoreError::Invalid("page failed".into()));
        }
        let page = &req.page;
        page.rows_asked()?;
        let key = |(id, e): &(u64, &Ev)| PageKey {
            ts: e.0,
            source: SourceId(e.2),
            ordinal: 1,
            id: EventId::new(*id).unwrap(),
        };
        let mut all: Vec<(u64, &Ev)> = self.events.iter().enumerate().map(|(i, e)| (i as u64, e)).collect();
        all.sort_by_key(key);
        let sought = page.sought(|id| Ok(all.iter().map(key).find(|k| k.id == id)))?;
        let cut = page.cutout(Standing {
            total: all.len() as u64,
            earlier: all.iter().filter(|e| sought.is_some_and(|s| s.holds(&key(e)))).count() as u64,
            own: all.iter().any(|e| sought == Some(Earlier::ThanKey(key(e)))),
        });
        let rows = cut
            .places(all.len() as u64, page.descending)
            .map(|n| &all[n as usize])
            .map(|(id, e)| EventView {
                id: EventId::new(*id).unwrap(),
                ts: e.0,
                ts_state: debrief_core::batch::TsState::Parsed,
                level: debrief_core::model::Level::Information,
                message: e.3.to_string(),
                template: None,
                exception: None,
                fields: Map::new(),
                source: SourceId(e.2),
                source_name: String::new(),
                line: 1,
                ordinal: 1,
                byte_offset: 0,
                group: String::new(),
                markers: vec![],
                search_match: None,
            })
            .collect();
        Look {
            rows,
            place: debrief_core::ports::page::Placed::Cut(cut),
            matches: Total::Exact { n: all.len() as u64 },
            reading_in: false,
            version: DataVersion::new(1),
        }
        .read()
    }
    fn events(&self, _: &EventsRequest) -> StoreResult<debrief_core::ports::EventsReply> {
        unsupported()
    }
    fn timeline_lanes(&self, _: &LanesRequest) -> StoreResult<LanesReply> {
        unsupported()
    }
    fn timeline_bars(&self, _: &BarsRequest) -> StoreResult<BarsReply> {
        unsupported()
    }
    fn facet(&self, _: &FacetRequest) -> StoreResult<Facet> {
        unsupported()
    }
    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&EventBatch) -> ControlFlow<()>) -> StoreResult<()> {
        if self.fail_scan {
            return Err(StoreError::Invalid("scan failed".into()));
        }
        let mut sorted: Vec<Ev> = self
            .events
            .iter()
            .filter(|e| filter.time.span().is_none_or(|span| e.0.is_some_and(|ts| span.contains(ts))))
            .copied()
            .collect();
        sorted.sort_by_key(|e| e.0.unwrap_or(i64::MAX));
        for (i, chunk) in sorted.chunks(self.chunk).enumerate() {
            if visit(&batch_of(chunk, (i * 2) as u64)).is_break() {
                break;
            }
        }
        Ok(())
    }
    fn chart(&self, _: &ChartRequest) -> StoreResult<ChartData> {
        unsupported()
    }
    fn field_stats(&self, _: &FieldStatsRequest) -> StoreResult<Bounded<debrief_core::analysis::FieldStats>> {
        unsupported()
    }
    fn source_context(&self, _: &ContextRequest) -> StoreResult<SourceContext> {
        unsupported()
    }
    fn run_query_with(&self, _: &QueryRequest, _: &QueryControl) -> StoreResult<QlResult> {
        unsupported()
    }
    fn check_query(&self, _: &str) -> StoreResult<Option<QlError>> {
        unsupported()
    }
    fn complete_query(&self, _: &CompletionRequest) -> StoreResult<Bounded<Vec<Completion>>> {
        unsupported()
    }
    fn export(&self, _: &ExportRequest) -> StoreResult<ExportResult> {
        unsupported()
    }
}

/// Runs `f` with panic messages containing "exploded" kept out of the output (the expected panics of the robustness
/// tests). The panic hook is process-wide and the modules of this test binary share one process under `cargo test`,
/// so the swaps are serialised: two overlapping swaps could leave a quieting hook installed for good.
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    static HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _swap = HOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let prev: Arc<dyn Fn(&std::panic::PanicHookInfo) + Send + Sync> = Arc::from(std::panic::take_hook());
    let inner = prev.clone();
    std::panic::set_hook(Box::new(move |info| {
        if !info.to_string().contains("exploded") {
            inner(info)
        }
    }));
    let out = f();
    let _ = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| prev(info)));
    out
}

/// A zip of uncompressed entries written field by field (PKWARE APPNOTE 6.3.10, sections 4.3.7, 4.3.12 and 4.3.16): a
/// local header and the data per entry, the central directory, the end record. Any names, repeated ones too.
pub fn stored_zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    stored_zip_flagged(files, false)
}

/// [`stored_zip`] with the entries written the way streaming tools do when `data_descriptor` is set: general purpose
/// flag bit 3, so the local header holds zero for the CRC-32 and the sizes and a data descriptor follows the data
/// (section 4.3.9). The central directory keeps the real values.
pub fn stored_zip_flagged(files: &[(String, Vec<u8>)], data_descriptor: bool) -> Vec<u8> {
    const DOS_DATE_1980_01_01: u16 = 0x21;
    let flags: u16 = if data_descriptor { 8 } else { 0 };
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let (name, len, offset) = (name.as_bytes(), data.len() as u32, out.len() as u32);
        let common = |b: &mut Vec<u8>, real: bool| {
            for v in [20u16, flags, 0, 0, DOS_DATE_1980_01_01] {
                b.extend(v.to_le_bytes()); // version needed, flags, method (stored), time, date
            }
            let (c, l) = if real || !data_descriptor { (crc.sum(), len) } else { (0, 0) };
            for v in [c, l, l] {
                b.extend(v.to_le_bytes()); // CRC-32, compressed and uncompressed size
            }
            b.extend((name.len() as u16).to_le_bytes());
            b.extend(0u16.to_le_bytes()); // extra field length
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out, false);
        out.extend(name);
        out.extend(data);
        if data_descriptor {
            out.extend(0x0807_4b50u32.to_le_bytes());
            for v in [crc.sum(), len, len] {
                out.extend(v.to_le_bytes());
            }
        }
        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes()); // version made by
        common(&mut central, true);
        for v in [0u16, 0, 0] {
            central.extend(v.to_le_bytes()); // comment length, disk number, internal attributes
        }
        central.extend(0u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name);
    }
    let (start, size, count) = (out.len() as u32, central.len() as u32, files.len() as u16);
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for v in [0u16, 0, count, count] {
        out.extend(v.to_le_bytes()); // this disk, the directory's disk, entries here, entries in all
    }
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment length
    out
}
