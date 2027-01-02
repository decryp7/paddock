//! The `Analysis` port and the analyses of the `Query` port (charts, field statistics): the engine's
//! pure analyses fed with events streamed from the database in time order ([`EventStream`]), so no
//! result needs every event in memory at once. Results of the costly analyses are cached in the
//! database per data version and canonical query (engine review finding 18).

use crate::read::{count, minutes, Ctx};
use crate::results::{self, Asked};
use crate::sql::{expr_sql, group_key_expr, lit, number_expr, order_by, row_columns, rows_sql, text_expr, Columns, SqlFilter, FROM};
use crate::{engine, event_id, lock, DuckStore, Inner};
use debrief_core::analysis::moment::{findings, moment_queries, trace_summaries, MetricCollector, MomentBuilder, OverviewInputs};
use debrief_core::analysis::run::AnalysisRunId;
use debrief_core::analysis::{self, Anomaly, AnomalyConfig, CompareConfig, Comparison, FieldStats, LastWords, RequestSpan};
use debrief_core::api::{
    AnalysisCoverage, ChartData, ChartRequest, CompareRequest, CorrelateRequest, FieldStatsRequest, Finding, LastWordsRequest,
    LifecycleEvent, LogLook, MomentRequest, MomentSummary, QueryRequest, RequestsRequest, TraceRequest,
};
use debrief_core::batch::{EventBatch, EventId, EventSchema, BATCH_ROWS};
use debrief_core::chart::{chart_defs, chart_value, parse_y, Agg, Buckets, SeriesBuilder};
use debrief_core::exceptions::{self, ExceptionGroup};
use debrief_core::limits::{self, FieldPath, Selection as Kept, CHART_MARKS, CORRELATED, EVENTS, PATTERNS, RESULT_ROWS};
use debrief_core::patterns::{self, MinerConfig, Pattern, PatternMiner};
use debrief_core::ports::{page::DataVersion, Analysis, AnalysisRun, Bounded, Cut, Filter, StoreError, StoreResult, TracesReply};
use debrief_core::profile::compile_conditions;
use debrief_core::ql::{Expr, QueryControl};
use debrief_core::query::{CompiledQuery, Times, MAX_QUERY_SOURCES};
use debrief_core::row::{to_record, ArrowRow, BatchSlots, FieldKeys, OwnedRow, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::arrow::array::{RecordBatch, StructArray};
use duckdb::{Connection, Statement};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;

/// Most events one analysis looks at; the coverage says when it stopped early.
pub const MAX_ANALYSED: usize = EVENTS.limit() as usize;

/// Most events of its window the Moment (an interactive summary) reads, in time order; the coverage says when
/// it stopped early. 2M events took 15-30 s and 300 MB at 10M events.
pub const MOMENT_EVENTS: usize = limits::MOMENT_EVENTS.limit() as usize;

/// The events a compiled filter selects, as an SQL condition; `keep` must outlive its use.
struct Selection {
    condition: String,
    keep: Vec<Arc<crate::hits::HitsFile>>,
}

/// How an analysis reads its events.
pub(crate) struct Read<'a> {
    /// An extra SQL condition.
    pub extra: Option<&'a str>,
    /// In time order (else in storage order: cheaper, for analyses that do not depend on order).
    pub ordered: bool,
    pub columns: Columns,
    /// Most events read.
    pub limit: usize,
}

impl Read<'_> {
    fn ordered(columns: Columns) -> Read<'static> {
        Read {
            extra: None,
            ordered: true,
            columns,
            limit: MAX_ANALYSED,
        }
    }

    fn unordered(columns: Columns) -> Read<'static> {
        Read {
            extra: None,
            ordered: false,
            columns,
            limit: MAX_ANALYSED,
        }
    }
}

/// Most events a correlation lists.
const MAX_CORRELATED: u64 = CORRELATED.limit();

/// Events read in time order a window of time at a time (see [`EventStream::ordered`]).
struct Chunks<'c> {
    conn: &'c Connection,
    /// `SELECT <columns> FROM <events> WHERE (<filter>)`; a window adds its time range and the order.
    select: String,
    /// The windows' conditions, in time order (untimed events last).
    windows: Vec<String>,
    next: usize,
    /// How many events the stream's statement selects.
    total: u64,
    /// Newest first: the windows run backwards, each sorted descending.
    descending: bool,
}

/// Events per window of a time-ordered stream (from the kept counts: whole minutes, a busy minute
/// split into equal parts), so DuckDB sorts a window within its memory limit.
const WINDOW_EVENTS: u64 = 100_000;

impl<'c> Chunks<'c> {
    /// The windows of time over every event: `e.ts` ranges with about `per` of the `matched` events each
    /// (assuming they spread like all events), then the untimed events.
    fn windows(conn: &Connection, per: u64, matched: u64) -> StoreResult<Vec<String>> {
        let mut stmt = conn.prepare(&minutes::sql(&minutes::Ask::PerMinute)).map_err(engine)?;
        let minutes = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u64>(1)?)))
            .map_err(engine)?
            .collect::<duckdb::Result<Vec<_>>>()
            .map_err(engine)?;
        let all: u64 = minutes.iter().map(|m| m.1).sum();
        let per = (per as u128 * all as u128 / matched.max(1) as u128).clamp(per as u128, u64::MAX as u128) as u64;
        Ok(time_windows(&minutes, per))
    }

    /// The statement of the next window, or `None` after the last.
    fn next_statement(&mut self) -> Option<duckdb::Result<Statement<'c>>> {
        let index = if self.descending {
            self.windows.len().checked_sub(self.next + 1)?
        } else {
            self.next
        };
        let window = self.windows.get(index)?;
        self.next += 1;
        let sql = format!("{} AND {window} {}", self.select, order_by(self.descending));
        Some(self.conn.prepare(&sql).and_then(|mut stmt| {
            let _ = stmt.stream_arrow([])?;
            Ok(stmt)
        }))
    }
}

/// Conditions on `e.ts` that split time into windows of about `per` events each from per-minute counts
/// (minutes in order), then `e.ts IS NULL`; together they cover every event exactly once.
fn time_windows(minutes: &[(i64, u64)], per: u64) -> Vec<String> {
    const MINUTE: i64 = 60_000;
    let per = per.max(1);
    // Window starts (ms); the first is open below, the last open above.
    let mut starts: Vec<i64> = Vec::new();
    let mut acc = 0u64;
    for &(minute, n) in minutes {
        let start = minute.saturating_mul(MINUTE);
        if n > per {
            // A busy minute: equal parts of it, and the next window starts after it.
            let parts = n.div_ceil(per).min(MINUTE as u64) as i64;
            starts.extend((0..parts).map(|k| start + k * MINUTE / parts));
            starts.push(start + MINUTE);
            acc = 0;
        } else {
            if acc + n > per && acc > 0 {
                starts.push(start);
                acc = 0;
            }
            acc += n;
        }
    }
    starts.sort_unstable();
    starts.dedup();
    let mut windows = Vec::with_capacity(starts.len() + 2);
    let mut lower: Option<i64> = None;
    for &s in &starts {
        windows.push(match lower {
            None => format!("e.ts < {s}"),
            Some(l) => format!("e.ts >= {l} AND e.ts < {s}"),
        });
        lower = Some(s);
    }
    windows.push(match lower {
        None => "e.ts IS NOT NULL".to_string(),
        Some(l) => format!("e.ts >= {l}"),
    });
    windows.push("e.ts IS NULL".to_string());
    windows
}

/// Matching events of one statement, in its order, one owned row at a time (the wide `raw` column is
/// not read). Rows past `limit` are counted but not yielded; an engine error or a cancel ends the
/// stream and is returned by [`EventStream::finish`].
pub(crate) struct EventStream<'c> {
    stmt: Statement<'c>,
    /// The chunks still to read of a time-ordered stream.
    chunks: Option<Chunks<'c>>,
    /// Matching events a time-ordered stream did not read (past its limit; counted by SQL).
    unread: u64,
    schema: Arc<EventSchema>,
    ctx: &'c Ctx,
    cq: &'c CompiledQuery,
    exact: bool,
    control: Option<&'c QueryControl>,
    /// The thread's control that counts the candidates read (a time-ordered stream of an analysis), and how
    /// many rows the stream yields at most.
    progress: Option<QueryControl>,
    bound: Option<u64>,
    chunk: Option<RecordBatch>,
    offset: usize,
    batch: Option<(EventBatch, BatchSlots)>,
    row: usize,
    limit: usize,
    yielded: u64,
    matched: u64,
    error: Option<StoreError>,
    done: bool,
}

impl<'c> EventStream<'c> {
    pub(crate) fn new(
        conn: &'c Connection,
        sql: &str,
        schema: Arc<EventSchema>,
        ctx: &'c Ctx,
        cq: &'c CompiledQuery,
        exact: bool,
        limit: usize,
    ) -> StoreResult<EventStream<'c>> {
        let mut stmt = conn.prepare(sql).map_err(engine)?;
        // Executes the query; chunks are fetched with `step`.
        let _ = stmt.stream_arrow([]).map_err(engine)?;
        Ok(EventStream::from_statement(stmt, schema, ctx, cq, exact, limit))
    }

    fn from_statement(
        stmt: Statement<'c>,
        schema: Arc<EventSchema>,
        ctx: &'c Ctx,
        cq: &'c CompiledQuery,
        exact: bool,
        limit: usize,
    ) -> EventStream<'c> {
        EventStream {
            stmt,
            chunks: None,
            unread: 0,
            schema,
            ctx,
            cq,
            exact,
            control: None,
            progress: None,
            bound: None,
            chunk: None,
            offset: 0,
            batch: None,
            row: 0,
            limit,
            yielded: 0,
            matched: 0,
            error: None,
            done: false,
        }
    }

    /// The events of `FROM .. WHERE filter` with the columns `select`, in time order, without sorting all of
    /// them at once (wide rows of 10M events need more memory than DuckDB is given): a window of time
    /// at a time, each sorted on its own. An `exact` stream stops reading at its limit (the rest are
    /// counted); otherwise every candidate is read, for the engine to check.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ordered(
        conn: &'c Connection,
        select: &str,
        filter: &str,
        schema: Arc<EventSchema>,
        ctx: &'c Ctx,
        cq: &'c CompiledQuery,
        exact: bool,
        limit: usize,
    ) -> StoreResult<EventStream<'c>> {
        EventStream::windowed(conn, select, filter, schema, ctx, cq, exact, limit, WINDOW_EVENTS, false)
    }

    /// [`EventStream::ordered`], newest first (untimed events first, as the grid shows them descending).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ordered_desc(
        conn: &'c Connection,
        select: &str,
        filter: &str,
        schema: Arc<EventSchema>,
        ctx: &'c Ctx,
        cq: &'c CompiledQuery,
        exact: bool,
        limit: usize,
    ) -> StoreResult<EventStream<'c>> {
        EventStream::windowed(conn, select, filter, schema, ctx, cq, exact, limit, WINDOW_EVENTS, true)
    }

    /// [`EventStream::ordered`] with windows of about `per` events.
    #[allow(clippy::too_many_arguments)]
    fn windowed(
        conn: &'c Connection,
        select: &str,
        filter: &str,
        schema: Arc<EventSchema>,
        ctx: &'c Ctx,
        cq: &'c CompiledQuery,
        exact: bool,
        limit: usize,
        per: u64,
        descending: bool,
    ) -> StoreResult<EventStream<'c>> {
        // Few events (a narrow query) sort at once.
        let total = count(conn, &format!("SELECT count(*) FROM {FROM} WHERE {filter}"))? as u64;
        let windows = if total <= per {
            vec!["TRUE".to_string()]
        } else {
            Chunks::windows(conn, per, total)?
        };
        let mut chunks = Chunks {
            conn,
            select: format!("SELECT {select} FROM {FROM} WHERE ({filter})"),
            windows,
            next: 0,
            total,
            descending,
        };
        let first = match chunks.next_statement() {
            Some(stmt) => stmt.map_err(engine)?,
            None => {
                let mut stmt = conn.prepare(&format!("SELECT {select} FROM {FROM} WHERE FALSE")).map_err(engine)?;
                let _ = stmt.stream_arrow([]).map_err(engine)?;
                stmt
            }
        };
        let mut stream = EventStream::from_statement(first, schema, ctx, cq, exact, limit);
        stream.chunks = Some(chunks);
        stream.bound = Some(total.min(limit as u64));
        stream.progress = QueryControl::current();
        if let Some(c) = &stream.progress {
            c.begin(debrief_core::ql::QueryStage::Matching, usize::try_from(total).unwrap_or(usize::MAX));
        }
        Ok(stream)
    }

    /// Cancelled through `control`, whose holder counts the progress (the query language counts what it
    /// evaluates).
    pub(crate) fn controlled(mut self, control: &'c QueryControl) -> EventStream<'c> {
        self.control = Some(control);
        self.progress = None;
        self
    }

    /// The next batch of the statement, or `None` at the end (or on an error, kept for `finish`).
    fn next_batch(&mut self) -> Option<EventBatch> {
        loop {
            if let Some(rb) = &self.chunk {
                if self.offset < rb.num_rows() {
                    let len = (rb.num_rows() - self.offset).min(BATCH_ROWS);
                    let slice = rb.slice(self.offset, len);
                    self.offset += len;
                    if let Some(c) = &self.progress {
                        c.advance(len);
                    }
                    return match EventBatch::try_new(self.schema.clone(), slice) {
                        Ok(b) => Some(b),
                        Err(e) => {
                            self.error = Some(engine(e));
                            None
                        }
                    };
                }
            }
            if self.control.is_some_and(QueryControl::is_cancelled) {
                self.error = Some(StoreError::Cancelled);
                return None;
            }
            match self.stmt.step() {
                Ok(Some(chunk)) => {
                    self.chunk = Some(RecordBatch::from(&chunk as &StructArray));
                    self.offset = 0;
                }
                Ok(None) => match self.chunks.as_mut().and_then(Chunks::next_statement) {
                    Some(Ok(stmt)) => self.stmt = stmt,
                    Some(Err(e)) => {
                        self.error = Some(engine(e));
                        return None;
                    }
                    None => return None,
                },
                Err(e) => {
                    self.error = Some(match self.control {
                        Some(c) if c.is_cancelled() => StoreError::Cancelled,
                        _ => engine(e),
                    });
                    return None;
                }
            }
        }
    }

    /// Ends a windowed exact stream at its limit: the matching events not read are counted in SQL.
    fn stop_counting(&mut self) {
        self.done = true;
        if let Some(chunks) = self.chunks.take() {
            // The event that hit the limit is counted with the rest.
            self.matched -= 1;
            self.unread = chunks.total.saturating_sub(self.matched);
        }
    }

    /// Drains the rest (counting matches) and returns how much was analysed.
    pub(crate) fn finish(mut self) -> StoreResult<AnalysisCoverage> {
        while self.next().is_some() {}
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.matched += self.unread;
        Ok(AnalysisCoverage {
            analysed: self.yielded,
            total: self.matched,
        })
    }
}

impl EventStream<'_> {
    /// [`Self::finish`] of a stream that has no limit: it gave every event, or this is an error.
    pub(crate) fn finish_all(self) -> StoreResult<()> {
        if self.finish()?.is_complete() {
            Ok(())
        } else {
            Err(StoreError::Engine("a reading without a limit stopped early".into()))
        }
    }
}

/// An [`EventStream`] whose statement starts at the first row asked for (or at `finish`). A failing start ends the
/// stream and is returned by [`Deferred::finish`], like an engine error while streaming.
pub(crate) struct Deferred<'c> {
    start: Option<Box<dyn FnOnce() -> StoreResult<EventStream<'c>> + 'c>>,
    stream: Option<EventStream<'c>>,
    error: Option<StoreError>,
}

impl<'c> Deferred<'c> {
    pub(crate) fn new(start: impl FnOnce() -> StoreResult<EventStream<'c>> + 'c) -> Deferred<'c> {
        Deferred {
            start: Some(Box::new(start)),
            stream: None,
            error: None,
        }
    }

    fn begin(&mut self) {
        if let Some(start) = self.start.take() {
            match start() {
                Ok(s) => self.stream = Some(s),
                Err(e) => self.error = Some(e),
            }
        }
    }

    pub(crate) fn finish(mut self) -> StoreResult<AnalysisCoverage> {
        self.begin();
        match (self.error.take(), self.stream.take()) {
            (Some(e), _) => Err(e),
            (None, Some(s)) => s.finish(),
            (None, None) => unreachable!("a started stream or its error"),
        }
    }
}

impl Iterator for Deferred<'_> {
    type Item = OwnedRow;

    fn next(&mut self) -> Option<OwnedRow> {
        self.begin();
        self.stream.as_mut()?.next()
    }
}

impl Iterator for EventStream<'_> {
    type Item = OwnedRow;

    /// At most the candidates of a time-ordered stream (within its limit), so the query language's progress has
    /// a total.
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self
            .bound
            .map(|b| usize::try_from(b.saturating_sub(self.yielded)).unwrap_or(usize::MAX));
        (0, if self.done { Some(0) } else { left })
    }

    fn next(&mut self) -> Option<OwnedRow> {
        if self.done {
            return None;
        }
        loop {
            if let Some((b, slots)) = &self.batch {
                while self.row < b.num_rows() {
                    let r = b.row(self.row);
                    self.row += 1;
                    let source = self.ctx.shared_names.get(&r.source().0).cloned().unwrap_or_else(|| Arc::from(""));
                    let row = ArrowRow {
                        row: r,
                        source: &source,
                        slots,
                    };
                    if !self.exact && !self.cq.matches_row(&row) {
                        continue;
                    }
                    self.matched += 1;
                    if self.exact && self.yielded == self.limit as u64 && self.chunks.is_some() {
                        // The rest of a windowed exact stream is counted, not read.
                        self.stop_counting();
                        return None;
                    }
                    if self.yielded < self.limit as u64 {
                        self.yielded += 1;
                        return Some(OwnedRow {
                            id: r.id(),
                            rec: to_record(&r),
                            source,
                        });
                    }
                }
            }
            match self.next_batch() {
                Some(b) => {
                    let slots = if self.exact {
                        BatchSlots::default()
                    } else {
                        BatchSlots::resolve(self.cq.keys(), b.schema())
                    };
                    self.batch = Some((b, slots));
                    self.row = 0;
                }
                None => {
                    self.done = true;
                    return None;
                }
            }
        }
    }
}

/// FNV-1a, a stable hash of the canonical query text (cache keys must not change between builds).
pub(crate) fn fnv1a(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The canonical text of a query: its JSON with set-like lists sorted, so equal queries share a key.
fn canonical(q: &Filter) -> String {
    let mut q = q.clone();
    q.levels.sort();
    q.levels.dedup();
    q.sources.sort_unstable();
    q.sources.dedup();
    q.markers.sort();
    q.groups.sort();
    serde_json::to_string(&q).unwrap_or_default()
}

/// The list with as many rows as the store keeps of one.
fn as_long_as_kept<T>(list: Bounded<Vec<T>>) -> Bounded<Vec<T>> {
    let (mut all, mut kept) = (0, 0);
    let list = list.map(|mut rows| {
        all = rows.len() as u64;
        rows.truncate(RESULT_ROWS.limit() as usize);
        kept = rows.len() as u64;
        rows
    });
    list.and(Cut::counted_first(&RESULT_ROWS, FieldPath::root(), kept, all, 0))
}

fn text(value: &impl Serialize) -> StoreResult<String> {
    serde_json::to_string(value).map_err(|e| StoreError::Engine(e.to_string()))
}

/// The list of a kept result, from its rows and its `head`, the list without them.
fn kept_rows<T: DeserializeOwned>(conn: &Connection, run: u64, head: &str) -> anyhow::Result<Bounded<Vec<T>>> {
    let list: Bounded<Vec<T>> = serde_json::from_str(head)?;
    let rows: Vec<T> = results::rows(conn, run, 0, 0..u64::MAX)?
        .iter()
        .map(|row| serde_json::from_str(row))
        .collect::<Result<_, _>>()?;
    Ok(list.map(|_| rows))
}

impl Inner {
    /// The data version (bumped by every change to the events, persisted, so cached results of an
    /// earlier session are never mistaken for current ones).
    pub(crate) fn data_version(&self, conn: &Connection) -> StoreResult<u64> {
        match conn.query_row("SELECT value FROM meta WHERE key = 'data_version'", [], |r| r.get::<_, String>(0)) {
            Ok(v) => v
                .parse()
                .map_err(|_| StoreError::Damaged(format!("the version of the data is not a number: {v}; open the logs again"))),
            // Nothing was written yet.
            Err(duckdb::Error::QueryReturnedNoRows) => Ok(0),
            Err(e) => Err(engine(e)),
        }
    }

    /// An analysis's kept result, or `compute`'s, which is kept. Both are the same: a list that is too long to be kept is cut
    /// before anybody sees it.
    fn cached<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        q: &Filter,
        compute: impl FnOnce() -> StoreResult<Bounded<Vec<T>>>,
    ) -> StoreResult<AnalysisRun<Bounded<Vec<T>>>> {
        let conn = self.conn()?;
        let version = self.data_version(&conn)?;
        let question = canonical(q);
        let asked = Asked {
            version,
            kind,
            query: &question,
        };
        let answer = |run: Option<u64>, result: Bounded<Vec<T>>| AnalysisRun {
            run: run.map(AnalysisRunId::new),
            result,
            version: DataVersion::new(version),
        };
        let hit = || {
            let (run, head) = self.kept_result(&conn, asked)?;
            match kept_rows(&conn, run, &head) {
                Ok(found) => Some(answer(Some(run), found)),
                Err(e) => {
                    log::warn!("the kept result of {kind} could not be read, so it is made again: {e}");
                    None
                }
            }
        };
        if let Some(found) = hit() {
            return Ok(found);
        }
        // Single flight: whoever asks second waits for the first and reads its kept result.
        let flight_key = format!("{kind}\u{0}{question}");
        let flight = lock(&self.flights).entry(flight_key.clone()).or_default().clone();
        let result = {
            let _turn = lock(&flight);
            match hit() {
                Some(found) => Ok(found),
                None => compute().and_then(|out| {
                    // An analysis ends with its working set free but resident: back to the OS before the next work starts.
                    debrief_alloc::release();
                    let mut rows = Vec::new();
                    let list = as_long_as_kept(out).map(|all| {
                        rows = all;
                        Vec::<T>::new()
                    });
                    let texts: Vec<String> = rows.iter().map(text).collect::<StoreResult<_>>()?;
                    let run = self.keep_result(&conn, asked, &text(&list)?, &[texts]);
                    Ok(answer(run, list.map(|_| rows)))
                }),
            }
        };
        drop(flight);
        // Forget the flight once nobody else holds it (the map's own reference remains).
        let mut flights = lock(&self.flights);
        if flights.get(&flight_key).is_some_and(|f| Arc::strong_count(f) == 1) {
            flights.remove(&flight_key);
        }
        result
    }

    /// The select list of a read over `q`: `cols` plus the instance key's fields, everything when part of
    /// the filter is decided on the scan (it may need any field).
    pub(crate) fn select_list(&self, sf: &SqlFilter, cq: &CompiledQuery, cols: &Columns) -> String {
        if !sf.exact {
            return row_columns(&self.schema, &Columns::all());
        }
        let mut cols = cols.clone();
        if let Some(f) = &mut cols.fields {
            f.extend(cq.group_by.iter().cloned());
        }
        row_columns(&self.schema, &cols)
    }

    /// Streams the events matching `q` (and `read.extra`, an SQL condition) to `f`, in time order when
    /// `read.ordered`, at most `read.limit` of them, with the columns `read.columns`. With the result comes how many it looked at.
    fn analyse<T>(
        &self,
        q: &Filter,
        read: Read<'_>,
        f: impl FnOnce(&mut EventStream<'_>, &CompiledQuery) -> T,
    ) -> StoreResult<(T, AnalysisCoverage)> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, q)?;
        let limit = read.limit.min(self.analysed_at_most());
        let select = self.select_list(&sf, &cq, &read.columns);
        let filter = format!("{} AND {}", sf.all_sql(), read.extra.unwrap_or("TRUE"));
        let mut stream = if read.ordered {
            EventStream::ordered(&conn, &select, &filter, self.schema.clone(), &ctx, &cq, sf.exact, limit)?
        } else {
            let sql = format!("SELECT {select} FROM {FROM} WHERE {filter}");
            EventStream::new(&conn, &sql, self.schema.clone(), &ctx, &cq, sf.exact, limit)?
        };
        let result = f(&mut stream, &cq);
        Ok((result, stream.finish()?))
    }

    pub(crate) fn analysed_at_most(&self) -> usize {
        self.analysed_at_most.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The version of the data now. An analysis asks for it before it reads: then it is never newer than what was read.
    fn version_now(&self) -> StoreResult<DataVersion> {
        Ok(DataVersion::new(self.data_version(&*self.conn()?)?))
    }

    /// Writes every event matching the request's query, in time order (or newest first), with one of the
    /// registered exporters; streams (nothing is kept per event). With `redact`, every event passes the
    /// profile's redaction rules with a fresh salt.
    pub(crate) fn export(&self, req: &debrief_core::api::ExportRequest) -> StoreResult<debrief_core::api::ExportResult> {
        let exporter = self
            .registry()
            .exporter(&req.format)
            .cloned()
            .ok_or_else(|| StoreError::Invalid(format!("unknown export format \"{}\"", req.format)))?;
        let path = std::path::Path::new(&req.path);
        debrief_core::overwrite::check_overwrite(path, req.overwrite)?;
        let notes = crate::read_lock(&self.options).part_notes.clone();
        let notes = notes.ok_or_else(|| {
            StoreError::Invalid(
                "this program was started without a folder for the notes about unfinished exports, so it writes none".into(),
            )
        })?;
        let redactor = if req.redact {
            let r = debrief_core::redact::Redactor::from_config(&self.profile().profile.redact, debrief_core::redact::Salt::random())
                .map_err(|e| StoreError::Invalid(format!("the profile's redaction rules: {e:#}")))?;
            Some(r)
        } else {
            None
        };
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, &req.query)?;
        let open = if req.descending {
            EventStream::ordered_desc
        } else {
            EventStream::ordered
        };
        let mut stream = open(
            &conn,
            &rows_sql(&self.schema),
            &sf.all_sql(),
            self.schema.clone(),
            &ctx,
            &cq,
            sf.exact,
            usize::MAX,
        )?;
        let mut counts = debrief_core::redact::Counts::new();
        // A source's and an instance's name stand beside the event, not in it.
        let clean = |name: &str, counts: &mut debrief_core::redact::Counts| match &redactor {
            Some(x) => x.apply(name, counts).into_owned(),
            None => name.to_string(),
        };
        let names: std::collections::HashMap<_, _> = ctx.names.iter().map(|(id, name)| (*id, clean(name, &mut counts))).collect();
        let events = debrief_core::overwrite::write_asking(&notes, path, req.overwrite, |out| {
            let mut rows = stream.by_ref().map(|r| {
                let group = clean(&cq.group_key_of(&r), &mut counts);
                let source_name = names.get(&r.rec.source).map_or("", String::as_str);
                let record = match &redactor {
                    Some(x) => std::borrow::Cow::Owned(x.record(&r.rec, &mut counts).into_owned()),
                    None => std::borrow::Cow::Owned(r.rec),
                };
                debrief_core::export::ExportRow {
                    record,
                    source_name,
                    group,
                }
            });
            let written = exporter.export(&mut rows, out);
            drop(rows);
            // Cancelled or failed: then the rows that came are not all.
            stream.finish_all()?;
            written.map_err(|e| StoreError::Io(format!("cannot write {}: {e:#}", req.path)))
        })?;
        Ok(debrief_core::api::ExportResult {
            format: exporter.id().into(),
            path: req.path.clone(),
            events,
            redactions: counts,
        })
    }

    /// Calls `f` with each event matching `q` in time order, at most `limit` of them.
    pub(crate) fn stream_rows(&self, q: &Filter, limit: usize, f: &mut dyn FnMut(OwnedRow)) -> StoreResult<AnalysisCoverage> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, q)?;
        let mut stream = EventStream::ordered(
            &conn,
            &rows_sql(&self.schema),
            &sf.all_sql(),
            self.schema.clone(),
            &ctx,
            &cq,
            sf.exact,
            limit,
        )?;
        for r in stream.by_ref() {
            f(r);
        }
        stream.finish()
    }

    fn patterns(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Pattern>>>> {
        self.cached("patterns.2", &req.query, || {
            let read = Read::ordered(Columns::only(true, Vec::<String>::new()));
            let ((patterns, overflow), looked_at) = self.analyse(&req.query, read, |rows, _| {
                let mut miner = PatternMiner::new(MinerConfig::default());
                patterns::mine_pipelined(rows, &mut miner, &crate::mining::stages());
                (miner.clusters(), miner.overflowed())
            })?;
            // The events of the patterns beyond the limit are in the list, counted together as other messages.
            let first = Kept::First { from: 0 };
            let others = (overflow > 0).then(|| Cut::maybe(&PATTERNS, FieldPath::lit("patterns"), patterns.len() as u64, first));
            Ok(Bounded::with(patterns, looked_at.cut(&EVENTS, FieldPath::lit("events"))).and(others))
        })
    }

    fn exception_groups(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<ExceptionGroup>>>> {
        self.cached("exceptions.3", &req.query, || {
            let read = Read {
                extra: Some("e.exception IS NOT NULL"),
                ..Read::ordered(Columns::only(false, Vec::<String>::new()))
            };
            let (groups, looked_at) = self.analyse(&req.query, read, |rows, cq| {
                exceptions::group_pipelined(
                    rows.map(|r| {
                        let instance = cq.instance_of(&r);
                        (r, instance)
                    }),
                    &cq.group_by,
                    &crate::mining::stages(),
                )
                .0
            })?;
            Ok(Bounded::with(groups, looked_at.cut(&EVENTS, FieldPath::lit("events"))))
        })
    }

    /// The SQL condition that selects exactly the events matching a compiled filter: the filter's own SQL when
    /// it is exact, else the ids of the events that pass the scan's check, written to a file (no limit, bounded
    /// memory). The returned files must be kept while the condition is used.
    fn exact_selection(&self, conn: &Connection, ctx: &Ctx, sf: &SqlFilter, cq: &CompiledQuery) -> StoreResult<Selection> {
        if sf.exact {
            return Ok(Selection {
                condition: sf.all_sql(),
                keep: sf.keep.clone(),
            });
        }
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE {}",
            self.select_list(sf, cq, &Columns::all()),
            sf.all_sql()
        );
        let mut stream = EventStream::new(conn, &sql, self.schema.clone(), ctx, cq, false, usize::MAX)?;
        let mut ids = self.hits.writer().map_err(|e| StoreError::Io(format!("{e:#}")))?;
        for r in stream.by_ref() {
            ids.push(r.id.get()).map_err(|e| StoreError::Io(format!("{e:#}")))?;
        }
        stream.finish_all()?;
        let hits = ids.finish().map_err(|e| StoreError::Io(format!("{e:#}")))?;
        let (condition, file) = hits
            .condition()
            .ok_or_else(|| StoreError::Engine("the selected events' file has an unusable path".into()))?;
        Ok(Selection {
            condition,
            keep: file.into_iter().chain(sf.keep.iter().cloned()).collect(),
        })
    }

    /// Reads the instances in SQL (see `crate::anomalies`): memory for per-instance aggregates, not per event,
    /// and every matching event analysed.
    fn instances_sql<T>(&self, q: &Filter, read: impl FnOnce(&mut crate::anomalies::SqlInputs<'_>) -> StoreResult<T>) -> StoreResult<T> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, q)?;
        let ungroupable = || StoreError::Invalid("the instance fields cannot be grouped (a name contains a NUL character)".into());
        let key = group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields).ok_or_else(ungroupable)?;
        // What the key is made of besides the source (its name): the fields' text. Scopes depend on the source
        // alone, so the source and these unscoped texts still determine the scoped key.
        let parts: Vec<String> = cq
            .group_by
            .iter()
            .map(|f| text_expr(f, &ctx.fields))
            .collect::<Option<_>>()
            .ok_or_else(ungroupable)?;
        let selected = self.exact_selection(&conn, &ctx, &sf, &cq)?;
        let mut inputs = crate::anomalies::SqlInputs::new(&conn, &selected.condition, &key, parts, &ctx.fields);
        read(&mut inputs)
    }

    fn anomalies(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Anomaly>>>> {
        self.cached("anomalies.4", &req.query, || {
            // Every event is looked at.
            self.instances_sql(&req.query, |inputs| analysis::detect_with(inputs, &AnomalyConfig::default()))
                .map(Bounded::complete)
        })
    }

    /// Not kept: live tail asks for another span each time.
    fn last_words(&self, req: &LastWordsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<LastWords>>>> {
        req.check().map_err(StoreError::Invalid)?;
        let version = self.version_now()?;
        let logs: Vec<&LogLook> = req.logs.iter().filter(|log| !log.sources.is_empty()).collect();
        let times = || logs.iter().map(|log| log.span);
        let (Some(from), Some(last)) = (times().map(TimeSpan::from).min(), times().map(TimeSpan::last).max()) else {
            return Ok(AnalysisRun::not_kept(Bounded::with(Vec::new(), None), version));
        };
        // The logs are told apart in `in_logs`. This only keeps the store from reading what none of them holds.
        let mut sources: Vec<u32> = logs.iter().flat_map(|log| &log.sources).copied().collect();
        if sources.len() > MAX_QUERY_SOURCES {
            sources.clear();
        }
        let query = Filter {
            time: Times::During(TimeSpan::holding(from, last)),
            sources,
            ..Filter::default()
        };
        let ends = self.instances_sql(&query, |inputs| {
            inputs.in_logs(&logs)?;
            analysis::anomaly::last_words(inputs)
        })?;
        let ends = ends.map(|mut ends| {
            ends.iter_mut().for_each(crate::anomalies::without_log);
            ends
        });
        Ok(AnalysisRun::not_kept(ends, version))
    }

    fn compare(&self, req: &CompareRequest) -> StoreResult<Bounded<Comparison>> {
        // Two statements stream at once: one connection each.
        let (conn_a, conn_b) = (self.conn()?, self.conn()?);
        let ctx = self.ctx(&conn_a)?;
        let (fa, qa) = self.compile(&ctx, &req.a)?;
        let (fb, qb) = self.compile(&ctx, &req.b)?;
        // Every field is compared, the message is not; the order does not matter.
        let cols = Columns {
            message: false,
            fields: None,
        };
        let sql = |f: &SqlFilter, q: &CompiledQuery| format!("SELECT {} FROM {FROM} WHERE {}", self.select_list(f, q, &cols), f.all_sql());
        // The sides are read one after the other, so the second statement starts when the first is drained: started
        // together they both hold their scan buffers in DuckDB's memory limit for the whole comparison.
        let (sql_a, sql_b) = (sql(&fa, &qa), sql(&fb, &qb));
        let most = self.analysed_at_most();
        let mut a = Deferred::new(|| EventStream::new(&conn_a, &sql_a, self.schema.clone(), &ctx, &qa, fa.exact, most));
        let mut b = Deferred::new(|| EventStream::new(&conn_b, &sql_b, self.schema.clone(), &ctx, &qb, fb.exact, most));
        let result = analysis::compare_windows(&mut a, &mut b, &CompareConfig::default());
        let (a, b) = (a.finish()?, b.finish()?);
        Ok(Bounded::with(result, a.cut(&EVENTS, FieldPath::lit("a.events"))).and(b.cut(&EVENTS, FieldPath::lit("b.events"))))
    }

    fn correlate(&self, req: &CorrelateRequest) -> StoreResult<AnalysisRun<Bounded<Vec<EventId>>>> {
        let conn = self.conn()?;
        let version = DataVersion::new(self.data_version(&conn)?);
        let mut keys = FieldKeys::new();
        let expr = Expr::TextEq {
            field: keys.key(&req.field),
            value: req.value.clone(),
            ignore_case: false,
        };
        let cond = expr_sql(&expr, &self.schema, &[])
            .ok_or_else(|| StoreError::Invalid("the field or value cannot be searched (it contains a NUL character)".into()))?;
        let matched = count(&conn, &format!("SELECT count(*) FROM {FROM} WHERE {cond}"))? as u64;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.id FROM {FROM} WHERE {cond} ORDER BY coalesce(e.ts, 9223372036854775807), e.source, e.line, e.id LIMIT {MAX_CORRELATED}"
            ))
            .map_err(engine)?;
        let ids = stmt
            .query_map([], |r| r.get::<_, u64>(0))
            .map_err(engine)?
            .map(event_id)
            .collect::<Result<Vec<_>, _>>()
            .map_err(engine)?;
        let ids = Bounded::counted(ids, matched, &CORRELATED, FieldPath::lit("ids"));
        Ok(AnalysisRun::not_kept(ids, version))
    }

    fn traces(&self, req: &TraceRequest) -> StoreResult<AnalysisRun<TracesReply>> {
        let fields = analysis::trace::SPAN_INPUT_FIELDS.map(String::from);
        let version = self.version_now()?;
        let (found, looked_at) = self.analyse(&req.query, Read::ordered(Columns::only(true, fields)), |rows, _| {
            let spans = analysis::spans(rows);
            if req.trace_id.is_empty() {
                TracesReply::list_of(trace_summaries(&spans))
            } else {
                TracesReply::waterfall_of(analysis::waterfall(&spans, &req.trace_id))
            }
        })?;
        Ok(AnalysisRun::not_kept(
            found.and(looked_at.cut(&EVENTS, FieldPath::lit("events"))),
            version,
        ))
    }

    fn requests(&self, req: &RequestsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<RequestSpan>>>> {
        let fields: Vec<String> = req.id_field.split('|').map(|f| f.trim().to_string()).collect();
        let version = self.version_now()?;
        let (found, looked_at) = self.analyse(&req.query, Read::ordered(Columns::only(false, fields)), |rows, cq| {
            analysis::request_durations(
                rows.map(|r| {
                    let key = cq.group_key_of(&r);
                    (r, key)
                }),
                &req.id_field,
            )
        })?;
        let found = analysis::trace::rank_requests(found).and(looked_at.cut(&EVENTS, FieldPath::lit("events")));
        Ok(AnalysisRun::not_kept(found, version))
    }

    /// The metrics of the events of `q` as `MetricCollector` collects them, aggregated in SQL (only their
    /// averages are used: the Moment's window before): PerfMon counters per machine and instance, the other
    /// events' metric fields per instance.
    fn metric_averages<'f>(&self, q: &Filter, metrics: &'f [String]) -> StoreResult<MetricCollector<'f>> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, q)?;
        let Selection {
            condition: filter,
            keep: _keep,
        } = self.exact_selection(&conn, &ctx, &sf, &cq)?;
        let unreadable = |f: &str| StoreError::Invalid(format!("the field name {f:?} cannot be read"));
        let text = |f: &str| text_expr(f, &ctx.fields).ok_or_else(|| unreadable(f));
        let number = |f: &str| number_expr(f, &ctx.fields).ok_or_else(|| unreadable(f));
        let key = group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields)
            .ok_or_else(|| StoreError::Invalid("the instance fields cannot be grouped (a name contains a NUL character)".into()))?;
        let (machine, instance, counter, value) = (text("MachineName")?, text("Instance")?, text("Counter")?, number("Value")?);
        let is_counter = format!("(({counter}) IS NOT NULL AND ({value}) IS NOT NULL)");
        let mut collector = MetricCollector::new(metrics);
        let mut add = |sql: &str| -> StoreResult<()> {
            let mut stmt = conn.prepare(sql).map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, f64>(3)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (series, metric, n, sum) = row.map_err(engine)?;
                collector.add_summary(series, metric, n as usize, sum);
            }
            Ok(())
        };
        add(&format!(
            "SELECT CASE WHEN coalesce({instance}, '') <> '' THEN concat(coalesce({machine}, ''), ' · ', {instance}) ELSE coalesce({machine}, '') END,
                    {counter}, count(*), sum({value})
             FROM {FROM} WHERE ({filter}) AND {is_counter} GROUP BY 1, 2"
        ))?;
        // Every metric field in one pass over the other events.
        if !metrics.is_empty() {
            let mut sums = Vec::new();
            for m in metrics {
                let v = number(m)?;
                sums.push(format!("count({v}), sum({v})"));
            }
            let sql = format!(
                "SELECT ({key}), {} FROM {FROM} WHERE ({filter}) AND NOT {is_counter} GROUP BY 1",
                sums.join(", ")
            );
            let mut stmt = conn.prepare(&sql).map_err(engine)?;
            let mut rows = stmt.query([]).map_err(engine)?;
            while let Some(r) = rows.next().map_err(engine)? {
                let series: String = r.get(0).map_err(engine)?;
                for (i, m) in metrics.iter().enumerate() {
                    let n: u64 = r.get(1 + 2 * i).map_err(engine)?;
                    let sum: Option<f64> = r.get(2 + 2 * i).map_err(engine)?;
                    collector.add_summary(series.clone(), m.clone(), n as usize, sum.unwrap_or(0.0));
                }
            }
        }
        Ok(collector)
    }

    fn moment(&self, req: &MomentRequest) -> StoreResult<Bounded<MomentSummary>> {
        let (window, previous, all) = moment_queries(&req.query, req.span);
        let profile = self.profile();
        let cfg = &profile.profile.activity;
        let metric_fields = || {
            cfg.metrics
                .iter()
                .cloned()
                .chain(["Counter", "Value", "MachineName", "Instance"].map(String::from))
        };
        let fields = cfg.user.iter().chain(&cfg.action).cloned().chain(metric_fields());
        let read = Read {
            limit: MOMENT_EVENTS,
            ..Read::ordered(Columns::only(true, fields))
        };
        let (builder, looked_at) = self.analyse(&window, read, |rows, cq| {
            let mut b = MomentBuilder::new(cfg, req.span);
            for r in rows {
                b.add(&r, &cq.group_key_of(&r));
            }
            b
        })?;
        let before = previous.map(|q| self.metric_averages(&q, &cfg.metrics)).transpose()?;
        // Detected over every event once per data version and query (cached), whatever the window.
        let anomalies = self.anomalies(&QueryRequest { query: all })?.result;
        let (found, unseen) = anomalies.parts();
        let overlapping = found.iter().filter(|a| a.span.overlaps(req.span)).cloned().collect();
        let before = before.unwrap_or_else(|| MetricCollector::new(&cfg.metrics));
        let cut = looked_at.cut(&limits::MOMENT_EVENTS, FieldPath::lit("events"));
        let moment = Bounded::with(builder.finish(before, overlapping), cut);
        Ok(unseen.iter().fold(moment, |m, cut| m.and(Some(cut.clone()))))
    }

    fn overview(&self, req: &QueryRequest) -> StoreResult<Bounded<Vec<Finding>>> {
        let anomalies = self.anomalies(req)?.result;
        let groups = self.exception_groups(req)?.result;
        let summary = self.summary()?;
        let quarantined = self
            .registry()
            .plugins()
            .into_iter()
            .filter(|p| p.status == debrief_core::plugin::PluginStatus::Quarantined)
            .map(|p| (p.name, p.last_error.unwrap_or_default()))
            .collect();
        let inputs = OverviewInputs {
            sources: &summary.sources,
            unrecognized: &summary.unrecognized,
            quarantined,
        };
        let ((anomalies, cut), (groups, more)) = (anomalies.parts(), groups.parts());
        let found = Bounded::complete(findings(anomalies, groups, &inputs));
        Ok(cut.iter().chain(more).fold(found, |found, cut| found.and(Some(cut.clone()))))
    }

    /// Runs between lifecycle markers: every timed event, in time order, fed to the profile's span rules.
    fn runs(&self, req: &debrief_core::spans::RunsRequest) -> StoreResult<debrief_core::spans::RunsReply> {
        use debrief_core::spans::book;
        let profile = self.profile();
        let rules = book::enabled_rules(&profile);
        let mut pairers = book::pairers(&rules);
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        if !rules.is_empty() {
            let cq = CompiledQuery::new_scoped(&Filter::default(), &ctx.default_group_by, &ctx.key_scopes, &ctx.marker_kinds)
                .map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
            // The message (for regex rules and run texts), the per-field rules' fields and the lanes' fields.
            let per = rules.iter().filter_map(|(r, _)| match &r.per {
                debrief_core::spans::Per::Field(f) => Some(f.clone()),
                debrief_core::spans::Per::Instance => None,
            });
            let select = row_columns(&self.schema, &Columns::only(true, per.chain(ctx.default_group_by.iter().cloned())));
            let mut stream = EventStream::ordered(&conn, &select, "e.ts IS NOT NULL", self.schema.clone(), &ctx, &cq, true, usize::MAX)?;
            for r in stream.by_ref() {
                let lane = cq.group_key(&r.rec, &r.source);
                book::feed_one(r.id, &r.rec, &r.source, &lane, &rules, &mut pairers);
            }
            stream.finish_all()?;
        }
        let anns = book::annotations(&rules, &pairers, &ctx.default_group_by);
        Ok(book::runs_reply(&profile, &rules, &pairers, &anns, req))
    }

    pub(crate) fn field_stats(&self, req: &FieldStatsRequest) -> StoreResult<Bounded<FieldStats>> {
        let buckets = req.buckets.clamp(1, 200);
        {
            let conn = self.conn()?;
            let ctx = self.ctx(&conn)?;
            let (sf, _) = self.compile(&ctx, &req.query)?;
            let exprs = (text_expr(&req.field, &ctx.fields), number_expr(&req.field, &ctx.fields));
            if let (true, (Some(t), Some(n))) = (sf.exact, exprs) {
                return self.field_stats_sql(&conn, &sf, &t, &n, buckets).map(Bounded::complete);
            }
        }
        let read = Read::unordered(Columns::only(req.field == "@message", [req.field.clone()]));
        let (stats, looked_at) = self.analyse(&req.query, read, |rows, _| analysis::field_stats(rows, &req.field, buckets))?;
        Ok(Bounded::with(stats, looked_at.cut(&EVENTS, FieldPath::lit("events"))))
    }

    /// Field statistics as SQL aggregates (no row leaves the database): counts, the numeric summary with the
    /// engine's percentile definition (`quantile_cont` interpolates as `percentile_sorted` does), the top
    /// values and the histogram over the engine's bin layout. Means and deviations may differ from a
    /// sequential sum in the last digits.
    fn field_stats_sql(&self, conn: &Connection, sf: &SqlFilter, t: &str, n: &str, buckets: usize) -> StoreResult<FieldStats> {
        use debrief_core::analysis::{HistogramBin, NumericStats, ValueCount};
        let base = format!("SELECT {t} AS t, {n} AS n FROM {FROM} WHERE {}", sf.all_sql());
        let row = conn
            .query_row(
                &format!(
                    "SELECT count(*), count(t), count(n) FILTER (WHERE t IS NOT NULL), min(n), max(n), avg(n), stddev_pop(n),
                            quantile_cont(n, 0.5), quantile_cont(n, 0.9), quantile_cont(n, 0.95), quantile_cont(n, 0.99)
                     FROM ({base})"
                ),
                [],
                |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, Option<f64>>(3)?,
                        r.get::<_, Option<f64>>(4)?,
                        r.get::<_, Option<f64>>(5)?,
                        r.get::<_, Option<f64>>(6)?,
                        [
                            r.get::<_, Option<f64>>(7)?,
                            r.get::<_, Option<f64>>(8)?,
                            r.get::<_, Option<f64>>(9)?,
                            r.get::<_, Option<f64>>(10)?,
                        ],
                    ))
                },
            )
            .map_err(engine)?;
        let (total, count, numbers, min, max, mean, stddev, q) = row;
        let mut top = Vec::new();
        let mut distinct = 0;
        {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT t, count(*) AS c, count(*) OVER () FROM ({base}) WHERE t IS NOT NULL GROUP BY t ORDER BY c DESC, t LIMIT {}",
                    debrief_core::analysis::field_stats::TOP
                ))
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?)))
                .map_err(engine)?;
            for row in rows {
                let (value, c, d) = row.map_err(engine)?;
                distinct = d;
                top.push(ValueCount { value, count: c });
            }
        }
        let numeric = match (count > 0 && numbers == count, min, max) {
            (true, Some(min), Some(max)) => {
                let histogram = match debrief_core::analysis::field_stats::bin_layout(min, max, buckets) {
                    None => vec![HistogramBin {
                        from: min,
                        to: max,
                        count: numbers,
                    }],
                    Some((start, step, bins)) => {
                        let mut out: Vec<HistogramBin> = (0..bins)
                            .map(|i| HistogramBin {
                                from: start + i as f64 * step,
                                to: start + (i + 1) as f64 * step,
                                count: 0,
                            })
                            .collect();
                        let (s0, st) = (
                            crate::sql::double(start).unwrap_or_else(|| "0".into()),
                            crate::sql::double(step).unwrap_or_else(|| "1".into()),
                        );
                        let mut stmt = conn
                            .prepare(&format!(
                                "SELECT greatest(0, least(CAST(trunc((n - {s0}) / {st}) AS BIGINT), {})) AS i, count(*) FROM ({base}) WHERE n IS NOT NULL GROUP BY i",
                                bins - 1
                            ))
                            .map_err(engine)?;
                        let rows = stmt
                            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u64>(1)?)))
                            .map_err(engine)?;
                        for row in rows {
                            let (i, c) = row.map_err(engine)?;
                            if let Some(b) = out.get_mut(i as usize) {
                                b.count += c;
                            }
                        }
                        out
                    }
                };
                Some(NumericStats {
                    min,
                    max,
                    mean: mean.unwrap_or(0.0),
                    stddev: stddev.unwrap_or(0.0),
                    p50: q[0].unwrap_or(0.0),
                    p90: q[1].unwrap_or(0.0),
                    p95: q[2].unwrap_or(0.0),
                    p99: q[3].unwrap_or(0.0),
                    histogram,
                })
            }
            _ => None,
        };
        Ok(FieldStats {
            count,
            missing: total - count,
            numeric,
            top: FieldStats::top(top, distinct),
        })
    }

    /// Streams a chart's events (`select` columns matching `filter`), in time order when `ordered`.
    #[allow(clippy::too_many_arguments)]
    fn chart_rows(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        exact: bool,
        cq: &CompiledQuery,
        select: &str,
        filter: &str,
        ordered: bool,
        f: &mut dyn FnMut(OwnedRow),
    ) -> StoreResult<()> {
        let mut stream = if ordered {
            EventStream::ordered(conn, select, filter, self.schema.clone(), ctx, cq, exact, usize::MAX)?
        } else {
            EventStream::new(
                conn,
                &format!("SELECT {select} FROM {FROM} WHERE {filter}"),
                self.schema.clone(),
                ctx,
                cq,
                exact,
                usize::MAX,
            )?
        };
        for r in stream.by_ref() {
            f(r);
        }
        stream.finish_all()?;
        Ok(())
    }

    pub(crate) fn chart(&self, req: &ChartRequest) -> StoreResult<ChartData> {
        let profile = self.profile();
        let (def, when) = match (&req.def, &req.chart_id) {
            (Some(def), _) => (def.clone(), Vec::new()),
            (None, Some(id)) => {
                let defs = chart_defs(&profile.profile);
                let i = defs
                    .iter()
                    .position(|d| &d.id == id)
                    .ok_or_else(|| StoreError::NotFound(format!("chart \"{id}\"")))?;
                let when = compile_conditions(&profile.profile.chart[i].when).map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
                (defs[i].clone(), when)
            }
            (None, None) => return Err(StoreError::Invalid("a chart request needs chartId or def".into())),
        };
        let (agg, field) = parse_y(&def.y).map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (sf, cq) = self.compile(&ctx, &req.query)?;
        // The chart's own conditions: in SQL where they compile, else checked per event.
        let mut when_sql = vec!["e.ts IS NOT NULL".to_string()];
        let mut exact = sf.exact;
        for c in &when {
            match expr_sql(c.expr(), &ctx.fields, &cq.group_by) {
                Some(s) => when_sql.push(s),
                None => exact = false,
            }
        }
        let filter = format!("{} AND {}", sf.all_sql(), when_sql.join(" AND "));
        let keep = |r: &OwnedRow| when.iter().all(|c| c.eval_row(r));
        // Only the value, the split and the conditions' fields; in time order only for `last()`.
        let mut names: Vec<String> = def.split_by.iter().cloned().chain(field.clone()).collect();
        names.extend(when.iter().map(|c| c.check().field().to_string()));
        let cols = Columns::only(names.iter().any(|n| n == "@message"), names);
        let select = self.select_list(&sf, &cq, &cols);
        let ordered = agg == Agg::Last;
        let time = req.query.time;
        let data = if time.span().is_some_and(TimeSpan::closed) {
            None
        } else if exact {
            conn.query_row(&format!("SELECT min(e.ts), max(e.ts) FROM {FROM} WHERE {filter}"), [], |r| {
                Ok(r.get::<_, Option<i64>>(0)?.zip(r.get::<_, Option<i64>>(1)?))
            })
            .map_err(engine)?
            .map(|(first, last)| TimeSpan::holding(first, last))
        } else {
            let sql = format!("SELECT {select} FROM {FROM} WHERE {filter}");
            let mut stream = EventStream::new(&conn, &sql, self.schema.clone(), &ctx, &cq, sf.exact, usize::MAX)?;
            let data = TimeSpan::of_times(stream.by_ref().filter(|r| keep(r)).filter_map(|r| r.ts()));
            stream.finish_all()?;
            data
        };
        let (from, to) = time.shown(data).map_or((0, 0), |s| (s.from(), s.last()));
        let buckets = Buckets::of(&def, from, to, req.buckets).map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
        let mut builder = SeriesBuilder::new(buckets);
        // count(), min() and max() of a filter SQL expresses are one GROUP BY (sums and averages stay in Rust,
        // so they add up exactly as the engine does).
        let key_sql = if def.split_by.is_empty() {
            lit(&def.title)
        } else {
            group_key_expr(&def.split_by, &Default::default(), &ctx.fields)
        };
        let value_sql = match &field {
            None => Some("CAST(1 AS DOUBLE)".to_string()),
            Some(f) => number_expr(f, &ctx.fields),
        };
        if let (true, Agg::Count | Agg::Min | Agg::Max, Some(key_sql), Some(value_sql)) = (exact, agg, key_sql, value_sql) {
            let Buckets { start, bucket_ms, n } = buckets;
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT k, b, count(*), min(v), max(v) FROM (
                       SELECT {key_sql} AS k, (e.ts - {start}) // {bucket_ms} AS b, {value_sql} AS v FROM {FROM} WHERE {filter} AND e.ts >= {start})
                     WHERE v IS NOT NULL AND b < {n} GROUP BY k, b"
                ))
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, f64>(3)?,
                        r.get::<_, f64>(4)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (k, b, count, min, max) = row.map_err(engine)?;
                let acc = debrief_core::chart::Acc {
                    count,
                    sum: 0.0,
                    min,
                    max,
                    last: max,
                };
                builder.add_acc(b as usize, k, &acc);
            }
        } else {
            self.chart_rows(&conn, &ctx, sf.exact, &cq, &select, &filter, ordered, &mut |r| {
                if !exact && !keep(&r) {
                    return;
                }
                let Some(value) = chart_value(&r, field.as_deref()) else { return };
                let key = if def.split_by.is_empty() {
                    def.title.clone()
                } else {
                    debrief_core::query::group_key(&def.split_by, &r.rec, &r.source)
                };
                builder.add(r.ts().unwrap_or_default(), value, key);
            })?;
        }
        let series = builder.finish(&def, agg);
        let fatal = ctx
            .marker_kinds
            .iter()
            .enumerate()
            .filter(|(_, k)| *k == "fatal")
            .fold(0u64, |m, (i, _)| m | (1 << i));
        let mask = (profile.lifecycle_mask | fatal) & ctx.visible;
        let mut lifecycle = Bounded::complete(Vec::new());
        if mask != 0 {
            let sql = format!(
                "SELECT {} FROM {FROM} WHERE {} AND (e.markers & {mask}::UBIGINT) <> 0 AND e.ts >= {from} AND e.ts <= {to} {}",
                self.select_list(&sf, &cq, &Columns::only(false, Vec::<String>::new())),
                sf.structural_sql(),
                order_by(false)
            );
            // Only the structural criteria apply to lifecycle markers.
            let mut stream = EventStream::new(&conn, &sql, self.schema.clone(), &ctx, &cq, true, usize::MAX)?;
            let marks = stream.by_ref().filter(|r| cq.structural_row(r, None)).map(|r| LifecycleEvent {
                kind: ctx.marker_kinds[(r.markers() & mask).trailing_zeros() as usize].clone(),
                ts: r.ts().unwrap_or_default(),
                group: cq.group_key_of(&r),
                id: r.id,
            });
            lifecycle = Bounded::first(marks, &CHART_MARKS, FieldPath::lit("lifecycle"));
            // The rest isn't read, but what went wrong on the way is told.
            if let Some(e) = stream.error.take() {
                return Err(e);
            }
        }
        Ok(ChartData {
            def,
            from,
            to,
            bucket_ms: buckets.bucket_ms,
            series,
            lifecycle,
        })
    }
}

impl Analysis for DuckStore {
    fn patterns(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Pattern>>>> {
        self.inner.patterns(req)
    }
    fn exception_groups(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<ExceptionGroup>>>> {
        self.inner.exception_groups(req)
    }
    fn anomalies(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Anomaly>>>> {
        self.inner.anomalies(req)
    }
    fn last_words(&self, req: &LastWordsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<LastWords>>>> {
        self.inner.last_words(req)
    }
    fn compare(&self, req: &CompareRequest) -> StoreResult<Bounded<Comparison>> {
        self.inner.compare(req)
    }
    fn correlate(&self, req: &CorrelateRequest) -> StoreResult<AnalysisRun<Bounded<Vec<EventId>>>> {
        self.inner.correlate(req)
    }
    fn traces(&self, req: &TraceRequest) -> StoreResult<AnalysisRun<TracesReply>> {
        self.inner.traces(req)
    }
    fn requests(&self, req: &RequestsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<RequestSpan>>>> {
        self.inner.requests(req)
    }
    fn moment(&self, req: &MomentRequest) -> StoreResult<Bounded<MomentSummary>> {
        self.inner.moment(req)
    }
    fn overview(&self, req: &QueryRequest) -> StoreResult<Bounded<Vec<Finding>>> {
        self.inner.overview(req)
    }
    fn runs(&self, req: &debrief_core::spans::RunsRequest) -> StoreResult<debrief_core::spans::RunsReply> {
        self.inner.runs(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::ports::{Ingest, Query};

    /// Opens the files one import at a time, so each file's events fill segments of their own. Which keys a segment
    /// promotes depends on the rows of its first batch (`promote`): opened together, the two files' batches shared
    /// segments in an order that changed from run to run, and a segment that began with a batch of the file without
    /// `Host` did not promote it (the results do not change, only whether `Host` is read from its column).
    fn open_one_by_one(store: &DuckStore, paths: &[std::path::PathBuf]) {
        for p in paths {
            store.open(std::slice::from_ref(p)).unwrap().wait().unwrap();
        }
    }

    /// Two CLEF files of `n` events each whose times interleave (a: even seconds, b: odd).
    fn interleaved(dir: &std::path::Path, n: usize) -> Vec<std::path::PathBuf> {
        ["a", "b"]
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let text: String = (0..n)
                    .map(|i| {
                        let s = 2 * i + k;
                        // Only file a has a `Host`.
                        let host = if k == 0 {
                            format!(",\"Host\":\"h{}\"", i % 3)
                        } else {
                            String::new()
                        };
                        format!(
                            "{{\"@t\":\"2026-01-01T{:02}:{:02}:{:02}Z\",\"@mt\":\"event {s}\"{host}}}
",
                            s / 3600,
                            s / 60 % 60,
                            s % 60
                        )
                    })
                    .collect();
                let p = dir.join(format!("{name}.clef"));
                std::fs::write(&p, text).unwrap();
                p
            })
            .collect()
    }

    #[test]
    fn a_list_that_is_too_long_to_be_kept_says_how_long_it_is() {
        let long = as_long_as_kept(Bounded::complete((0..100_001u32).collect::<Vec<_>>()));
        let (rows, cuts) = long.parts();
        assert_eq!((rows.len(), rows[99_999], cuts.len()), (100_000, 99_999, 1));
        assert_eq!(serde_json::to_value(&cuts[0]).unwrap()["total"]["n"], 100_001, "{cuts:?}");
        assert!(as_long_as_kept(Bounded::complete(vec![0; 100_000])).is_complete());
    }

    /// The data can change while an analysis runs: its result is kept after everything older was removed, and still is not taken
    /// for one of the newer data.
    #[test]
    fn planted_any_version() {
        a_result_is_only_found_for_the_version_and_the_question_it_belongs_to();
    }

    #[test]
    fn a_result_is_only_found_for_the_version_and_the_question_it_belongs_to() {
        let tmp = tempfile::Builder::new().prefix("debrief-results-").tempdir().unwrap();
        let store = DuckStore::create(
            &tmp.path().join("store"),
            debrief_core::Profile::default_profile(),
            debrief_core::PluginRegistry::new(),
        )
        .unwrap();
        let conn = store.inner.conn().unwrap();
        let of = |version, kind, query| Asked { version, kind, query };
        let run = store
            .inner
            .keep_result(&conn, of(6, "a", "q"), "head", &[vec!["row".into()]])
            .unwrap();
        assert_eq!(store.inner.kept_result(&conn, of(6, "a", "q")), Some((run, "head".to_string())));
        for other in [of(7, "a", "q"), of(5, "a", "q"), of(6, "b", "q"), of(6, "a", "q2")] {
            assert_eq!(store.inner.kept_result(&conn, other), None);
        }
    }

    #[test]
    fn concurrent_identical_analyses_compute_once() {
        // Declared before the store, so it is removed after the store and its background services are dropped (rule 49).
        let tmp = tempfile::Builder::new().prefix("debrief-flight-").tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let paths = interleaved(&root.join("logs"), 50);
        let store = DuckStore::create(
            &root.join("store"),
            debrief_core::Profile::default_profile(),
            debrief_core::PluginRegistry::new(),
        )
        .unwrap();
        store.open(&paths).unwrap().wait().unwrap();
        let computed = std::sync::atomic::AtomicUsize::new(0);
        let filter = Filter::default();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let out = store
                        .inner
                        .cached("flight-test", &filter, || {
                            computed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            // Long enough that the other threads arrive while this one is still computing.
                            std::thread::sleep(std::time::Duration::from_millis(300));
                            Ok(Bounded::complete(vec![1u32, 2, 3]))
                        })
                        .unwrap();
                    assert_eq!(out.result.into_parts().0, vec![1, 2, 3]);
                });
            }
        });
        assert_eq!(
            computed.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the four identical requests share one computation"
        );
        assert!(lock(&store.inner.flights).is_empty(), "finished flights are forgotten");
    }

    #[test]
    fn time_windows_cover_every_event_once() {
        assert_eq!(time_windows(&[], 10), vec!["e.ts IS NOT NULL", "e.ts IS NULL"]);
        // 6 + 5 > 10: a new window at minute 1; minute 2 (25 events) in three parts; minute 3 after it.
        let w = time_windows(&[(0, 6), (1, 5), (2, 25), (3, 1)], 10);
        assert_eq!(
            w,
            vec![
                "e.ts < 60000",
                "e.ts >= 60000 AND e.ts < 120000",
                "e.ts >= 120000 AND e.ts < 140000",
                "e.ts >= 140000 AND e.ts < 160000",
                "e.ts >= 160000 AND e.ts < 180000",
                "e.ts >= 180000",
                "e.ts IS NULL",
            ]
        );
    }

    /// Regression: whether `Host` is promoted no longer depends on how the import's threads were scheduled (random
    /// delays per seed reordered the batches; before, seeds 4, 8, 16, 22 and 24 of 1..25 lost the promotion).
    #[test]
    fn the_promoted_key_does_not_depend_on_the_import_schedule() {
        let mut bad = vec![];
        for seed in [4u64, 8, 16, 22, 24] {
            // Declared before the store, so it is removed after the store and its background services are dropped (rule 49);
            // removing the folder while the store still ran left one behind on CI (run 7348).
            let tmp = tempfile::Builder::new()
                .prefix(&format!("debrief-promote-seed-{seed}-"))
                .tempdir()
                .unwrap();
            let root = tmp.path();
            std::fs::create_dir_all(root.join("logs")).unwrap();
            let paths = interleaved(&root.join("logs"), 3_000);
            let store = DuckStore::create(
                &root.join("store"),
                debrief_core::Profile::default_profile(),
                debrief_core::PluginRegistry::new(),
            )
            .unwrap();
            store.set_import_jitter(seed);
            open_one_by_one(&store, &paths);
            let conn = store.inner.conn().unwrap();
            let ctx = store.inner.ctx(&conn).unwrap();
            if !ctx.fields.promoted_text.contains("Host") {
                bad.push(seed);
            }
        }
        assert!(bad.is_empty(), "seeds without Host promoted: {bad:?}");
    }

    #[test]
    fn ordered_streams_read_windows_in_time_order_and_count_the_rest() {
        // Declared before the store, so it is removed after the store and its background services are dropped (rule 49).
        let tmp = tempfile::Builder::new().prefix("debrief-ordered-").tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        let n = 3_000;
        let paths = interleaved(&root.join("logs"), n);
        let store = DuckStore::create(
            &root.join("store"),
            debrief_core::Profile::default_profile(),
            debrief_core::PluginRegistry::new(),
        )
        .unwrap();
        open_one_by_one(&store, &paths);
        let inner = &store.inner;
        let conn = inner.conn().unwrap();
        let ctx = inner.ctx(&conn).unwrap();
        let (sf, cq) = inner.compile(&ctx, &Filter::default()).unwrap();
        // A key only some segments' events have is still read from its promoted column.
        assert!(ctx.fields.promoted_text.contains("Host"), "{:?}", ctx.fields.promoted_text);
        let facet = store
            .facet(&debrief_core::api::FacetRequest {
                query: Filter::default(),
                field: "Host".into(),
                limit: 10,
                search: String::new(),
            })
            .unwrap();
        assert_eq!(
            (facet.total, facet.values.is_complete(), facet.values.parts().0.len()),
            (n, true, 3)
        );
        let select = rows_sql(&inner.schema);
        let schema = || inner.schema.clone();
        // Exact: the first `limit` events, across windows of 500 events (about four minutes); the rest
        // only counted.
        let limit = 4_321;
        let mut stream = EventStream::windowed(&conn, &select, &sf.all_sql(), schema(), &ctx, &cq, true, limit, 500, false).unwrap();
        let messages: Vec<String> = stream.by_ref().map(|r| r.rec.message.clone()).collect();
        assert_eq!(messages.len(), limit);
        assert!(
            messages.iter().enumerate().all(|(i, m)| *m == format!("event {i}")),
            "time order across both files"
        );
        let coverage = stream.finish().unwrap();
        assert_eq!((coverage.total, coverage.analysed), (2 * n as u64, limit as u64));
        assert!(!coverage.is_complete());
        // Exact under the limit: everything, nothing counted twice.
        let all = EventStream::windowed(&conn, &select, &sf.all_sql(), schema(), &ctx, &cq, true, usize::MAX, 500, false).unwrap();
        let coverage = all.finish().unwrap();
        assert_eq!((coverage.total, coverage.analysed), (2 * n as u64, 2 * n as u64));
        // Newest first: the windows backwards, each sorted descending.
        let desc = EventStream::windowed(&conn, &select, &sf.all_sql(), schema(), &ctx, &cq, true, 3_000, 500, true).unwrap();
        let newest: Vec<String> = desc.map(|r| r.rec.message.clone()).collect();
        let total = 2 * n;
        assert!(
            newest.iter().enumerate().all(|(i, m)| *m == format!("event {}", total - 1 - i)),
            "descending across windows"
        );
        // Not exact: every candidate is read and checked by the engine (all match here). No match: empty.
        let stream = EventStream::ordered(&conn, &select, &sf.all_sql(), schema(), &ctx, &cq, false, 5).unwrap();
        let coverage = stream.finish().unwrap();
        assert_eq!((coverage.total, coverage.analysed), (2 * n as u64, 5));
        let mut empty = EventStream::ordered(&conn, &select, "FALSE", schema(), &ctx, &cq, true, 5).unwrap();
        assert!(empty.next().is_none());
        assert_eq!(empty.finish().unwrap().total, 0);
        drop(conn);
        drop(store);
    }

    #[test]
    fn cache_keys_are_stable_and_canonical() {
        assert_eq!(fnv1a(""), "cbf29ce484222325");
        assert_eq!(fnv1a("a"), "af63dc4c8601ec8c");
        let a = Filter {
            levels: vec![debrief_core::model::Level::Error, debrief_core::model::Level::Warning],
            sources: vec![3, 1],
            ..Filter::default()
        };
        let b = Filter {
            levels: vec![debrief_core::model::Level::Warning, debrief_core::model::Level::Error],
            sources: vec![1, 3, 3],
            ..Filter::default()
        };
        assert_eq!(canonical(&a), canonical(&b));
        assert_ne!(canonical(&a), canonical(&Filter::default()));
    }
}
