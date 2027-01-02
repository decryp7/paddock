//! The `Query` port: summary, page, timeline and facet as SQL where the filter compiles exactly, else a
//! scan of the SQL-prefiltered events in time order through the engine's `CompiledQuery`.

mod counting;
mod facet;
pub(crate) mod minutes;
mod page;
mod timeline;

use crate::sql::{self, order_by, rows_sql, text_expr, Fields, SqlFilter, FROM};
use crate::{engine, DuckStore, Inner};
use debrief_core::analysis::FieldStats;
use debrief_core::api::{
    ChartData, ChartRequest, CompletionRequest, ContextRequest, ExportRequest, ExportResult, Facet, FacetRequest, FieldInfo,
    FieldStatsRequest, FileKind, QueryRequest, SourceContext, SourceInfo,
};
use debrief_core::batch::{EventBatch, EventSchema, BATCH_ROWS};
use debrief_core::ingest::SourceReport;
use debrief_core::instance::KeyScopes;
use debrief_core::limits::{FieldPath, Selection, KEPT_FIELDS};
use debrief_core::model::Level;
use debrief_core::ports::page::{PageQuery, PageReply, ReadQuery, ReadReply, ScreenPages};
use debrief_core::ports::{
    BarsReply, BarsRequest, Bounded, Cut, EventsReply, EventsRequest, Filter, LanesReply, LanesRequest, Query, StoreResult, SummaryReply,
};
use debrief_core::ql::{Completion, QlError, QlResult};
use debrief_core::query::CompiledQuery;
use debrief_core::row::{ArrowRow, BatchSlots};
use duckdb::arrow::array::{BooleanArray, RecordBatch, StructArray};
use duckdb::arrow::compute::filter_record_batch;
use duckdb::Connection;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

/// Distinct values counted per field (as the in-memory field index caps them).
const MAX_DISTINCT: usize = debrief_core::analysis::field_stats::MAX_DISTINCT;

/// Field list and instance key, computed once per generation of the events.
pub(crate) struct Derived {
    fields: Vec<FieldInfo>,
    /// Some file of the store has more fields than it keeps numbers of.
    may_miss_fields: bool,
    default_group_by: Vec<String>,
    key_scopes: Arc<KeyScopes>,
}

fn file_kind(s: &str) -> FileKind {
    match s {
        "Binary" => FileKind::Binary,
        "Compressed" => FileKind::Compressed,
        "ArchiveMember" => FileKind::ArchiveMember,
        _ => FileKind::Text,
    }
}

/// The summary's source entry of an import report.
pub(crate) fn report_source(r: &SourceReport) -> SourceInfo {
    SourceInfo {
        id: r.id.0,
        path: r.path.clone(),
        group: debrief_core::workspace::group_of(&r.name),
        name: r.name.clone(),
        importer: r.importer.clone(),
        records: r.events,
        skipped: r.skipped,
        dropped: r.dropped,
        split_events: 0,
        step_stats: r.step_stats.clone(),
        error: None,
        from: r.from,
        to: r.to,
        offset_ms: 0,
        file_kind: r.file_kind,
        timestamp_issue: None,
        routed_from: None,
        problems: r.problems.clone(),
        identity: Vec::new(),
        parser: Some(r.parser.id.clone()),
        encoding: r.encoding.clone(),
    }
}

/// The import problems of each source (ADR 0020 §2: the Explorer lists them), from the diagnostics table, as the
/// in-memory store keeps them per source; kinds this build does not know are left out.
fn source_problems(conn: &Connection, sources: &mut [SourceInfo]) -> StoreResult<()> {
    use debrief_core::ingest::{Problem, ProblemKind};
    let mut by_source: HashMap<u32, Vec<Problem>> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT source, kind, count, samples FROM diagnostics ORDER BY source, kind")
        .map_err(engine)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(engine)?;
    for row in rows {
        let (source, kind, count, samples) = row.map_err(engine)?;
        let Some(kind) = ProblemKind::from_id(&kind) else { continue };
        let mut sample_lines: Vec<u32> = serde_json::from_str(&samples).unwrap_or_default();
        sample_lines.truncate(debrief_core::ingest::MAX_SAMPLES);
        by_source.entry(source).or_default().push(Problem { kind, count, sample_lines });
    }
    for s in sources {
        if let Some(mut p) = by_source.remove(&s.id) {
            p.sort_by_key(|p| p.kind);
            s.problems = p;
        }
    }
    Ok(())
}

/// What every read needs besides the filter.
pub(crate) struct Ctx {
    pub(crate) names: HashMap<u32, String>,
    /// The same names, shared by the rows streamed to analyses.
    pub(crate) shared_names: HashMap<u32, Arc<str>>,
    pub(crate) marker_kinds: Vec<String>,
    pub(crate) visible: u64,
    pub(crate) lifecycle: u64,
    pub(crate) default_group_by: Vec<String>,
    /// Where the identity fields of the default key apply (ADR 0020).
    pub(crate) key_scopes: Arc<KeyScopes>,
    /// Where fields are read from (declared and promoted columns).
    pub(crate) fields: Fields,
}

impl Ctx {
    /// What the query asks for, without the work that finding it takes.
    fn criteria(&self, q: &Filter) -> StoreResult<CompiledQuery> {
        CompiledQuery::new_scoped(q, &self.default_group_by, &self.key_scopes, &self.marker_kinds)
            .map_err(|e| debrief_core::ports::StoreError::Invalid(format!("{e:#}")))
    }

    pub(crate) fn name(&self, source: u32) -> &str {
        self.names.get(&source).map_or("", String::as_str)
    }

    /// Calls `f` with each row of `batch` that matches `cq` (every row when the SQL was `exact`).
    pub(crate) fn each_match(&self, batch: &EventBatch, cq: &CompiledQuery, exact: bool, f: &mut dyn FnMut(&ArrowRow<'_>)) {
        let slots = if exact {
            BatchSlots::default()
        } else {
            BatchSlots::resolve(cq.keys(), batch.schema())
        };
        for r in batch.rows() {
            let row = ArrowRow {
                row: r,
                source: self.name(r.source().0),
                slots: &slots,
            };
            if exact || cq.matches_row(&row) {
                f(&row);
            }
        }
    }

    fn marker_names(&self, mask: u64) -> Vec<String> {
        let mask = mask & self.visible;
        (0..self.marker_kinds.len())
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| self.marker_kinds[i].clone())
            .collect()
    }
}

/// Runs `sql` (selecting `e.*`) and hands its rows to `f` as validated batches of at most
/// [`BATCH_ROWS`] events, streaming (the result is never materialised whole).
pub(crate) fn for_each_batch(
    conn: &Connection,
    sql: &str,
    schema: &Arc<EventSchema>,
    f: &mut dyn FnMut(EventBatch) -> ControlFlow<()>,
) -> StoreResult<()> {
    let mut stmt = conn.prepare(sql).map_err(engine)?;
    // Executes the query; the chunks are fetched below without the iterator, which panics on errors.
    let _ = stmt.stream_arrow([]).map_err(engine)?;
    while let Some(chunk) = stmt.step().map_err(engine)? {
        let rb = RecordBatch::from(&chunk as &StructArray);
        let mut offset = 0;
        while offset < rb.num_rows() {
            let len = (rb.num_rows() - offset).min(BATCH_ROWS);
            let batch = EventBatch::try_new(schema.clone(), rb.slice(offset, len)).map_err(engine)?;
            offset += len;
            if f(batch).is_break() {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub(crate) fn count(conn: &Connection, sql: &str) -> StoreResult<usize> {
    conn.query_row(sql, [], |r| r.get::<_, u64>(0)).map(|n| n as usize).map_err(engine)
}

impl Inner {
    pub(crate) fn ctx(&self, conn: &Connection) -> StoreResult<Ctx> {
        let profile = self.profile();
        let mut names = HashMap::new();
        let mut stmt = conn.prepare("SELECT id, name FROM sources").map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        for row in rows {
            let (id, name) = row.map_err(engine)?;
            names.insert(id, name);
        }
        Ok(Ctx {
            shared_names: names.iter().map(|(k, v)| (*k, Arc::from(v.as_str()))).collect(),
            names,
            marker_kinds: profile.markers.iter().map(|m| m.kind.clone()).collect(),
            visible: self.registry().visible_markers(&profile.markers),
            lifecycle: profile.lifecycle_mask,
            default_group_by: self.derived(conn)?.default_group_by.clone(),
            key_scopes: self.derived(conn)?.key_scopes.clone(),
            fields: self.fields(conn)?,
        })
    }

    /// The schema and the keys every segment promotes to a text column.
    pub(crate) fn fields(&self, conn: &Connection) -> StoreResult<Fields> {
        use std::collections::BTreeSet;
        // Per segment file, the keys it promotes as text.
        let mut text: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut stmt = conn.prepare("SELECT file, promoted FROM segments").map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        for row in rows {
            let (file, promoted) = row.map_err(engine)?;
            let p = crate::promote::Promotion::decode(&promoted);
            let keys = p
                .keys
                .into_iter()
                .filter(|(_, t)| *t == crate::promote::PType::Text)
                .map(|(k, _)| k)
                .collect();
            text.insert(file, keys);
        }
        // A key is read from its column when every segment that has the key promotes it as text (a
        // segment without the key reads the column as NULL, as the key is missing there).
        let mut promoted: BTreeSet<String> = text.values().flatten().cloned().collect();
        let mut stmt = conn.prepare("SELECT file, key FROM segment_fields").map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        for row in rows {
            let (file, key) = row.map_err(engine)?;
            if promoted.contains(&key) && !text.get(&file).is_some_and(|t| t.contains(&key)) {
                promoted.remove(&key);
            }
        }
        Ok(Fields {
            schema: self.schema.clone(),
            promoted_text: promoted,
        })
    }

    /// The field list and default instance key of the current events (cached per generation).
    fn derived(&self, conn: &Connection) -> StoreResult<Arc<Derived>> {
        let generation = self.generation.load(std::sync::atomic::Ordering::SeqCst);
        if let Some((g, d)) = crate::lock(&self.derived).as_ref() {
            if *g == generation {
                return Ok(d.clone());
            }
        }
        let profile = self.profile();
        // Computed once per data version and profile, and kept in the database (a reopened project does
        // not scan its fields again).
        let cache_key =
            serde_json::to_string(&(&profile.profile.instance, &profile.profile.extract, &profile.profile.pipeline)).unwrap_or_default();
        // Read before the fields are: when the data changes meanwhile, what is kept belongs to the older version.
        let asked = crate::results::Asked {
            version: self.data_version(conn)?,
            kind: "fields",
            query: &cache_key,
        };
        if let Some((_, value)) = self.kept_result(conn, asked) {
            type Kept = (Vec<FieldInfo>, bool, Vec<String>, KeyScopes);
            if let Ok((fields, may_miss_fields, default_group_by, key_scopes)) = serde_json::from_str::<Kept>(&value) {
                let d = Arc::new(Derived {
                    fields,
                    may_miss_fields,
                    default_group_by,
                    key_scopes: Arc::new(key_scopes),
                });
                *crate::lock(&self.derived) = Some((generation, d.clone()));
                return Ok(d);
            }
        }
        // From the per-segment field catalog (R2b): counts are exact; the distinct count is exact when every
        // segment has at most ten values (their top values are all listed).
        let mut acc: BTreeMap<String, (u64, u64, u64, HashSet<String>, bool)> = BTreeMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT key, rows, numeric_rows, distinct_est, top_values FROM segment_fields")
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, u64>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (key, rows, numeric, distinct, top) = row.map_err(engine)?;
                let top: Vec<(String, u64)> = serde_json::from_str(&top).unwrap_or_default();
                let e = acc.entry(key).or_insert((0, 0, 0, HashSet::new(), true));
                e.0 += rows;
                e.1 += numeric;
                e.2 += distinct;
                e.4 &= distinct as usize <= top.len();
                e.3.extend(top.into_iter().map(|(v, _)| v));
            }
        }
        // Keys with more values than a segment lists: counted exactly in one statement while the store is
        // small, else estimated (the segments' estimates summed: high-cardinality values rarely repeat
        // across segments).
        let total = count(conn, "SELECT count(*) FROM events")?;
        let mut exact: HashMap<String, u64> = HashMap::new();
        if (total as u64) < self.preaggregate_above.load(std::sync::atomic::Ordering::Relaxed) {
            let fields = self.fields(conn)?;
            let unlisted: Vec<(&String, String)> = acc
                .iter()
                .filter(|(_, e)| !e.4)
                .filter_map(|(k, _)| text_expr(k, &fields).map(|x| (k, x)))
                .collect();
            // One key per statement: the distinct values of every key at once exceeded DuckDB's memory limit.
            for (k, x) in unlisted {
                let n = count(conn, &format!("SELECT count(DISTINCT {x}) FROM {FROM}"))?;
                exact.insert(k.clone(), n as u64);
            }
        }
        let fields: Vec<(String, (u64, u64, u64))> = acc
            .into_iter()
            .map(|(k, (rows, numeric, summed, values, listed))| {
                let distinct = match exact.get(&k) {
                    Some(n) => *n,
                    None if listed => values.len() as u64,
                    None => summed.min(rows).max(values.len() as u64),
                };
                (k, (rows, distinct, rows - numeric.min(rows)))
            })
            .collect();
        let derived: HashSet<&str> = profile
            .extractors
            .iter()
            .flat_map(|e| e.fields.iter().map(|(n, _)| n.as_str()))
            .chain(profile.pipeline.calc_fields())
            .collect();
        let mut infos: Vec<FieldInfo> = fields
            .into_iter()
            .map(|(name, (count, distinct, non_numeric))| FieldInfo {
                derived: derived.contains(name.as_str()),
                count: count as usize,
                distinct: (distinct as usize).min(MAX_DISTINCT),
                numeric: non_numeric == 0,
                name,
            })
            .collect();
        infos.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        let (default_group_by, key_scopes) = self.instance_key(conn, &profile, &infos)?;
        let d = Arc::new(Derived {
            fields: infos,
            may_miss_fields: crate::stats::may_miss_fields(conn).map_err(engine)?,
            default_group_by,
            key_scopes: Arc::new(key_scopes),
        });
        if let Ok(value) = serde_json::to_string(&(&d.fields, d.may_miss_fields, &d.default_group_by, &*d.key_scopes)) {
            self.keep_result(conn, asked, &value, &[]);
        }
        *crate::lock(&self.derived) = Some((generation, d.clone()));
        Ok(d)
    }

    /// The automatic instance key, its candidates checked per source as the workspace checks them
    /// (`debrief_core::instance`, ADR 0020): one grouped count over the events of the candidate fields present.
    /// Also where its identity fields apply: only to the sources whose importer or parser declares them.
    fn instance_key(
        &self,
        conn: &Connection,
        profile: &debrief_core::profile::CompiledProfile,
        infos: &[FieldInfo],
    ) -> StoreResult<(Vec<String>, KeyScopes)> {
        let cfg = &profile.profile.instance;
        if !cfg.key.is_empty() {
            return Ok((cfg.key.clone(), KeyScopes::default()));
        }
        // The identity fields each source's importer and parser (ADR 0026) declare, by source id.
        let mut declared: Vec<(u32, String, Vec<String>)> = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT id, name, importer, parser_id FROM sources WHERE ready ORDER BY id")
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(engine)?;
            let importers = self.registry().importers();
            let set = self.parser_set();
            for row in rows {
                let (id, name, importer, parser) = row.map_err(engine)?;
                let mut fields = match importer.as_deref() {
                    Some(i) => match importers.find(i) {
                        Some(imp) => imp.identity_fields(),
                        None => importers
                            .binary_importers()
                            .find(|b| b.id() == i)
                            .map(|b| b.identity_fields())
                            .unwrap_or_default(),
                    },
                    None => Vec::new(),
                };
                if let Some(p) = parser {
                    for f in set.identity_of(&p) {
                        if !fields.contains(f) {
                            fields.push(f.clone());
                        }
                    }
                }
                declared.push((id, name, fields));
            }
        }
        let mut identity: Vec<String> = Vec::new();
        for f in declared.iter().flat_map(|(_, _, fields)| fields) {
            if !identity.contains(f) {
                identity.push(f.clone());
            }
        }
        let scopes = KeyScopes::new(cfg, declared.iter().map(|(_, name, fields)| (name.as_str(), fields.as_slice())));
        let candidates = debrief_core::instance::candidates(cfg, &identity);
        let fields = self.fields(conn)?;
        // Every field a candidate names (any case variant), at most 64.
        let counted: Vec<(&str, String)> = infos
            .iter()
            .filter(|f| candidates.iter().any(|c| c.eq_ignore_ascii_case(&f.name)))
            .filter_map(|f| text_expr(&f.name, &fields).map(|x| (f.name.as_str(), x)))
            .take(64)
            .collect();
        let mut events: Vec<usize> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut presence = Presence::default();
        if !counted.is_empty() {
            let select: String = counted.iter().map(|(_, x)| format!(", count(nullif({x}, ''))")).collect();
            let sql = format!("SELECT e.source, count(*){select} FROM {FROM} GROUP BY e.source ORDER BY e.source");
            let mut stmt = conn.prepare(&sql).map_err(engine)?;
            let mut rows = stmt.query([]).map_err(engine)?;
            while let Some(r) = rows.next().map_err(engine)? {
                let i = events.len();
                let source = r.get::<_, u32>(0).map_err(engine)?;
                names.push(
                    declared
                        .iter()
                        .find(|(id, _, _)| *id == source)
                        .map(|(_, n, _)| n.clone())
                        .unwrap_or_default(),
                );
                events.push(r.get::<_, u64>(1).map_err(engine)? as usize);
                for (k, (name, _)) in counted.iter().enumerate() {
                    let n = r.get::<_, u64>(k + 2).map_err(engine)? as usize;
                    presence.0.insert(((*name).to_string(), i), n);
                }
            }
        } else {
            events = vec![0; count(conn, "SELECT count(*) FROM sources WHERE ready")?];
        }
        let presence = debrief_core::instance::ScopedPresence {
            inner: &presence,
            scopes: &scopes,
            names: &names,
        };
        Ok((
            debrief_core::instance::instance_key(cfg, &identity, infos, &events, &presence),
            scopes,
        ))
    }

    pub(crate) fn compile(&self, ctx: &Ctx, q: &Filter) -> StoreResult<(SqlFilter, CompiledQuery)> {
        let resolved = self.resolve_window(q)?;
        let q = resolved.as_ref();
        let source = WithHits {
            fields: &ctx.fields,
            inner: self,
            keep: std::cell::RefCell::new(Vec::new()),
        };
        let (mut f, cq) = sql::compile_scoped(q, &ctx.default_group_by, &ctx.key_scopes, &ctx.marker_kinds, &source)?;
        f.keep = source.keep.into_inner();
        Ok((f, cq))
    }

    /// The query with a live window ("the last 5 minutes") resolved into `from`: before the newest event, or
    /// the system clock with `[live] clock = "wall"`.
    pub(crate) fn resolve_window<'q>(&self, q: &'q Filter) -> StoreResult<std::borrow::Cow<'q, Filter>> {
        if !matches!(q.time, debrief_core::query::Times::Live { .. }) {
            return Ok(std::borrow::Cow::Borrowed(q));
        }
        let now = if debrief_core::query::live_clock_is_wall(&self.profile().profile) {
            debrief_core::query::wall_ms()
        } else {
            let conn = self.conn()?;
            let newest: Option<i64> = conn.query_row("SELECT max(ts) FROM events", [], |r| r.get(0)).map_err(engine)?;
            newest.unwrap_or_else(debrief_core::query::wall_ms)
        };
        Ok(debrief_core::query::resolve_live_window(q, now))
    }

    /// The hits file of a word search, or `None` when the index cannot answer it exactly (unavailable, not
    /// caught up with the segments, or too many hits).
    fn word_hits(&self, words: &debrief_core::words::WordQuery) -> anyhow::Result<Option<crate::hits::Hits>> {
        let Some(fts) = self.fts.as_ref() else { return Ok(None) };
        let conn = self.conn().map_err(|e| anyhow::anyhow!("{e}"))?;
        let pending: u64 = conn.query_row("SELECT count(*) FROM segments WHERE NOT indexed", [], |r| r.get(0))?;
        if pending > 0 {
            return Ok(None);
        }
        let index = &fts.shared.fts;
        let key = format!("{:?}|{:?}|{}", words.terms, words.prefixes, index.docs());
        let generation = self.generation.load(std::sync::atomic::Ordering::SeqCst);
        self.hits
            .get_or_write(&key, generation, || index.all_ids(words, crate::fts::MAX_FILTER_HITS))
    }

    pub(crate) fn summary(&self) -> StoreResult<SummaryReply> {
        let conn = self.conn()?;
        let derived = self.derived(&conn)?;
        let (total, untimed, from, to) = conn
            .query_row(
                "SELECT count(*), count(*) FILTER (WHERE ts IS NULL), min(ts), max(ts) FROM events",
                [],
                |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .map_err(engine)?;
        let mut levels: BTreeMap<Level, usize> = Level::ALL.iter().map(|l| (*l, 0)).collect();
        let mut stmt = conn.prepare("SELECT level, count(*) FROM events GROUP BY level").map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, u8>(0)?, r.get::<_, u64>(1)?)))
            .map_err(engine)?;
        for row in rows {
            let (l, n) = row.map_err(engine)?;
            if let Some(level) = Level::ALL.get(l as usize) {
                levels.insert(*level, n as usize);
            }
        }
        let mut sources = Vec::new();
        let mut stmt = conn
            .prepare("SELECT id, sources.path, name, importer, file_kind, events, skipped, dropped, ts_from, ts_to, parser_id, coalesce((SELECT offset_ms FROM clock_offsets c WHERE c.path = sources.path), 0), e.label, e.confidence, e.origin FROM sources LEFT JOIN source_encodings e ON e.path = sources.path WHERE ready ORDER BY name")
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| {
                let name: String = r.get(2)?;
                Ok(SourceInfo {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    group: debrief_core::workspace::group_of(&name),
                    name,
                    importer: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    file_kind: file_kind(&r.get::<_, Option<String>>(4)?.unwrap_or_default()),
                    records: r.get::<_, u64>(5)? as usize,
                    skipped: r.get::<_, u64>(6)? as usize,
                    dropped: r.get::<_, u64>(7)? as usize,
                    split_events: 0,
                    step_stats: Vec::new(),
                    error: None,
                    from: r.get(8)?,
                    to: r.get(9)?,
                    offset_ms: r.get(11)?,
                    timestamp_issue: None,
                    routed_from: None,
                    problems: Vec::new(),
                    identity: Vec::new(),
                    parser: r.get(10)?,
                    encoding: crate::encodings::info(r.get(12)?, r.get(13)?, r.get(14)?),
                })
            })
            .map_err(engine)?;
        for row in rows {
            sources.push(row.map_err(engine)?);
        }
        source_problems(&conn, &mut sources)?;
        let missing = derived.may_miss_fields.then(|| {
            Cut::maybe(
                &KEPT_FIELDS,
                FieldPath::lit("fields"),
                derived.fields.len() as u64,
                Selection::First { from: 0 },
            )
        });
        let profile = self.profile();
        Ok(SummaryReply {
            total: total as usize,
            untimed: untimed as usize,
            from,
            to,
            levels,
            sources,
            unrecognized: self.unrecognized(),
            fields: Bounded::with(derived.fields.clone(), missing),
            default_group_by: derived.default_group_by.clone(),
            marker_kinds: profile.markers.iter().map(|m| m.kind.clone()).collect(),
            profile_name: profile.profile.name.clone(),
        })
    }

    fn scan(&self, q: &Filter, visit: &mut dyn FnMut(&EventBatch) -> ControlFlow<()>) -> StoreResult<()> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, q)?;
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE {} {}",
            rows_sql(&self.schema),
            f.all_sql(),
            order_by(false)
        );
        let mut failed = None;
        for_each_batch(&conn, &sql, &self.schema, &mut |batch| {
            if f.exact {
                return visit(&batch);
            }
            let mut keep = vec![false; batch.num_rows()];
            ctx.each_match(&batch, &cq, false, &mut |row| keep[row.row.index()] = true);
            let keep = BooleanArray::from(keep);
            if keep.true_count() == 0 {
                return ControlFlow::Continue(());
            }
            match filter_record_batch(batch.record_batch(), &keep)
                .map_err(engine)
                .and_then(|rb| EventBatch::try_new(batch.schema().clone(), rb).map_err(engine))
            {
                Ok(b) => visit(&b),
                Err(e) => {
                    failed = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        failed.map_or(Ok(()), Err)
    }
}

impl ScreenPages for DuckStore {
    fn page(&self, req: &PageQuery) -> StoreResult<PageReply> {
        self.inner.screen_page(req)
    }
}

impl Query for DuckStore {
    fn summary(&self) -> StoreResult<SummaryReply> {
        self.inner.summary()
    }

    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply> {
        self.inner.look(&req.page, req.count)?.read()
    }

    fn events(&self, req: &EventsRequest) -> StoreResult<EventsReply> {
        self.inner.events(req)
    }

    fn timeline_lanes(&self, req: &LanesRequest) -> StoreResult<LanesReply> {
        self.inner.lanes(req)
    }
    fn timeline_bars(&self, req: &BarsRequest) -> StoreResult<BarsReply> {
        self.inner.bars(req)
    }

    fn facet(&self, req: &FacetRequest) -> StoreResult<Facet> {
        self.inner.facet(req)
    }

    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&EventBatch) -> ControlFlow<()>) -> StoreResult<()> {
        self.inner.scan(filter, visit)
    }

    fn chart(&self, req: &ChartRequest) -> StoreResult<ChartData> {
        let query = self.inner.resolve_window(&req.query)?.into_owned();
        self.inner.chart(&ChartRequest { query, ..req.clone() })
    }

    fn field_stats(&self, req: &FieldStatsRequest) -> StoreResult<Bounded<FieldStats>> {
        self.inner.field_stats(req)
    }

    fn source_context(&self, req: &ContextRequest) -> StoreResult<SourceContext> {
        self.inner.source_context(req)
    }

    fn run_query_with(&self, req: &QueryRequest, control: &debrief_core::ql::QueryControl) -> StoreResult<QlResult> {
        self.inner.run_query_with(req, control)
    }

    fn check_query(&self, text: &str) -> StoreResult<Option<QlError>> {
        self.inner.check_query(text)
    }

    fn complete_query(&self, req: &CompletionRequest) -> StoreResult<Bounded<Vec<Completion>>> {
        self.inner.complete_query(req)
    }

    fn export(&self, req: &ExportRequest) -> StoreResult<ExportResult> {
        self.inner.export(req)
    }

    fn catalogue(&self, req: &debrief_core::catalogue::CatalogueRequest) -> StoreResult<debrief_core::catalogue::CatalogueReply> {
        self.inner.catalogue(req)
    }

    fn catalogue_status(
        &self,
        req: &debrief_core::catalogue::CatalogueStatusRequest,
    ) -> StoreResult<debrief_core::catalogue::CatalogueStatus> {
        self.inner.catalogue_status(req)
    }
}

/// The fields of a statement plus the word hits of its smart search (kept alive with the filter).
struct WithHits<'a> {
    fields: &'a sql::Fields,
    inner: &'a Inner,
    keep: std::cell::RefCell<Vec<Arc<crate::hits::HitsFile>>>,
}

impl sql::FieldSource for WithHits<'_> {
    fn events(&self) -> &debrief_core::batch::EventSchema {
        self.fields.events()
    }
    fn promoted_text(&self, key: &str) -> bool {
        self.fields.promoted_text(key)
    }
    fn word_hits(&self, words: &debrief_core::words::WordQuery) -> Option<String> {
        match self.inner.word_hits(words) {
            Ok(Some(hits)) => {
                let (sql, file) = hits.condition()?;
                self.keep.borrow_mut().extend(file);
                Some(sql)
            }
            Ok(None) => None,
            Err(e) => {
                log::warn!("word search falls back to substrings: {e:#}");
                None
            }
        }
    }
}

/// Events carrying a field, by (field, source position).
#[derive(Default)]
struct Presence(HashMap<(String, usize), usize>);

impl debrief_core::instance::FieldPresence for Presence {
    fn count_in(&self, field: &str, source: usize) -> usize {
        self.0.get(&(field.to_string(), source)).copied().unwrap_or(0)
    }
}
