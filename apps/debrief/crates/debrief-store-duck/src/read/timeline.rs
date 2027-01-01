//! The timeline: from the events per minute where that is enough, else in SQL, else by a scan.

use super::{count, for_each_batch, minutes, Ctx};
use crate::sql::{self, group_key_expr, order_by, rows_sql, SqlFilter, FROM};
use crate::{engine, Inner};
use debrief_core::api::{Lane, MarkerCluster, Timeline, TimelineRequest, MAX_LANE_SOURCES};
use debrief_core::ports::StoreResult;
use debrief_core::query::CompiledQuery;
use debrief_core::row::{ArrowRow, BatchSlots, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::Connection;
use std::collections::HashMap;
use std::ops::ControlFlow;

/// One timed event that belongs to a visible instance, as the timeline aggregates it.
struct Candidate {
    ts: i64,
    lane: usize,
    level: usize,
    matched: bool,
    mask: u64,
    source: u32,
    line: u32,
    id: u64,
    message: Option<String>,
}

/// Time order of an event: (ts, source, line, id).
type OrderKey = (i64, u32, u32, u64);

/// A marker cluster being collected, with the order key of its first event.
struct Cluster {
    first: OrderKey,
    cluster: MarkerCluster,
}

fn cluster_message(m: &str) -> String {
    m.chars().take(240).collect()
}

/// Lanes from their parts, sorted and truncated as the in-memory timeline does.
fn finish_lanes(mut lanes: Vec<Lane>, clusters: Vec<HashMap<(usize, usize), Cluster>>, limit: usize) -> (Vec<Lane>, usize) {
    for (lane, c) in lanes.iter_mut().zip(clusters) {
        lane.markers = c.into_values().map(|c| c.cluster).collect();
        lane.markers.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.kind.cmp(&b.kind)));
        lane.sources.sort_unstable();
    }
    lanes.sort_by(|a, b| a.first.cmp(&b.first).then_with(|| a.key.cmp(&b.key)));
    let truncated = lanes.len().saturating_sub(limit);
    lanes.truncate(limit);
    (lanes, truncated)
}

fn add_cluster(
    clusters: &mut HashMap<(usize, usize), Cluster>,
    kinds: &[String],
    mask: u64,
    bucket: usize,
    n: u32,
    first: OrderKey,
    message: &str,
) {
    let kind = mask.trailing_zeros() as usize;
    let Some(name) = kinds.get(kind) else { return };
    match clusters.get_mut(&(kind, bucket)) {
        Some(c) => {
            c.cluster.count += n;
            if first < c.first {
                c.first = first;
                c.cluster.ts = first.0;
                c.cluster.id = u32::try_from(first.3).unwrap_or(u32::MAX);
                c.cluster.message = cluster_message(message);
            }
        }
        None => {
            clusters.insert(
                (kind, bucket),
                Cluster {
                    first,
                    cluster: MarkerCluster {
                        kind: name.clone(),
                        bucket,
                        ts: first.0,
                        id: u32::try_from(first.3).unwrap_or(u32::MAX),
                        count: n,
                        message: cluster_message(message),
                    },
                },
            );
        }
    }
}

impl Inner {
    pub(super) fn timeline(&self, req: &TimelineRequest) -> StoreResult<Timeline> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &req.query)?;
        let buckets = req.buckets.clamp(10, 2000);
        let lifecycle = if req.always_show_lifecycle {
            ctx.lifecycle & ctx.visible
        } else {
            0
        };
        match group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields) {
            Some(key) if f.exact => {
                if let Some(t) = self.timeline_histogram(&conn, &ctx, &cq, &key, req, buckets, lifecycle)? {
                    return Ok(t);
                }
                self.timeline_sql(&conn, &ctx, &f, &key, req, buckets, lifecycle)
            }
            _ => self.timeline_scan(&conn, &ctx, &f, &cq, req, buckets, lifecycle),
        }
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

    /// The timeline from the per-segment minute × level × source histogram (R2b), for large stores when
    /// buckets are a minute or longer, the query only selects sources, a time range and levels, and each
    /// source belongs to one lane. Counts are those of whole minutes (a bucket edge inside a minute
    /// takes the whole minute), lane bounds are minutes. `None` when it does not apply.
    #[allow(clippy::too_many_arguments)]
    fn timeline_histogram(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        cq: &CompiledQuery,
        key: &str,
        req: &TimelineRequest,
        buckets: usize,
        lifecycle: u64,
    ) -> StoreResult<Option<Timeline>> {
        let positioned = count(conn, "SELECT count(*) FROM ord")? as u64;
        if positioned < self.preaggregate_above.load(std::sync::atomic::Ordering::Relaxed) || self.is_importing() {
            return Ok(None);
        }
        let mut sources: Option<Vec<u32>> = None;
        let mut levels: u8 = 0x3f;
        let mut range: Option<TimeSpan> = None;
        for e in cq.structural_exprs() {
            match e {
                debrief_core::ql::Expr::Sources(set) => sources = Some(set.iter().copied().collect()),
                debrief_core::ql::Expr::Time(span) => range = Some(*span),
                _ => return Ok(None),
            }
        }
        for e in cq.content_exprs() {
            match e {
                debrief_core::ql::Expr::Levels(mask) => levels &= *mask,
                _ => return Ok(None),
            }
        }
        // Bounds as the event query computes them: the sources' first and last timed events.
        let source_filter = sources
            .as_ref()
            .map(|s| format!(" AND id IN ({})", s.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")))
            .unwrap_or_default();
        let (min, max): (Option<i64>, Option<i64>) = conn
            .query_row(
                &format!("SELECT min(ts_from), max(ts_to) FROM sources WHERE ready{source_filter}"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(engine)?;
        let (shown, from, bucket_ms) = Self::bounds(req, min.zip(max), buckets);
        let last = shown.map_or(0, TimeSpan::last);
        // Each source in one lane: the minute histogram mapped to lanes. Otherwise the per-lane counts (lanes ×
        // time units, and lanes × sources), materialised once per data version and instance key; they know no
        // sources per unit, so a source filter needs the events. A bucket counts whole units.
        let lane_of = self.source_keys(conn, key)?;
        let materialised = match &lane_of {
            Some(_) => None,
            None if sources.is_some() => return Ok(None),
            None => match self.lane_counts(conn, key)? {
                Some(m) => Some(m),
                None => return Ok(None),
            },
        };
        let unit = materialised.as_ref().map_or(60_000, |m| m.unit_ms);
        if bucket_ms < unit as f64 {
            return Ok(None);
        }
        let column = if materialised.is_some() { "h.unit" } else { "h.minute" };
        let mut conds = vec![format!("{column} IS NOT NULL")];
        if materialised.is_none() {
            conds.push("h.source IN (SELECT id FROM sources WHERE ready)".to_string());
        }
        if let Some(s) = &sources {
            conds.push(format!(
                "h.source IN ({})",
                s.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            ));
        }
        if let Some(span) = range {
            conds.extend(span.begin().map(|from| format!("{column} >= {}", from.div_euclid(unit))));
            conds.extend(span.until().map(|_| format!("{column} <= {}", span.last().div_euclid(unit))));
        }
        let sql = match &materialised {
            None => minutes::sql(&minutes::Ask::PerSource {
                condition: &conds.join(" AND "),
            }),
            Some(m) => format!(
                "SELECT h.k, NULL::UINTEGER, h.unit, h.level, sum(h.n) FROM lane_units h WHERE {} AND {} GROUP BY ALL",
                m.condition(),
                conds.join(" AND ")
            ),
        };
        let mut stmt = conn.prepare(&sql).map_err(engine)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<u32>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, u8>(3)?,
                    r.get::<_, u64>(4)?,
                ))
            })
            .map_err(engine)?;
        let mut lanes: Vec<Lane> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut histogram = vec![[0u32; 6]; buckets];
        let mut firsts: HashMap<(usize, u32), i64> = HashMap::new();
        for row in rows {
            let (lane_key, source, minute, level, n) = row.map_err(engine)?;
            let Some(k) = lane_key
                .as_ref()
                .or_else(|| lane_of.as_ref().zip(source).and_then(|(l, s)| l.get(&s)))
            else {
                continue;
            };
            let i = *index.entry(k.clone()).or_insert_with_key(|k| {
                lanes.push(Lane {
                    key: k.clone(),
                    first: i64::MAX,
                    last: i64::MIN,
                    total: 0,
                    matched: 0,
                    density: vec![0; buckets],
                    markers: Vec::new(),
                    sources: Vec::new(),
                });
                lanes.len() - 1
            });
            let start = minute * unit;
            let lane = &mut lanes[i];
            lane.first = lane.first.min(start.max(from));
            lane.last = lane.last.max((start + unit - 1).min(last));
            lane.total += n as usize;
            let b = ((((start - from) as f64) / bucket_ms).floor().max(0.0) as usize).min(buckets - 1);
            if levels & (1 << level.min(5)) != 0 {
                lane.matched += n as usize;
                lane.density[b] += n as u32;
                histogram[b][(level as usize).min(5)] += n as u32;
            }
            if let Some(source) = source {
                firsts.entry((i, source)).and_modify(|m| *m = (*m).min(start)).or_insert(start);
            }
        }
        // The materialised lanes' sources: those with events in the time range (by their bounds there).
        if let Some(m) = &materialised {
            let mut overlap = Vec::new();
            if let Some(span) = range {
                overlap.extend(span.begin().map(|from| format!("tmax >= {from}")));
                overlap.extend(span.until().map(|until| format!("tmin < {until}")));
            }
            overlap.push(m.condition());
            let mut stmt = conn
                .prepare(&format!("SELECT k, source, tmin FROM lane_sources WHERE {}", overlap.join(" AND ")))
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)?)))
                .map_err(engine)?;
            for row in rows {
                let (k, source, first) = row.map_err(engine)?;
                if let Some(&i) = index.get(&k) {
                    firsts.insert((i, source), first);
                }
            }
        }
        // Without a time range a lane spans its sources' first and last timed events, which are known exactly.
        if range.is_none() {
            // Per source, or per lane and source when sources have several lanes.
            let mut bounds: HashMap<(Option<usize>, u32), (i64, i64)> = HashMap::new();
            let sql = match &materialised {
                None => "SELECT NULL::VARCHAR, id, ts_from, ts_to FROM sources WHERE ready AND ts_from IS NOT NULL AND ts_to IS NOT NULL"
                    .to_string(),
                Some(m) => format!("SELECT k, source, tmin, tmax FROM lane_sources WHERE {}", m.condition()),
            };
            let mut stmt = conn.prepare(&sql).map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (k, id, a, b) = row.map_err(engine)?;
                let lane = match k {
                    Some(k) => match index.get(&k) {
                        Some(i) => Some(*i),
                        None => continue,
                    },
                    None => None,
                };
                bounds.insert((lane, id), (a, b));
            }
            let mut exact: Vec<Option<(i64, i64)>> = vec![None; lanes.len()];
            for &(i, source) in firsts.keys() {
                let lane = materialised.as_ref().map(|_| i);
                if let Some(&(a, b)) = bounds.get(&(lane, source)) {
                    let e = exact[i].get_or_insert((a, b));
                    *e = (e.0.min(a), e.1.max(b));
                }
            }
            for (lane, e) in lanes.iter_mut().zip(exact) {
                if let Some((a, b)) = e {
                    (lane.first, lane.last) = (a.max(from), b.min(last));
                }
            }
        }
        let mut by_lane: Vec<Vec<(i64, u32)>> = vec![Vec::new(); lanes.len()];
        for ((i, source), first) in firsts {
            by_lane[i].push((first, source));
        }
        for (lane, mut f) in lanes.iter_mut().zip(by_lane) {
            f.sort_unstable();
            lane.sources = f.into_iter().take(MAX_LANE_SOURCES).map(|(_, s)| s).collect();
        }
        // Marker clusters from the (few) marked events, as the event query does.
        let mut clusters: Vec<HashMap<(usize, usize), Cluster>> = (0..lanes.len()).map(|_| HashMap::new()).collect();
        let visible = ctx.visible;
        let any = visible | lifecycle;
        if any != 0 {
            let mut filter = vec!["e.ts IS NOT NULL".to_string(), format!("(e.markers & {any}::UBIGINT) <> 0")];
            filter.extend(
                cq.structural_exprs()
                    .iter()
                    .filter_map(|e| sql::expr_sql(e, &ctx.fields, &cq.group_by)),
            );
            let content = cq
                .content_exprs()
                .iter()
                .filter_map(|e| sql::expr_sql(e, &ctx.fields, &cq.group_by))
                .collect::<Vec<_>>();
            let content = if content.is_empty() {
                "TRUE".to_string()
            } else {
                content.join(" AND ")
            };
            let bucket = format!(
                "least(greatest(CAST(trunc(CAST(e.ts - {from} AS DOUBLE) / CAST('{bucket_ms:?}' AS DOUBLE)) AS BIGINT), 0), {})",
                buckets - 1
            );
            // The materialised lanes keep their marked events (with their keys) apart.
            let (lane_key, events) = match &materialised {
                Some(m) => {
                    filter.push(m.condition_of("e"));
                    ("e.k".to_string(), "lane_marks e")
                }
                None => (key.to_string(), FROM),
            };
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT k, mask, b, n, struct_extract(f, 'ts'), struct_extract(f, 'source'), struct_extract(f, 'line'), struct_extract(f, 'id'), msg FROM (
                       SELECT k, mask, b, count(*) AS n, min(o) AS f, arg_min(message, o) AS msg FROM (
                         SELECT {lane_key} AS k, {bucket} AS b, e.message AS message,
                                struct_pack(ts := e.ts, source := e.source, line := e.line, id := e.id) AS o,
                                CASE WHEN ({content}) THEN e.markers & {visible}::UBIGINT ELSE e.markers & {lifecycle}::UBIGINT END AS mask
                         FROM {events} WHERE {})
                       WHERE mask <> 0 GROUP BY k, mask, b)",
                    filter.join(" AND ")
                ))
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, u64>(3)?,
                        (r.get::<_, i64>(4)?, r.get::<_, u32>(5)?, r.get::<_, u32>(6)?, r.get::<_, u64>(7)?),
                        r.get::<_, String>(8)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (k, mask, b, n, first, message) = row.map_err(engine)?;
                if let Some(&i) = index.get(&k) {
                    let b = (b.max(0) as usize).min(buckets - 1);
                    add_cluster(&mut clusters[i], &ctx.marker_kinds, mask, b, n as u32, first, &message);
                }
            }
        }
        let (lanes, truncated_lanes) = finish_lanes(lanes, clusters, req.lane_limit());
        Ok(Some(Timeline {
            span: shown,
            bucket_ms,
            histogram,
            lanes,
            truncated_lanes,
        }))
    }

    /// The time that the picture shows, its first time (0 without any) and the width of a bucket; `data`: the first and the last
    /// time in the data.
    fn bounds(req: &TimelineRequest, data: Option<(i64, i64)>, buckets: usize) -> (Option<TimeSpan>, i64, f64) {
        let shown = req.query.time.shown(data.map(|(first, last)| TimeSpan::holding(first, last)));
        let (from, last) = shown.map_or((0, 0), |s| (s.from(), s.last()));
        (shown, from, (last - from).max(1) as f64 / buckets as f64)
    }

    #[allow(clippy::too_many_arguments)]
    fn timeline_sql(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        f: &SqlFilter,
        key: &str,
        req: &TimelineRequest,
        buckets: usize,
        lifecycle: u64,
    ) -> StoreResult<Timeline> {
        // No window functions and no wide columns: one pass for the bounds, one GROUP BY for lanes, density and
        // histogram, one for each lane's sources (bounds and first events), and one over the (few) marked events
        // for the clusters. Lanes × buckets and lanes × sources are grouped apart: their product (thousands of
        // sources × hundreds of buckets) exceeded the memory limit at 10M events.
        let filter = format!("e.ts IS NOT NULL AND {}", f.structural_sql());
        let (min, max) = conn
            .query_row(&format!("SELECT min(e.ts), max(e.ts) FROM {FROM} WHERE {filter}"), [], |r| {
                Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .map_err(engine)?;
        let (shown, from, bucket_ms) = Self::bounds(req, min.zip(max), buckets);
        let bucket = format!(
            "least(greatest(CAST(trunc(CAST(e.ts - {from} AS DOUBLE) / CAST('{bucket_ms:?}' AS DOUBLE)) AS BIGINT), 0), {})",
            buckets - 1
        );
        let content = f.content_sql();
        let mut lanes: Vec<Lane> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut histogram = vec![[0u32; 6]; buckets];
        let mut lane_of = |k: String, lanes: &mut Vec<Lane>| -> usize {
            *index.entry(k).or_insert_with_key(|k| {
                lanes.push(Lane {
                    key: k.clone(),
                    first: i64::MAX,
                    last: i64::MIN,
                    total: 0,
                    matched: 0,
                    density: vec![0; buckets],
                    markers: Vec::new(),
                    sources: Vec::new(),
                });
                lanes.len() - 1
            })
        };
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {key} AS k, {bucket} AS b, e.level AS level, ({content}) AS m, count(*) AS n FROM {FROM} WHERE {filter} GROUP BY ALL"
            ))
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, u8>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, u64>(4)?,
                ))
            })
            .map_err(engine)?;
        for row in rows {
            let (k, b, level, m, n) = row.map_err(engine)?;
            let i = lane_of(k, &mut lanes);
            let lane = &mut lanes[i];
            let b = (b.max(0) as usize).min(buckets - 1);
            lane.total += n as usize;
            if m {
                lane.matched += n as usize;
                lane.density[b] += n as u32;
                histogram[b][(level as usize).min(5)] += n as u32;
            }
        }
        // The first event of each (lane, source), to order the lane's sources.
        let mut firsts: HashMap<(usize, u32), OrderKey> = HashMap::new();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT k, source, tmin, tmax, struct_extract(f, 'ts'), struct_extract(f, 'line'), struct_extract(f, 'id') FROM (
                   SELECT {key} AS k, e.source AS source, min(e.ts) AS tmin, max(e.ts) AS tmax,
                          min(struct_pack(ts := e.ts, line := e.line, id := e.id)) AS f
                   FROM {FROM} WHERE {filter} GROUP BY ALL)"
            ))
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    (r.get::<_, i64>(4)?, r.get::<_, u32>(5)?, r.get::<_, u64>(6)?),
                ))
            })
            .map_err(engine)?;
        for row in rows {
            let (k, source, tmin, tmax, (fts, fline, fid)) = row.map_err(engine)?;
            let i = lane_of(k, &mut lanes);
            let lane = &mut lanes[i];
            lane.first = lane.first.min(tmin);
            lane.last = lane.last.max(tmax);
            let key = (fts, source, fline, fid);
            firsts.entry((i, source)).and_modify(|k| *k = (*k).min(key)).or_insert(key);
        }
        let mut by_lane: Vec<Vec<(OrderKey, u32)>> = vec![Vec::new(); lanes.len()];
        for ((i, source), k) in firsts {
            by_lane[i].push((k, source));
        }
        for (lane, mut f) in lanes.iter_mut().zip(by_lane) {
            f.sort_unstable();
            lane.sources = f.into_iter().take(MAX_LANE_SOURCES).map(|(_, s)| s).collect();
        }
        let mut clusters: Vec<HashMap<(usize, usize), Cluster>> = (0..lanes.len()).map(|_| HashMap::new()).collect();
        let visible = ctx.visible;
        let any = visible | lifecycle;
        if any != 0 {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT k, mask, b, n, struct_extract(f, 'ts'), struct_extract(f, 'source'), struct_extract(f, 'line'), struct_extract(f, 'id'), msg FROM (
                       SELECT k, mask, b, count(*) AS n, min(o) AS f, arg_min(message, o) AS msg FROM (
                         SELECT {key} AS k, {bucket} AS b, e.message AS message,
                                struct_pack(ts := e.ts, source := e.source, line := e.line, id := e.id) AS o,
                                CASE WHEN ({content}) THEN e.markers & {visible}::UBIGINT ELSE e.markers & {lifecycle}::UBIGINT END AS mask
                         FROM {FROM} WHERE {filter} AND (e.markers & {any}::UBIGINT) <> 0)
                       WHERE mask <> 0 GROUP BY k, mask, b)"
                ))
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, u64>(3)?,
                        (r.get::<_, i64>(4)?, r.get::<_, u32>(5)?, r.get::<_, u32>(6)?, r.get::<_, u64>(7)?),
                        r.get::<_, String>(8)?,
                    ))
                })
                .map_err(engine)?;
            for row in rows {
                let (k, mask, b, n, first, message) = row.map_err(engine)?;
                if let Some(&i) = index.get(&k) {
                    let b = (b.max(0) as usize).min(buckets - 1);
                    add_cluster(&mut clusters[i], &ctx.marker_kinds, mask, b, n as u32, first, &message);
                }
            }
        }
        let (lanes, truncated_lanes) = finish_lanes(lanes, clusters, req.lane_limit());
        Ok(Timeline {
            span: shown,
            bucket_ms,
            histogram,
            lanes,
            truncated_lanes,
        })
    }

    /// The timeline by scanning the structurally prefiltered events (field filters, instance selection,
    /// regex text, query language), as the in-memory store computes it.
    #[allow(clippy::too_many_arguments)]
    fn timeline_scan(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        f: &SqlFilter,
        cq: &CompiledQuery,
        req: &TimelineRequest,
        buckets: usize,
        lifecycle: u64,
    ) -> StoreResult<Timeline> {
        let mut keys: Vec<String> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut cands: Vec<Candidate> = Vec::new();
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE e.ts IS NOT NULL AND {} {}",
            rows_sql(&self.schema),
            f.structural_sql(),
            order_by(false)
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
                if !cq.structural_row(&row, Some(&key)) {
                    continue;
                }
                let lane = *index.entry(key).or_insert_with_key(|k| {
                    keys.push(k.clone());
                    keys.len() - 1
                });
                let matched = cq.content_row(&row);
                let mask = if matched {
                    r.markers() & ctx.visible
                } else {
                    r.markers() & lifecycle
                };
                cands.push(Candidate {
                    ts: r.ts().unwrap_or_default(),
                    lane,
                    level: row.level().index(),
                    matched,
                    mask,
                    source: r.source().0,
                    line: r.line(),
                    id: r.id().0,
                    message: (mask != 0).then(|| r.message().to_string()),
                });
            }
            ControlFlow::Continue(())
        })?;
        let (shown, from, bucket_ms) = Self::bounds(
            req,
            TimeSpan::of_times(cands.iter().map(|c| c.ts)).map(|s| (s.from(), s.last())),
            buckets,
        );
        let bucket_of = |ts: i64| (((ts - from) as f64 / bucket_ms) as usize).min(buckets - 1);
        let mut histogram = vec![[0u32; 6]; buckets];
        let mut lanes: Vec<Lane> = keys
            .into_iter()
            .map(|key| Lane {
                key,
                first: i64::MAX,
                last: i64::MIN,
                total: 0,
                matched: 0,
                density: vec![0; buckets],
                markers: Vec::new(),
                sources: Vec::new(),
            })
            .collect();
        let mut clusters: Vec<HashMap<(usize, usize), Cluster>> = (0..lanes.len()).map(|_| HashMap::new()).collect();
        for c in &cands {
            let lane = &mut lanes[c.lane];
            lane.first = lane.first.min(c.ts);
            lane.last = lane.last.max(c.ts);
            lane.total += 1;
            if lane.sources.len() < MAX_LANE_SOURCES && !lane.sources.contains(&c.source) {
                lane.sources.push(c.source);
            }
            let b = bucket_of(c.ts);
            if c.matched {
                lane.matched += 1;
                lane.density[b] += 1;
                histogram[b][c.level] += 1;
            }
            if c.mask != 0 {
                add_cluster(
                    &mut clusters[c.lane],
                    &ctx.marker_kinds,
                    c.mask,
                    b,
                    1,
                    (c.ts, c.source, c.line, c.id),
                    c.message.as_deref().unwrap_or(""),
                );
            }
        }
        let (lanes, truncated_lanes) = finish_lanes(lanes, clusters, req.lane_limit());
        Ok(Timeline {
            span: shown,
            bucket_ms,
            histogram,
            lanes,
            truncated_lanes,
        })
    }
}
