//! A page of events, and the events of given ids.

use super::{count, for_each_batch, Ctx};
use crate::sql::{order_by, rows_sql, SqlFilter, FROM, TIME_KEY};
use crate::{engine, Inner};
use debrief_core::batch::{BatchRow, EventId};
use debrief_core::ports::{EventView, EventsReply, EventsRequest, Filter, PageQuery, PageReply, StoreResult};
use debrief_core::query::CompiledQuery;
use debrief_core::row::{to_record, RowRef};
use duckdb::Connection;
use std::collections::HashMap;
use std::ops::ControlFlow;

impl Inner {
    fn view(&self, ctx: &Ctx, row: &BatchRow<'_>, cq: &CompiledQuery) -> EventView {
        let rec = to_record(row);
        let source_name = ctx.name(row.source().0).to_string();
        EventView {
            id: row.id(),
            ts: row.ts(),
            ts_state: row.ts_state(),
            level: rec.level,
            group: cq.group_key(&rec, &source_name),
            markers: ctx.marker_names(rec.markers),
            message: rec.message,
            template: rec.template,
            exception: rec.exception,
            fields: rec.fields,
            source: row.source(),
            source_name,
            line: row.line(),
            ordinal: u64::from(row.line()),
            byte_offset: row.byte_offset(),
            search_match: None,
        }
    }

    /// Ids of the matching events in time order (the scan fallback).
    fn matching_ids(&self, conn: &Connection, ctx: &Ctx, f: &SqlFilter, cq: &CompiledQuery) -> StoreResult<Vec<u64>> {
        let mut ids = Vec::new();
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE {} {}",
            rows_sql(&self.schema),
            f.all_sql(),
            order_by(false)
        );
        for_each_batch(conn, &sql, &self.schema, &mut |batch| {
            ctx.each_match(&batch, cq, f.exact, &mut |row| ids.push(row.id().get()));
            ControlFlow::Continue(())
        })?;
        Ok(ids)
    }

    pub(super) fn page(&self, req: &PageQuery) -> StoreResult<PageReply> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &req.query)?;
        let limit = req.rows();
        let display = |pos: usize, total: usize| if req.descending { total - 1 - pos } else { pos };
        // No criteria: the time-order positions give the page directly (no sort).
        if f.exact && f.structural.is_empty() && f.content.is_empty() && !self.is_importing() {
            let total = count(&conn, "SELECT count(*) FROM ord")?;
            let mut offset = req.offset;
            let mut anchor_index = None;
            if let Some(a) = req.anchor {
                let pos: Option<u64> = conn
                    .query_row("SELECT pos FROM ord WHERE id = ?", duckdb::params![a.0], |r| r.get(0))
                    .ok();
                if let Some(pos) = pos {
                    let idx = display(pos as usize, total);
                    anchor_index = Some(idx);
                    offset = idx - idx % limit;
                }
            }
            let offset = offset.min(total);
            let end = (offset + limit).min(total);
            let (lo, hi) = if req.descending {
                (total - end, total - offset)
            } else {
                (offset, end)
            };
            let mut stmt = conn
                .prepare("SELECT id FROM ord WHERE pos >= ? AND pos < ? ORDER BY pos")
                .map_err(engine)?;
            let mut wanted = stmt
                .query_map(duckdb::params![lo as u64, hi as u64], |r| r.get::<_, u64>(0))
                .map_err(engine)?
                .collect::<Result<Vec<u64>, _>>()
                .map_err(engine)?;
            if req.descending {
                wanted.reverse();
            }
            let rows = self.rows_by_id(&conn, &ctx, &wanted, &cq)?;
            return Ok(PageReply {
                total,
                offset,
                rows,
                anchor_index,
            });
        }
        if f.exact {
            let w = f.all_sql();
            let total = count(&conn, &format!("SELECT count(*) FROM {FROM} WHERE {w}"))?;
            let mut offset = req.offset;
            let mut anchor_index = None;
            if let Some(a) = req.anchor {
                let key: Option<(i64, u32, u32)> = conn
                    .query_row(
                        &format!("SELECT {TIME_KEY}, e.source, e.line FROM {FROM} WHERE {w} AND e.id = {}", a.0),
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .ok();
                if let Some((k, s, l)) = key {
                    let before = format!(
                        "{TIME_KEY} < {k} OR ({TIME_KEY} = {k} AND (e.source < {s} OR (e.source = {s} AND (e.line < {l} OR (e.line = {l} AND e.id < {})))))",
                        a.0
                    );
                    let pos = count(&conn, &format!("SELECT count(*) FROM {FROM} WHERE {w} AND ({before})"))?;
                    let idx = display(pos, total);
                    anchor_index = Some(idx);
                    offset = idx - idx % limit;
                }
            }
            let offset = offset.min(total);
            // Two phases: the page's ids by the sort key (narrow columns only), then their rows.
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT e.id FROM {FROM} WHERE {w} {} LIMIT {limit} OFFSET {offset}",
                    order_by(req.descending)
                ))
                .map_err(engine)?;
            let wanted = stmt
                .query_map([], |r| r.get::<_, u64>(0))
                .map_err(engine)?
                .collect::<Result<Vec<u64>, _>>()
                .map_err(engine)?;
            let rows = self.rows_by_id(&conn, &ctx, &wanted, &cq)?;
            return Ok(PageReply {
                total,
                offset,
                rows,
                anchor_index,
            });
        }
        let ids = self.matching_ids(&conn, &ctx, &f, &cq)?;
        let total = ids.len();
        let mut offset = req.offset;
        let mut anchor_index = None;
        if let Some(a) = req.anchor {
            if let Some(pos) = ids.iter().position(|id| *id == a.0) {
                let idx = display(pos, total);
                anchor_index = Some(idx);
                offset = idx - idx % limit;
            }
        }
        let offset = offset.min(total);
        let end = (offset + limit).min(total);
        let wanted: Vec<u64> = (offset..end).map(|i| ids[display(i, total)]).collect();
        let rows = self.rows_by_id(&conn, &ctx, &wanted, &cq)?;
        Ok(PageReply {
            total,
            offset,
            rows,
            anchor_index,
        })
    }

    /// [`debrief_core::ports::Query::events`].
    pub(crate) fn events(&self, req: &EventsRequest) -> StoreResult<EventsReply> {
        req.check()?;
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let q = Filter {
            group_by: req.group_by.clone(),
            ..Filter::default()
        };
        let (_, cq) = self.compile(&ctx, &q)?;
        let ids: Vec<u64> = req.ids.iter().map(|i| i.0).collect();
        let found = self.views(&conn, &ctx, &ids, &cq)?;
        Ok(EventsReply::of(&req.ids, |id| found.get(&id).cloned()))
    }

    /// The grid rows of `ids` (at most a page), in that order.
    fn rows_by_id(&self, conn: &Connection, ctx: &Ctx, ids: &[u64], cq: &CompiledQuery) -> StoreResult<Vec<EventView>> {
        let mut found = self.views(conn, ctx, ids, cq)?;
        Ok(ids.iter().filter_map(|id| found.remove(&EventId(*id))).collect())
    }

    /// The grid rows of those of `ids` that exist.
    fn views(&self, conn: &Connection, ctx: &Ctx, ids: &[u64], cq: &CompiledQuery) -> StoreResult<HashMap<EventId, EventView>> {
        let mut by_id = HashMap::new();
        if ids.is_empty() {
            return Ok(by_id);
        }
        let list: Vec<String> = ids.iter().map(u64::to_string).collect();
        // Only the segments whose id blocks hold the ids are read.
        let mut sorted: Vec<u64> = ids.to_vec();
        sorted.sort_unstable();
        let seg_dir = self.dir.join(crate::segments::SEGMENTS_DIR);
        let mut files = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT file, first_id, end_id FROM segments").map_err(engine)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?)))
                .map_err(engine)?;
            for row in rows {
                let (file, first, end) = row.map_err(engine)?;
                let at = sorted.partition_point(|i| *i < first);
                if sorted.get(at).is_some_and(|i| *i < end) {
                    files.push(seg_dir.join(file).to_string_lossy().into_owned());
                }
            }
        }
        if files.is_empty() {
            return Ok(by_id);
        }
        let sql = format!(
            "SELECT {} FROM {} e WHERE e.id IN ({}) AND {}",
            rows_sql(&self.schema),
            crate::schema::parquet_from(&files),
            list.join(", "),
            crate::schema::READY
        );
        for_each_batch(conn, &sql, &self.schema, &mut |batch| {
            for r in batch.rows() {
                by_id.insert(r.id(), self.view(ctx, &r, cq));
            }
            ControlFlow::Continue(())
        })?;
        Ok(by_id)
    }
}
