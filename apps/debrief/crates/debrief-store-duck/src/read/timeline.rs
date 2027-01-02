//! The list of lanes and their bars. Counts answer them where there are some ([`super::counting`]); else the events do, by SQL or by
//! a scan of what SQL can't decide. All give the same numbers.

use super::counting::{self, Answering, Kept, Lanes};
use super::{for_each_batch, minutes, Ctx};
use crate::sql::{group_key_expr, lit, rows_sql, SqlFilter, FROM};
use crate::tallies::Tally;
use crate::{engine, event_id, Inner};
use debrief_core::batch::SourceId;
use debrief_core::model::Level;
use debrief_core::ports::lanes::{Drawing, Looked};
use debrief_core::ports::page::{DataVersion, PageKey};
use debrief_core::ports::timeline::{BarsOf, BarsReply, BarsRequest, LaneHead, LaneKey, LaneRule, LanesReply, LanesRequest, Step};
use debrief_core::ports::{Filter, StoreResult};
use debrief_core::query::CompiledQuery;
use debrief_core::row::{ArrowRow, BatchSlots, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::Connection;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::time::Instant;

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

    fn add(&mut self, key: &str, (first, last): (i64, i64), total: u64, matched: u64, errors: u64) {
        let lane = self.lane(key);
        (lane.first, lane.last) = (lane.first.min(first), lane.last.max(last));
        lane.total += total;
        lane.matched += matched;
        lane.errors += errors;
    }
}

/// Which events a question is about, for SQL: `key` names an event's lane.
struct Events<'a> {
    key: &'a str,
    /// Belongs to the lanes.
    lanes: String,
    /// Matches the filter.
    matches: String,
}

impl Inner {
    fn time_to_count(&self) -> Instant {
        Instant::now() + crate::lock(&self.pace).0
    }

    fn looked(&self, conn: &Connection, cq: &CompiledQuery) -> StoreResult<Looked> {
        Ok(Looked {
            rule: LaneRule::of(&cq.group_by),
            reading_in: self.is_importing(),
            part: None,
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
        let cq = ctx.criteria(&asked.query)?;
        let mut looked = self.looked(&conn, &cq)?;
        let mut heads = Heads::default();
        match self.answering(&conn, &ctx, &asked.query, &cq, None, self.time_to_count())? {
            Some(counts) => {
                counted_heads(
                    &conn,
                    &counts,
                    &Lanes::of(&conn, &ctx, &asked.query, &cq)?,
                    &asked.query,
                    &mut heads,
                )?;
                looked.part = counts.part;
            }
            None => self.heads_of_events(&conn, &ctx, &asked.query, &mut heads)?,
        }
        let lanes = heads.0.into_values().collect();
        Ok(asked.answer(lanes, looked))
    }

    fn heads_of_events(&self, conn: &Connection, ctx: &Ctx, query: &Filter, heads: &mut Heads) -> StoreResult<()> {
        let (f, cq) = self.compile(ctx, query)?;
        match group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields).filter(|_| f.exact) {
            Some(key) => {
                let sql = format!(
                    "SELECT {key} AS k, min(e.ts), max(e.ts), count(*), count(*) FILTER ({}), count(*) FILTER (e.level >= {})
                     FROM {FROM} WHERE e.ts IS NOT NULL AND {} GROUP BY k",
                    f.content_sql(),
                    Level::Error.index(),
                    f.structural_sql()
                );
                heads_sql(conn, &sql, heads)
            }
            None => self.timed(conn, ctx, &f, &cq, "TRUE", &mut |row, key, matched| {
                let ts = row.row.ts().unwrap_or_default();
                let errors = u64::from(row.level() >= Level::Error);
                heads.add(key, (ts, ts), 1, u64::from(matched), errors);
            }),
        }
    }

    pub(super) fn bars(&self, req: &BarsRequest) -> StoreResult<BarsReply> {
        let req = &BarsRequest {
            query: self.resolve_window(&req.query)?.into_owned(),
            ..req.clone()
        };
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let cq = ctx.criteria(&req.query)?;
        let mut drawing = Drawing::begin(req, self.looked(&conn, &cq)?)?;
        let (query, cq) = match req.of {
            BarsOf::Each(_) => (req.query.clone(), cq),
            BarsOf::Together => {
                let query = counting::together(&req.query);
                let cq = ctx.criteria(&query)?;
                (query, cq)
            }
        };
        let Some(counts) = self.answering(&conn, &ctx, &query, &cq, Some((req.step, req.whole())), self.time_to_count())? else {
            self.bars_of_events(&conn, &ctx, req, true, &mut drawing)?;
            return Ok(drawing.finish());
        };
        let lanes = Lanes::of(&conn, &ctx, &query, &cq)?;
        if let Some(kept) = &counts.kept {
            kept_bars(&conn, req, kept, counts.matches.is_none(), &mut drawing)?;
        }
        let asked = counting::levels(&req.query);
        for tally in &counts.lanes {
            let of = counting::lanes_of(tally, &lanes);
            for (i, lane) in &of {
                let writer = &tally.counted.writers[*i as usize];
                if let Some(first) = writer.first {
                    drawing.source(lane, SourceId(writer.source), first);
                }
            }
            if counts.matches.is_none() {
                draw(tally, &of, req.step, &asked, &mut drawing);
            }
        }
        for tally in counts.matches.iter().flatten() {
            draw(tally, &counting::lanes_of(tally, &lanes), req.step, &asked, &mut drawing);
        }
        if counts.marks {
            let lifecycle = lifecycle(req, &ctx);
            for tally in counts.matches.as_ref().unwrap_or(&counts.lanes) {
                let of = counting::lanes_of(tally, &lanes);
                for mark in &tally.marks {
                    let matched = mark.matched && asked[usize::from(mark.level)];
                    let mask = mark.markers & if matched { ctx.visible } else { lifecycle };
                    let kind = ctx.marker_kinds.get(mask.trailing_zeros() as usize);
                    if let (Some(lane), Some(kind)) = (of.get(&mark.writer), kind) {
                        drawing.mark(lane, kind, 1, mark.key, &mark.message);
                    }
                }
            }
        } else {
            self.bars_of_events(&conn, &ctx, req, false, &mut drawing)?;
        }
        drawing.part(counts.part);
        Ok(drawing.finish())
    }

    /// The marks of a question, and with `bars` also its bars and logs, from the events.
    fn bars_of_events(&self, conn: &Connection, ctx: &Ctx, req: &BarsRequest, bars: bool, drawing: &mut Drawing) -> StoreResult<()> {
        let (f, cq) = self.compile(ctx, &req.query)?;
        let lifecycle = lifecycle(req, ctx);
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
            let only = match bars {
                true => "TRUE".to_string(),
                false => format!("e.markers <> 0 AND {}", within(req.whole())),
            };
            return self.timed(conn, ctx, &f, &cq, &only, &mut |row, lane, matched| {
                let ts = row.row.ts().unwrap_or_default();
                if bars {
                    drawing.source(lane, row.row.source(), ts);
                }
                if bars && matched {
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
            });
        };
        let of_lanes = match req.of {
            BarsOf::Together => String::new(),
            BarsOf::Each(_) if lanes.is_empty() => return Ok(()),
            BarsOf::Each(_) => format!(" AND ({key}) IN ({lanes})"),
        };
        let events = Events {
            key: &key,
            lanes: format!("e.ts IS NOT NULL AND {}{of_lanes}", f.structural_sql()),
            matches: f.content_sql(),
        };
        if bars {
            self.bars_sql(conn, req, &events, drawing)?;
        }
        self.marks_sql(conn, req, ctx, lifecycle, &events, drawing)
    }

    fn bars_sql(&self, conn: &Connection, req: &BarsRequest, of: &Events, drawing: &mut Drawing) -> StoreResult<()> {
        // Lanes × bars and lanes × logs are grouped apart: their product (thousands of logs × hundreds of bars) needed more
        // memory than the limit with ten million events.
        let Events { key, lanes, matches } = of;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {key} AS k, {} AS b, e.level, count(*) FROM {FROM} WHERE {lanes} AND ({matches}) AND {} GROUP BY ALL",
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
                "SELECT {key} AS k, e.source, min(e.ts) FROM {FROM} WHERE {lanes} GROUP BY ALL"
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
        let Events { key, lanes, matches } = of;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT k, mask, n, struct_extract(f, 'ts'), struct_extract(f, 'source'), struct_extract(f, 'line'), struct_extract(f, 'id'), msg FROM (
                   SELECT k, mask, b, count(*) AS n, min(o) AS f, arg_min(message, o) AS msg FROM (
                     SELECT {key} AS k, {} AS b, e.message AS message,
                            struct_pack(ts := e.ts, source := e.source, line := e.line, id := e.id) AS o,
                            CASE WHEN ({matches}) THEN e.markers & {visible}::UBIGINT ELSE e.markers & {lifecycle}::UBIGINT END AS mask
                     FROM {FROM} WHERE {lanes} AND {} AND (e.markers & {any}::UBIGINT) <> 0)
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

    /// Hands each timed event that belongs to the lanes to `visit`, with its lane and whether the filter matches it; for what SQL
    /// can't decide (field filters, regex text, the query language). `only` narrows them as SQL. In no order.
    fn timed(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        f: &SqlFilter,
        cq: &CompiledQuery,
        only: &str,
        visit: &mut dyn FnMut(&ArrowRow<'_>, &str, bool),
    ) -> StoreResult<()> {
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE e.ts IS NOT NULL AND {only} AND {}",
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
        heads.add(
            &key,
            (r.get(1).map_err(engine)?, r.get(2).map_err(engine)?),
            r.get(3).map_err(engine)?,
            r.get(4).map_err(engine)?,
            r.get(5).map_err(engine)?,
        );
    }
    Ok(())
}

/// The lanes from the counts that answer their question.
fn counted_heads(conn: &Connection, counts: &Answering, lanes: &Lanes, query: &Filter, heads: &mut Heads) -> StoreResult<()> {
    let levels = counting::levels(query);
    if let Some(kept) = &counts.kept {
        let columns = format!(
            "w.k, min(w.first), max(w.last), sum(c.n)::UBIGINT, coalesce(sum(c.n) FILTER (c.level IN ({})), 0)::UBIGINT,
             coalesce(sum(c.n) FILTER (c.level >= {}), 0)::UBIGINT",
            // With a filter, its own counts say what matches. No level has this number.
            if counts.matches.is_some() { "255" } else { &kept.levels },
            Level::Error.index()
        );
        let condition = format!("{} GROUP BY w.k", kept.writers);
        heads_sql(conn, &minutes::sql(&kept.ask(None, &columns, &condition)), heads)?;
    }
    for tally in &counts.lanes {
        let of = counting::lanes_of(tally, lanes);
        for (i, lane) in &of {
            let writer = &tally.counted.writers[*i as usize];
            if let Some(times) = writer.first.zip(writer.last) {
                heads.add(lane, times, 0, 0, 0);
            }
        }
        for row in tally.counted.of_step(tally.step(None)) {
            if let Some(lane) = of.get(&row.writer) {
                let level = usize::from(row.level);
                let matched = if counts.matches.is_none() && levels[level] { row.n } else { 0 };
                let errors = if level >= Level::Error.index() { row.n } else { 0 };
                heads.add(lane, (i64::MAX, i64::MIN), row.n, matched, errors);
            }
        }
    }
    for tally in counts.matches.iter().flatten() {
        let of = counting::lanes_of(tally, lanes);
        for row in tally.counted.of_step(tally.step(None)) {
            // Is the lane not counted yet, it comes with a later answer.
            let head = of.get(&row.writer).and_then(|lane| heads.0.get_mut(lane));
            if let Some(head) = head.filter(|_| levels[usize::from(row.level)]) {
                head.matched += row.n;
            }
        }
    }
    Ok(())
}

/// The bars of a tally; `of` are the lanes of its writers.
fn draw(tally: &Tally, of: &HashMap<u32, String>, step: Step, levels: &[bool; 6], drawing: &mut Drawing) {
    let kept = tally.step(Some(step));
    for row in tally.counted.of_step(kept).filter(|row| levels[usize::from(row.level)]) {
        if let (Some(lane), Some(time)) = (of.get(&row.writer), row.time) {
            drawing.count(lane, time * i64::from(kept) * 1_000, level(row.level), row.n);
        }
    }
}

/// The marks that are shown although the filter doesn't match them.
fn lifecycle(req: &BarsRequest, ctx: &Ctx) -> u64 {
    match req.always_show_lifecycle {
        true => ctx.lifecycle & ctx.visible,
        false => 0,
    }
}

/// The logs of the lanes, and with `bars` also their bars, from the counts of the segments.
fn kept_bars(conn: &Connection, req: &BarsRequest, kept: &Kept, bars: bool, drawing: &mut Drawing) -> StoreResult<()> {
    let writers = match &req.of {
        BarsOf::Together => kept.writers.clone(),
        BarsOf::Each(lanes) => {
            // No lane of a log has such a name, so nothing is left out.
            let names: Vec<String> = lanes.iter().filter_map(|l| lit(l.as_str())).collect();
            if names.is_empty() {
                return Ok(());
            }
            format!("{} AND w.k IN ({})", kept.writers, names.join(", "))
        }
    };
    if bars {
        kept_counts(conn, req, kept, &writers, drawing)?;
    }
    let logs = minutes::sql(&minutes::Ask::SourcesOf {
        key: &kept.key,
        condition: &writers,
    });
    let mut stmt = conn.prepare(&logs).map_err(engine)?;
    let mut rows = stmt.query([]).map_err(engine)?;
    while let Some(r) = rows.next().map_err(engine)? {
        let lane: String = r.get(0).map_err(engine)?;
        drawing.source(&lane, SourceId(r.get(1).map_err(engine)?), r.get(2).map_err(engine)?);
    }
    Ok(())
}

fn kept_counts(conn: &Connection, req: &BarsRequest, kept: &Kept, writers: &str, drawing: &mut Drawing) -> StoreResult<()> {
    let seconds = req.step.ms() / 1_000;
    let columns = format!("w.k, ((c.at - ((c.at % {seconds} + {seconds}) % {seconds})) * 1000)::BIGINT AS b, c.level, sum(c.n)::UBIGINT");
    let span = req.whole();
    let condition = format!(
        "{writers} AND c.level IN ({}) AND c.at BETWEEN {} AND {} GROUP BY w.k, b, c.level",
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
    Ok(())
}

/// When the step begins that the event `e` lies in, as SQL. Steps are counted from 1970, and `%` has the sign of the time.
pub(super) fn beginning(step: Step) -> String {
    let ms = step.ms();
    format!("(e.ts - ((e.ts % {ms} + {ms}) % {ms}))")
}

fn within(span: TimeSpan) -> String {
    format!("e.ts BETWEEN {} AND {}", span.from(), span.last())
}
