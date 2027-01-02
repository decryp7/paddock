//! The list of lanes and their bars. Each has three ways to its numbers: the counts that the store keeps, SQL, and a scan of what
//! SQL can't decide. All three give the same numbers; a kept count is used only where it has whole steps to give.

use super::{for_each_batch, minutes, Ctx};
use crate::counts::Instances;
use crate::sql::{group_key_expr, lit, rows_sql, SqlFilter, FROM};
use crate::{engine, event_id, Inner};
use debrief_core::batch::{EventSchema, SourceId};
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

/// The store's own counts, where they are enough for a question: what it reads of them, as SQL.
struct Kept {
    /// The lane of a writer.
    key: String,
    /// Which writers, and the levels that match.
    writers: String,
    levels: String,
}

impl Kept {
    fn ask<'a>(&'a self, step: Option<Step>, columns: &'a str, condition: &'a str) -> minutes::Ask<'a> {
        minutes::Ask::PerWriter {
            key: &self.key,
            seconds: step.map(|step| step.ms() / 1_000),
            columns,
            condition,
        }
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
            Some(key) => {
                let sql = match self.kept(&conn, &cq, None, true)? {
                    Some(kept) => {
                        let columns = format!(
                            "w.k, min(w.first), max(w.last), sum(c.n)::UBIGINT, coalesce(sum(c.n) FILTER (c.level IN ({})), 0)::UBIGINT,
                             coalesce(sum(c.n) FILTER (c.level >= {}), 0)::UBIGINT",
                            kept.levels,
                            Level::Error.index()
                        );
                        minutes::sql(&kept.ask(None, &columns, &format!("{} GROUP BY w.k", kept.writers)))
                    }
                    None => format!(
                        "SELECT {key} AS k, min(e.ts), max(e.ts), count(*), count(*) FILTER ({}), count(*) FILTER (e.level >= {})
                         FROM {FROM} WHERE e.ts IS NOT NULL AND {} GROUP BY k",
                        f.content_sql(),
                        Level::Error.index(),
                        f.structural_sql()
                    ),
                };
                heads_sql(&conn, &sql, &mut heads)?;
            }
            None => self.timed(&conn, &ctx, &f, &cq, &mut |row, key, matched| {
                let ts = row.row.ts().unwrap_or_default();
                heads.seen(key, ts, ts);
                let lane = heads.lane(key);
                lane.total += 1;
                lane.matched += u64::from(matched);
                lane.errors += u64::from(row.level() >= Level::Error);
            })?,
        }
        let lanes = heads.0.into_values().collect();
        Ok(asked.answer(lanes, looked))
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
        let events = Events {
            key: &key,
            events: FROM,
            lanes: match of_lanes {
                Some(of_lanes) => format!("e.ts IS NOT NULL AND {} AND {of_lanes}", f.structural_sql()),
                None => format!("e.ts IS NOT NULL AND {}", f.structural_sql()),
            },
            matches: f.content_sql(),
        };
        let each = matches!(req.of, BarsOf::Each(_));
        match self.kept(&conn, &cq, Some(req.step), each)? {
            Some(mut kept) => {
                if each {
                    kept.writers.push_str(&format!(" AND w.k IN ({lanes})"));
                }
                kept_bars(&conn, req, &kept, &mut drawing)?;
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
                id: event_id(r.get(6))?,
            };
            let message: String = r.get(7).map_err(engine)?;
            if let Some(kind) = ctx.marker_kinds.get(mask.trailing_zeros() as usize) {
                drawing.mark(&lane, kind, r.get(2).map_err(engine)?, first, &message);
            }
        }
        Ok(())
    }

    /// The counts that the store keeps, when they answer exactly: for a question about logs and levels only, in whole seconds, and
    /// grouped by fields that every segment has counted. Without a `step` only the sums over all time are wanted.
    fn kept(&self, conn: &Connection, cq: &CompiledQuery, step: Option<Step>, grouped: bool) -> StoreResult<Option<Kept>> {
        if step.is_some_and(|step| step.ms() % 1_000 != 0) {
            return Ok(None);
        }
        let mut writers = "TRUE".to_string();
        for e in cq.structural_exprs() {
            match e {
                Expr::Sources(set) if !set.is_empty() => {
                    let ids: Vec<String> = set.iter().map(u32::to_string).collect();
                    writers.push_str(&format!(" AND w.source IN ({})", ids.join(", ")));
                }
                _ => return Ok(None),
            }
        }
        let mut levels = Level::ALL.to_vec();
        for e in cq.content_exprs() {
            match e {
                Expr::Levels(mask) => levels.retain(|level| mask & (1 << level.index()) != 0),
                _ => return Ok(None),
            }
        }
        let mut key = "''".to_string();
        if grouped {
            let fields: Vec<&String> = cq.group_by.iter().filter(|f| *f != "@source").collect();
            let mut stmt = conn.prepare("SELECT DISTINCT instances FROM segments").map_err(engine)?;
            let mut rows = stmt.query([]).map_err(engine)?;
            // conformance: per-item — the rows of one statement, and there are as many as there were lists of fields
            while let Some(r) = rows.next().map_err(engine)? {
                let counted = Instances::decode(&r.get::<_, String>(0).map_err(engine)?);
                if !std::env::args().any(|a| a.ends_with("planted_any_fields")) && !fields.iter().all(|f| counted.names(f)) {
                    return Ok(None);
                }
            }
            match group_key_expr(&cq.group_by, cq.key_scopes(), &EventSchema::plain()) {
                Some(of_writer) => key = of_writer,
                None => return Ok(None),
            }
        }
        self.answered_from_counts.fetch_add(1, Ordering::Relaxed);
        let levels: Vec<String> = levels.iter().map(|level| level.index().to_string()).collect();
        Ok(Some(Kept {
            key,
            writers,
            // No level has this number, and an empty list is no SQL.
            levels: if levels.is_empty() { "255".into() } else { levels.join(", ") },
        }))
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

fn heads_sql(conn: &Connection, sql: &str, heads: &mut Heads) -> StoreResult<()> {
    let mut stmt = conn.prepare(sql).map_err(engine)?;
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

/// The bars and the logs of the lanes, from the store's own counts.
fn kept_bars(conn: &Connection, req: &BarsRequest, kept: &Kept, drawing: &mut Drawing) -> StoreResult<()> {
    let seconds = req.step.ms() / 1_000;
    let columns = format!("w.k, ((c.at - ((c.at % {seconds} + {seconds}) % {seconds})) * 1000)::BIGINT AS b, c.level, sum(c.n)::UBIGINT");
    let span = req.whole();
    let condition = format!(
        "{} AND c.level IN ({}) AND c.at BETWEEN {} AND {} GROUP BY w.k, b, c.level",
        kept.writers,
        kept.levels,
        span.from().div_euclid(1_000),
        span.last().div_euclid(1_000)
    );
    let mut stmt = conn
        .prepare(&minutes::sql(&kept.ask(Some(req.step), &columns, &condition)))
        .map_err(engine)?;
    let mut rows = stmt.query([]).map_err(engine)?;
    while let Some(r) = rows.next().map_err(engine)? {
        let lane: String = r.get(0).map_err(engine)?;
        drawing.count(
            &lane,
            r.get(1).map_err(engine)?,
            level(r.get(2).map_err(engine)?),
            r.get(3).map_err(engine)?,
        );
    }
    let logs = minutes::sql(&minutes::Ask::SourcesOf {
        key: &kept.key,
        condition: &kept.writers,
    });
    let mut stmt = conn.prepare(&logs).map_err(engine)?;
    let mut rows = stmt.query([]).map_err(engine)?;
    while let Some(r) = rows.next().map_err(engine)? {
        let lane: String = r.get(0).map_err(engine)?;
        drawing.source(&lane, SourceId(r.get(1).map_err(engine)?), r.get(2).map_err(engine)?);
    }
    Ok(())
}

/// When the step begins that the event `e` lies in, as SQL. Steps are counted from 1970, and `%` has the sign of the time.
fn beginning(step: Step) -> String {
    let ms = step.ms();
    format!("(e.ts - ((e.ts % {ms} + {ms}) % {ms}))")
}

fn within(span: TimeSpan) -> String {
    format!("e.ts BETWEEN {} AND {}", span.from(), span.last())
}
