//! The list of lanes and their bars. Each has three ways to its numbers: the counts that the store keeps, SQL, and a scan of what
//! SQL can't decide. All three give the same numbers; a kept count is used only where it has whole steps to give.

use super::{count, for_each_batch, minutes, Ctx};
use crate::lanes::LaneCounts;
use crate::sql::{group_key_expr, lit, rows_sql, SqlFilter, FROM};
use crate::{engine, Inner};
use debrief_core::batch::{EventId, SourceId};
use debrief_core::model::Level;
use debrief_core::ports::lanes::{Drawing, Looked};
use debrief_core::ports::page::{DataVersion, PageKey};
use debrief_core::ports::timeline::{BarsOf, BarsReply, BarsRequest, LaneHead, LaneKey, LaneRule, LanesReply, LanesRequest, Step};
use debrief_core::ports::StoreResult;
use debrief_core::ql::Expr;
use debrief_core::query::CompiledQuery;
use debrief_core::row::{ArrowRow, BatchSlots, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::Connection;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;

/// The level that a column holds as a number.
fn level(n: u8) -> Level {
    Level::ALL[usize::from(n).min(Level::ALL.len() - 1)]
}

/// The lanes while they are counted.
#[derive(Default)]
struct Heads(HashMap<String, LaneHead>);

impl Heads {
    fn lane(&mut self, key: &str) -> &mut LaneHead {
        self.0.entry(key.to_string()).or_insert_with(|| LaneHead {
            key: LaneKey::new(key),
            first: i64::MAX,
            last: i64::MIN,
            total: 0,
            matched: 0,
            errors: 0,
        })
    }

    fn seen(&mut self, key: &str, first: i64, last: i64) {
        let lane = self.lane(key);
        (lane.first, lane.last) = (lane.first.min(first), lane.last.max(last));
    }
}

/// Counts that the store keeps, where they are enough for a question.
struct Kept {
    of: KeptBy,
    /// Only these logs; `None`: all.
    sources: Option<Vec<u32>>,
    /// The levels that match, one bit each.
    levels: u8,
}

enum KeptBy {
    /// Events per minute of each log. The lane of each log; `None`: nobody asked for lanes.
    Minute(Option<HashMap<u32, String>>),
    /// Events per unit of each lane, because some logs hold several lanes.
    Lane(LaneCounts),
}

impl KeptBy {
    fn unit_ms(&self) -> i64 {
        match self {
            KeptBy::Minute(_) => 60_000,
            KeptBy::Lane(counts) => counts.unit_ms,
        }
    }
}

fn numbers(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

impl Kept {
    /// The name of a row's lane. `None`: the log isn't ready, and it has no lane.
    fn lane<'a>(&'a self, key: Option<&'a str>, source: Option<u32>) -> Option<&'a str> {
        match &self.of {
            KeptBy::Minute(None) => Some(""),
            KeptBy::Minute(Some(lanes)) => lanes.get(&source?).map(String::as_str),
            KeptBy::Lane(_) => key,
        }
    }

    fn matches(&self, n: u8) -> bool {
        self.levels & (1 << level(n).index()) != 0
    }

    /// Hands `(lane, beginning of the unit, level, events)` of each unit that begins in `span` to `visit`.
    fn counts(&self, conn: &Connection, span: Option<TimeSpan>, visit: &mut dyn FnMut(&str, i64, u8, u64)) -> StoreResult<()> {
        let unit = self.of.unit_ms();
        let column = match &self.of {
            KeptBy::Minute(_) => "h.minute",
            KeptBy::Lane(_) => "h.unit",
        };
        let mut conds = vec![format!("{column} IS NOT NULL")];
        conds.extend(self.sources.as_ref().map(|s| format!("h.source IN ({})", numbers(s))));
        if let Some(span) = span {
            conds.push(format!(
                "{column} BETWEEN {} AND {}",
                span.from().div_euclid(unit),
                span.last().div_euclid(unit)
            ));
        }
        let sql = match &self.of {
            KeptBy::Minute(_) => {
                conds.push("h.source IN (SELECT id FROM sources WHERE ready)".into());
                minutes::sql(&minutes::Ask::PerSource {
                    condition: &conds.join(" AND "),
                })
            }
            KeptBy::Lane(counts) => format!(
                "SELECT h.k, NULL::UINTEGER, h.unit, h.level, sum(h.n) FROM lane_units h WHERE {} AND {} GROUP BY ALL",
                counts.condition(),
                conds.join(" AND ")
            ),
        };
        let mut stmt = conn.prepare(&sql).map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let key: Option<String> = r.get(0).map_err(engine)?;
            let source: Option<u32> = r.get(1).map_err(engine)?;
            let at: i64 = r.get(2).map_err(engine)?;
            if let Some(lane) = self.lane(key.as_deref(), source) {
                visit(lane, at.saturating_mul(unit), r.get(3).map_err(engine)?, r.get(4).map_err(engine)?);
            }
        }
        Ok(())
    }

    /// Hands `(lane, log, first time, last time)` to `visit`; these times are exact.
    fn sources(&self, conn: &Connection, visit: &mut dyn FnMut(&str, u32, i64, i64)) -> StoreResult<()> {
        let sql = match &self.of {
            KeptBy::Minute(_) => {
                let only = self
                    .sources
                    .as_ref()
                    .map(|s| format!(" AND id IN ({})", numbers(s)))
                    .unwrap_or_default();
                format!(
                    "SELECT NULL::VARCHAR, id, ts_from, ts_to FROM sources WHERE ready AND ts_from IS NOT NULL AND ts_to IS NOT NULL{only}"
                )
            }
            KeptBy::Lane(counts) => format!("SELECT k, source, tmin, tmax FROM lane_sources WHERE {}", counts.condition()),
        };
        let mut stmt = conn.prepare(&sql).map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let key: Option<String> = r.get(0).map_err(engine)?;
            let source: u32 = r.get(1).map_err(engine)?;
            if let Some(lane) = self.lane(key.as_deref(), Some(source)) {
                visit(lane, source, r.get(2).map_err(engine)?, r.get(3).map_err(engine)?);
            }
        }
        Ok(())
    }
}

/// Which events a question is about, for SQL: `key` names an event's lane, `events` is where they are read from.
struct Events<'a> {
    key: &'a str,
    events: &'a str,
    /// Belongs to the lanes.
    lanes: String,
    /// Matches the filter.
    matches: String,
}

impl Inner {
    fn looked(&self, conn: &Connection, cq: &CompiledQuery) -> StoreResult<Looked> {
        Ok(Looked {
            rule: LaneRule::of(&cq.group_by),
            reading_in: self.is_importing(),
            version: DataVersion::new(self.data_version(conn)?),
        })
    }

    pub(super) fn lanes(&self, req: &LanesRequest) -> StoreResult<LanesReply> {
        req.check()?;
        // A live window bounds the lanes as a range does.
        let asked = LanesRequest {
            query: self.resolve_window(&req.query)?.into_owned(),
            ..req.clone()
        };
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &asked.query)?;
        let looked = self.looked(&conn, &cq)?;
        let mut heads = Heads::default();
        match group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields).filter(|_| f.exact) {
            Some(key) => match self.kept(&conn, &cq, Some(&key), None)? {
                Some(kept) => {
                    kept.counts(&conn, None, &mut |lane, _, n, events| {
                        let lane = heads.lane(lane);
                        lane.total += events;
                        lane.matched += if kept.matches(n) { events } else { 0 };
                        lane.errors += if level(n) >= Level::Error { events } else { 0 };
                    })?;
                    kept.sources(&conn, &mut |lane, _, first, last| heads.seen(lane, first, last))?;
                }
                None => self.heads_sql(&conn, &key, &f, &mut heads)?,
            },
            None => self.timed(&conn, &ctx, &f, &cq, &mut |row, key, matched| {
                let ts = row.row.ts().unwrap_or_default();
                heads.seen(key, ts, ts);
                let lane = heads.lane(key);
                lane.total += 1;
                lane.matched += u64::from(matched);
                lane.errors += u64::from(row.level() >= Level::Error);
            })?,
        }
        // While logs are read in, a count can know a lane that the times don't know yet.
        let lanes = heads.0.into_values().filter(|l| l.first <= l.last).collect();
        Ok(asked.answer(lanes, looked))
    }

    fn heads_sql(&self, conn: &Connection, key: &str, f: &SqlFilter, heads: &mut Heads) -> StoreResult<()> {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {key} AS k, min(e.ts), max(e.ts), count(*), count(*) FILTER ({}), count(*) FILTER (e.level >= {})
                 FROM {FROM} WHERE e.ts IS NOT NULL AND {} GROUP BY k",
                f.content_sql(),
                Level::Error.index(),
                f.structural_sql()
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let key: String = r.get(0).map_err(engine)?;
            heads.seen(&key, r.get(1).map_err(engine)?, r.get(2).map_err(engine)?);
            let lane = heads.lane(&key);
            lane.total = r.get(3).map_err(engine)?;
            lane.matched = r.get(4).map_err(engine)?;
            lane.errors = r.get(5).map_err(engine)?;
        }
        Ok(())
    }

    pub(super) fn bars(&self, req: &BarsRequest) -> StoreResult<BarsReply> {
        let req = &BarsRequest {
            query: self.resolve_window(&req.query)?.into_owned(),
            ..req.clone()
        };
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &req.query)?;
        let mut drawing = Drawing::begin(req, self.looked(&conn, &cq)?)?;
        let lifecycle = match req.always_show_lifecycle {
            true => ctx.lifecycle & ctx.visible,
            false => 0,
        };
        // The lanes asked for, as SQL: `None` when a name can't stand in it (it has a NUL), and the scan answers.
        let (key, lanes) = match &req.of {
            BarsOf::Together => (Some("''".to_string()), Some(String::new())),
            BarsOf::Each(lanes) => (
                group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields),
                lanes
                    .iter()
                    .map(|l| lit(l.as_str()))
                    .collect::<Option<Vec<_>>>()
                    .map(|l| l.join(", ")),
            ),
        };
        let (Some(key), Some(lanes), true) = (key, lanes, f.exact) else {
            self.timed(&conn, &ctx, &f, &cq, &mut |row, lane, matched| {
                let ts = row.row.ts().unwrap_or_default();
                drawing.source(lane, row.row.source(), ts);
                if matched {
                    drawing.count(lane, ts, row.level(), 1);
                }
                let mask = row.row.markers() & if matched { ctx.visible } else { lifecycle };
                if let Some(kind) = ctx.marker_kinds.get(mask.trailing_zeros() as usize) {
                    let first = PageKey {
                        ts: Some(ts),
                        source: row.row.source(),
                        ordinal: u64::from(row.row.line()),
                        id: row.row.id(),
                    };
                    drawing.mark(lane, kind, 1, first, row.row.message());
                }
            })?;
            return Ok(drawing.finish());
        };
        let of_lanes = match req.of {
            BarsOf::Together => None,
            BarsOf::Each(_) if lanes.is_empty() => return Ok(drawing.finish()),
            BarsOf::Each(_) => Some(format!("({key}) IN ({lanes})")),
        };
        let grouped = matches!(req.of, BarsOf::Each(_)).then_some(key.as_str());
        let and = |parts: [Option<String>; 2]| parts.into_iter().flatten().collect::<Vec<_>>().join(" AND ");
        let kept = self.kept(&conn, &cq, grouped, Some(req.step))?;
        let events = match &kept {
            // The marked events of these lanes are kept apart, with their lanes.
            Some(Kept {
                of: KeptBy::Lane(counts), ..
            }) => Events {
                key: "e.k",
                events: "lane_marks e",
                lanes: and([Some(counts.condition_of("e")), Some(format!("e.k IN ({lanes})"))]),
                matches: f.content_sql(),
            },
            _ => Events {
                key: &key,
                events: FROM,
                lanes: and([Some(format!("e.ts IS NOT NULL AND {}", f.structural_sql())), of_lanes]),
                matches: f.content_sql(),
            },
        };
        match &kept {
            Some(kept) => {
                kept.counts(&conn, Some(req.whole()), &mut |lane, ts, n, events| {
                    if kept.matches(n) {
                        drawing.count(lane, ts, level(n), events);
                    }
                })?;
                kept.sources(&conn, &mut |lane, source, first, _| drawing.source(lane, SourceId(source), first))?;
            }
            None => self.bars_sql(&conn, req, &events, &mut drawing)?,
        }
        self.marks_sql(&conn, req, &ctx, lifecycle, &events, &mut drawing)?;
        Ok(drawing.finish())
    }

    fn bars_sql(&self, conn: &Connection, req: &BarsRequest, of: &Events, drawing: &mut Drawing) -> StoreResult<()> {
        // Lanes × bars and lanes × logs are grouped apart: their product (thousands of logs × hundreds of bars) needed more
        // memory than the limit with ten million events.
        let Events {
            key,
            events,
            lanes,
            matches,
        } = of;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {key} AS k, {} AS b, e.level, count(*) FROM {events} WHERE {lanes} AND ({matches}) AND {} GROUP BY ALL",
                beginning(req.step),
                within(req.whole())
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let lane: String = r.get(0).map_err(engine)?;
            let n: u8 = r.get(2).map_err(engine)?;
            drawing.count(&lane, r.get(1).map_err(engine)?, level(n), r.get(3).map_err(engine)?);
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {key} AS k, e.source, min(e.ts) FROM {events} WHERE {lanes} GROUP BY ALL"
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let lane: String = r.get(0).map_err(engine)?;
            drawing.source(&lane, SourceId(r.get(1).map_err(engine)?), r.get(2).map_err(engine)?);
        }
        Ok(())
    }

    /// The marks, from the marked events, of which there are few.
    fn marks_sql(
        &self,
        conn: &Connection,
        req: &BarsRequest,
        ctx: &Ctx,
        lifecycle: u64,
        of: &Events,
        drawing: &mut Drawing,
    ) -> StoreResult<()> {
        let visible = ctx.visible;
        let any = visible | lifecycle;
        if any == 0 {
            return Ok(());
        }
        let Events {
            key,
            events,
            lanes,
            matches,
        } = of;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT k, mask, n, struct_extract(f, 'ts'), struct_extract(f, 'source'), struct_extract(f, 'line'), struct_extract(f, 'id'), msg FROM (
                   SELECT k, mask, b, count(*) AS n, min(o) AS f, arg_min(message, o) AS msg FROM (
                     SELECT {key} AS k, {} AS b, e.message AS message,
                            struct_pack(ts := e.ts, source := e.source, line := e.line, id := e.id) AS o,
                            CASE WHEN ({matches}) THEN e.markers & {visible}::UBIGINT ELSE e.markers & {lifecycle}::UBIGINT END AS mask
                     FROM {events} WHERE {lanes} AND {} AND (e.markers & {any}::UBIGINT) <> 0)
                   WHERE mask <> 0 GROUP BY k, mask, b)",
                beginning(req.step),
                within(req.whole())
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let lane: String = r.get(0).map_err(engine)?;
            let mask: u64 = r.get(1).map_err(engine)?;
            let first = PageKey {
                ts: Some(r.get(3).map_err(engine)?),
                source: SourceId(r.get(4).map_err(engine)?),
                ordinal: u64::from(r.get::<_, u32>(5).map_err(engine)?),
                id: EventId(r.get(6).map_err(engine)?),
            };
            let message: String = r.get(7).map_err(engine)?;
            if let Some(kind) = ctx.marker_kinds.get(mask.trailing_zeros() as usize) {
                drawing.mark(&lane, kind, r.get(2).map_err(engine)?, first, &message);
            }
        }
        Ok(())
    }

    /// The counts that the store keeps, when they answer exactly: in a large store that isn't reading in, for a question about logs
    /// and levels only, in whole units of theirs. `key` is the lane of an event; `None`: nobody asks for lanes. Without a `step`
    /// only the sums over all time are wanted.
    fn kept(&self, conn: &Connection, cq: &CompiledQuery, key: Option<&str>, step: Option<Step>) -> StoreResult<Option<Kept>> {
        let in_order = count(conn, "SELECT count(*) FROM ord")? as u64;
        if in_order < self.preaggregate_above.load(Ordering::Relaxed) || self.is_importing() {
            return Ok(None);
        }
        let mut sources: Option<Vec<u32>> = None;
        let mut levels: u8 = 0x3f;
        for e in cq.structural_exprs() {
            match e {
                Expr::Sources(set) if sources.is_none() && !set.is_empty() => sources = Some(set.iter().copied().collect()),
                _ => return Ok(None),
            }
        }
        for e in cq.content_exprs() {
            match e {
                Expr::Levels(mask) => levels &= *mask,
                _ => return Ok(None),
            }
        }
        let of = match key {
            None => KeptBy::Minute(None),
            Some(key) => match self.source_keys(conn, key)? {
                Some(lanes) => KeptBy::Minute(Some(lanes)),
                // They don't know which log an event is from.
                None if sources.is_some() => return Ok(None),
                None => match self.lane_counts(conn, key)? {
                    Some(counts) => KeptBy::Lane(counts),
                    None => return Ok(None),
                },
            },
        };
        let whole = step.is_none_or(|step| i64::try_from(step.ms()).is_ok_and(|ms| ms % of.unit_ms() == 0));
        if !whole {
            return Ok(None);
        }
        self.answered_from_counts.fetch_add(1, Ordering::Relaxed);
        Ok(Some(Kept { of, sources, levels }))
    }

    /// The instance key of each source, when every timed event of a source has the same one (cached per data
    /// version and instance key); `None` when some source has several (then lanes need the events).
    fn source_keys(&self, conn: &Connection, key: &str) -> StoreResult<Option<HashMap<u32, String>>> {
        if let Some(v) = self.cache_get(conn, "source-keys", key)? {
            if let Ok(m) = serde_json::from_str::<Option<HashMap<u32, String>>>(&v) {
                return Ok(m);
            }
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.source, {key} AS k FROM {FROM} WHERE e.ts IS NOT NULL GROUP BY ALL"
            ))
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        let mut out: Option<HashMap<u32, String>> = Some(HashMap::new());
        for row in rows {
            let (source, k) = row.map_err(engine)?;
            if let Some(m) = &mut out {
                if m.insert(source, k).is_some() {
                    out = None;
                }
            }
        }
        if let Ok(v) = serde_json::to_string(&out) {
            self.cache_put(conn, "source-keys", key, &v)?;
        }
        Ok(out)
    }

    /// Hands each timed event that belongs to the lanes to `visit`, with its lane and whether the filter matches it; for what SQL
    /// can't decide (field filters, regex text, the query language). In no order.
    fn timed(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        f: &SqlFilter,
        cq: &CompiledQuery,
        visit: &mut dyn FnMut(&ArrowRow<'_>, &str, bool),
    ) -> StoreResult<()> {
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE e.ts IS NOT NULL AND {}",
            rows_sql(&self.schema),
            f.structural_sql()
        );
        for_each_batch(conn, &sql, &self.schema, &mut |batch| {
            let slots = BatchSlots::resolve(cq.keys(), batch.schema());
            for r in batch.rows() {
                let row = ArrowRow {
                    row: r,
                    source: ctx.name(r.source().0),
                    slots: &slots,
                };
                let key = cq.group_key_of(&row);
                if cq.structural_row(&row, Some(&key)) {
                    visit(&row, &key, cq.content_row(&row));
                }
            }
            ControlFlow::Continue(())
        })
    }
}

/// When the step begins that the event `e` lies in, as SQL. Steps are counted from 1970, and `%` has the sign of the time.
fn beginning(step: Step) -> String {
    let ms = step.ms();
    format!("(e.ts - ((e.ts % {ms} + {ms}) % {ms}))")
}

fn within(span: TimeSpan) -> String {
    format!("e.ts BETWEEN {} AND {}", span.from(), span.last())
}
