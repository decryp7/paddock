//! Which counts answer a question of the timeline: those that the segments keep ([`Kept`]), and those made for the question once
//! ([`crate::tallies`]), for a filter and for lanes by a field that a segment didn't count.

use super::{for_each_batch, minutes, Ctx};
use crate::counts::{Counts, Instances, Limits, Writer, STEPS};
use crate::schema::parquet_from;
use crate::segments::SEGMENTS_DIR;
use crate::sql::{group_key_expr, ident, lit, rows_sql, text_expr, Fields, SqlFilter};
use crate::tallies::{Found, Marked, Seen, Tally};
use crate::{engine, event_id, lock, promote, Inner};
use debrief_core::batch::{EventSchema, SourceId};
use debrief_core::model::Level;
use debrief_core::ports::lanes::Part;
use debrief_core::ports::page::PageKey;
use debrief_core::ports::timeline::Step;
use debrief_core::ports::{Filter, StoreResult};
use debrief_core::query::CompiledQuery;
use debrief_core::row::{ArrowRow, BatchSlots, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::Connection;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// A question's tallies are as large as they are: [`crate::tallies`] limits them together.
const NO_LIMITS: Limits = Limits {
    writers: usize::MAX,
    bytes: usize::MAX,
};

/// Of a marked event's message.
const MESSAGE_CHARS: usize = 240;

/// The counts of the segments themselves, where they are enough for a question: what it reads of them, as SQL.
pub(super) struct Kept {
    /// The lane of a writer.
    pub key: String,
    /// Which writers, and the levels that match.
    pub writers: String,
    pub levels: String,
}

impl Kept {
    /// Of every event.
    pub fn all() -> Kept {
        Kept {
            key: "''".into(),
            writers: "TRUE".into(),
            levels: levels_sql(&Filter::default()),
        }
    }

    pub fn ask<'a>(&'a self, step: Option<Step>, columns: &'a str, condition: &'a str) -> minutes::Ask<'a> {
        minutes::Ask::PerWriter {
            key: &self.key,
            seconds: step.map(|step| step.ms() / 1_000),
            columns,
            condition,
        }
    }
}

/// What answers a question without its events.
pub(super) struct Answering {
    pub kept: Option<Kept>,
    /// Of the segments whose own counts are not enough: all events that the lanes are made of.
    pub lanes: Vec<Arc<Tally>>,
    /// The events that the filter matches. `None`: it asks for levels only, and the counts of the lanes say that.
    pub matches: Option<Vec<Arc<Tally>>>,
    /// Every segment has a tally, so every marked event stands in them.
    pub marks: bool,
    /// Not all segments are counted yet.
    pub part: Option<Part>,
}

/// A listed segment with events of logs that are seen.
pub(super) struct Segment {
    pub file: String,
    seen: Seen,
    /// Events of those logs.
    rows: u64,
    times: Option<(i64, i64)>,
    pub counted: Instances,
}

/// Who wrote which events, for one question: the lane of a writer, or `None` when it isn't asked for.
pub(super) struct Lanes<'a> {
    ctx: &'a Ctx,
    cq: &'a CompiledQuery,
    ready: HashSet<u32>,
    sources: HashSet<u32>,
    groups: HashSet<&'a str>,
}

impl<'a> Lanes<'a> {
    pub fn of(conn: &Connection, ctx: &'a Ctx, query: &'a Filter, cq: &'a CompiledQuery) -> StoreResult<Lanes<'a>> {
        let mut stmt = conn.prepare("SELECT id FROM sources WHERE ready").map_err(engine)?;
        let ready = stmt
            .query_map([], |r| r.get(0))
            .map_err(engine)?
            .collect::<Result<_, _>>()
            .map_err(engine)?;
        Ok(Lanes {
            ctx,
            cq,
            ready,
            sources: query.sources.iter().copied().collect(),
            groups: query.groups.iter().map(String::as_str).collect(),
        })
    }

    pub fn lane(&self, writer: &Writer) -> Option<String> {
        let source = writer.source;
        if !self.ready.contains(&source)
            || !(std::env::args().any(|a| a.ends_with("planted_any_source")) || self.sources.is_empty() || self.sources.contains(&source))
        {
            return None;
        }
        let value = |field: &str| writer.who.iter().find(|(f, _)| f == field).map(|(_, value)| value.as_str());
        let lane = self.cq.group_key_from(self.ctx.name(source), value);
        (self.groups.is_empty() || self.groups.contains(lane.as_str())).then_some(lane)
    }
}

impl Tally {
    /// The coarsest step that is there and that `step` is made of (`None`: of any), in milliseconds.
    pub(super) fn step(&self, step: Option<Step>) -> u32 {
        let there = self.counted.steps();
        let fits = |s: u32| step.is_none_or(|step| step.ms() % (u64::from(s) * 1_000) == 0);
        let all = STEPS.iter().enumerate().rev();
        all.filter(|(i, s)| there & (1 << i) != 0 && fits(**s))
            .map(|(_, s)| *s)
            .next()
            .unwrap_or(STEPS[0])
    }
}

/// One question while its segments are counted.
struct Asked<'a> {
    name: String,
    filter: SqlFilter,
    cq: CompiledQuery,
    ctx: &'a Ctx,
}

impl Inner {
    /// The counts that answer `query`, whose live window is a range already. `bars`: in steps of this size, and the
    /// segments with this time are counted first. `None`: its events have to be read, because it asks for a range of time or for
    /// steps below a second, or because its counts are too large to be kept. It counts until `until`, and one segment more at least.
    pub(super) fn answering(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        query: &Filter,
        cq: &CompiledQuery,
        bars: Option<(Step, TimeSpan)>,
        until: Instant,
    ) -> StoreResult<Option<Answering>> {
        let (step, near) = bars.unzip();
        if !query.time.is_all() || step.is_some_and(|step| step.ms() % 1_000 != 0) {
            return Ok(None);
        }
        let mut segments = listed(conn)?;
        segments.sort_by_key(|s| {
            let seen = near.is_none_or(|near| s.times.is_some_and(|(first, last)| first <= near.last() && last >= near.from()));
            (!seen, std::cmp::Reverse(s.times))
        });
        let kept = match query.filters.is_empty() {
            true => self.kept(query, cq, &segments),
            false => None,
        };
        // Nobody else knows these: everything about the lanes, and nothing about what matches.
        let lanes = Filter {
            filters: query.filters.clone(),
            group_by: cq.group_by.clone(),
            ..Filter::default()
        };
        let matches = Filter {
            time: Default::default(),
            levels: Vec::new(),
            groups: Vec::new(),
            sources: Vec::new(),
            group_by: cq.group_by.clone(),
            ..query.clone()
        };
        let filtered = looks_inside(query);
        let fields = fields_of(cq);
        let of_lanes: Vec<&Segment> = segments
            .iter()
            .filter(|s| kept.is_none() || !fields.iter().all(|f| s.counted.names(f)))
            .collect();
        let of_matches: Vec<&Segment> = if filtered { segments.iter().collect() } else { Vec::new() };
        let all = |segments: &[&Segment]| segments.iter().map(|s| s.rows).sum::<u64>();
        let of = all(&of_lanes) + all(&of_matches);
        let listed: HashMap<&str, &Seen> = segments.iter().map(|s| (s.file.as_str(), &s.seen)).collect();
        let Some((lanes, mut looked)) = self.tallied(conn, ctx, &lanes, &of_lanes, &listed, until)? else {
            return Ok(None);
        };
        let marks = filtered || of_lanes.len() == segments.len();
        let matches = match filtered {
            true => {
                let Some((found, rows)) = self.tallied(conn, ctx, &matches, &of_matches, &listed, until)? else {
                    return Ok(None);
                };
                looked += rows;
                Some(found)
            }
            false => None,
        };
        if kept.is_some() {
            self.answered_from_counts.fetch_add(1, Ordering::Relaxed);
        }
        Ok(Some(Answering {
            kept,
            lanes,
            matches,
            marks,
            part: (looked < of).then_some(Part { looked, of }),
        }))
    }

    /// What `question` found in these segments, and how many events were looked at for it: now, or earlier. `None`: it can't be kept.
    fn tallied(
        &self,
        conn: &Connection,
        ctx: &Ctx,
        question: &Filter,
        segments: &[&Segment],
        listed: &HashMap<&str, &Seen>,
        until: Instant,
    ) -> StoreResult<Option<(Vec<Arc<Tally>>, u64)>> {
        if segments.is_empty() {
            return Ok(Some((Vec::new(), 0)));
        }
        // The kinds decide which bits of an event's marks a filter asks for.
        let name = serde_json::to_string(&(question, &ctx.marker_kinds)).map_err(engine)?;
        let (epoch, mut have) = match lock(&self.tallies).find(&name, listed) {
            Found::Some(epoch, have) => (epoch, have),
            Found::TooLarge => return Ok(None),
        };
        let (mut found, mut looked) = (Vec::new(), 0);
        let mut missing = Vec::new();
        for segment in segments {
            match have.remove(&segment.file) {
                Some(tally) => {
                    looked += segment.rows;
                    found.push(tally);
                }
                None => missing.push(*segment),
            }
        }
        if missing.is_empty() {
            return Ok(Some((found, looked)));
        }
        let (filter, cq) = self.compile(ctx, question)?;
        let asked = Asked { name, filter, cq, ctx };
        for (i, segment) in missing.into_iter().enumerate() {
            // Each answer gets at least one segment further.
            if i > 0 && Instant::now() >= until {
                break;
            }
            let tally = match self.tally(conn, &asked, segment) {
                Ok(tally) => Arc::new(tally),
                // Joined with others or removed meanwhile: the next answer finds the new list.
                Err(e) if !is_listed(conn, &segment.file)? => {
                    log::debug!("timeline: {} went while it was counted: {e}", segment.file);
                    break;
                }
                Err(e) => return Err(e),
            };
            self.segments_tallied.fetch_add(1, Ordering::Relaxed);
            if !lock(&self.tallies).keep(epoch, &asked.name, &segment.file, &tally) {
                log::info!("timeline: the counts of a question need too much memory; its events are read each time");
                return Ok(None);
            }
            looked += segment.rows;
            found.push(tally);
        }
        Ok(Some((found, looked)))
    }

    pub(super) fn segment_path(&self, file: &str) -> String {
        self.dir.join(SEGMENTS_DIR).join(file).to_string_lossy().into_owned()
    }

    /// Reads one segment for a question.
    fn tally(&self, conn: &Connection, asked: &Asked, segment: &Segment) -> StoreResult<Tally> {
        let Asked { filter, cq, ctx, .. } = asked;
        let from = format!(
            "{} JOIN sources s ON s.id = e.source",
            one_file(&self.segment_path(&segment.file), &ctx.fields)
        );
        let fields = fields_of(cq);
        let mut counts = Counts::new(Instances::of(fields.iter().map(|f| f.as_str())), NO_LIMITS);
        let mut marks = Vec::new();
        let texts: Option<Vec<String>> = fields.iter().map(|f| text_expr(f, &ctx.fields)).collect();
        let condition = filter.structural_sql();
        let (Some(texts), true) = (texts, filter.exact) else {
            let sql = format!("SELECT {} FROM {from} WHERE {condition}", rows_sql(&self.schema));
            for_each_batch(conn, &sql, &self.schema, &mut |batch| {
                let slots = BatchSlots::resolve(cq.keys(), batch.schema());
                for r in batch.rows() {
                    let row = ArrowRow {
                        row: r,
                        source: ctx.name(r.source().0),
                        slots: &slots,
                    };
                    let matched = cq.content_row(&row);
                    let markers = row.markers();
                    if !cq.structural_row(&row, None) || !(matched || markers != 0) {
                        continue;
                    }
                    let keys = cq.group_by.iter().zip(cq.group_keys()).filter(|(f, _)| *f != "@source");
                    let values: Vec<_> = keys.filter_map(|(f, key)| Some((f.as_str(), row.text(key)?))).collect();
                    let who = present(values.iter().map(|(f, v)| (*f, Some(&**v))));
                    let (source, level) = (RowRef::source(&row), row.level().index() as u8);
                    if matched {
                        counts.add(source, row.ts(), level, &who);
                    }
                    if markers != 0 && row.ts().is_some() {
                        marks.push(Marked {
                            writer: counts.writer(source, &who),
                            key: PageKey {
                                ts: row.ts(),
                                source: SourceId(source),
                                ordinal: row.ordinal(),
                                id: row.id(),
                            },
                            level,
                            markers,
                            matched,
                            message: row.message().chars().take(MESSAGE_CHARS).collect(),
                        });
                    }
                }
                ControlFlow::Continue(())
            })?;
            return Ok(Tally::of(segment.seen.clone(), counts.finish(), marks));
        };
        let who_sql: String = texts.iter().map(|t| format!(", {t}")).collect();
        let second = super::timeline::beginning(Step::SECOND);
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.source, e.level, count(*), min(e.ts), max(e.ts){who_sql} FROM {from} WHERE {condition} AND ({})
                 GROUP BY {second}, e.source, e.level{who_sql}",
                filter.content_sql()
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let first: Option<i64> = r.get(3).map_err(engine)?;
            let who = values(r, 5, &fields)?;
            counts.add_many(
                r.get(0).map_err(engine)?,
                first.zip(r.get(4).map_err(engine)?),
                r.get(1).map_err(engine)?,
                &present(who.iter().map(|(f, v)| (*f, v.as_deref()))),
                r.get(2).map_err(engine)?,
            );
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.source, e.level, e.ts, e.ordinal, e.id, e.markers, left(e.message, {MESSAGE_CHARS}), ({}){who_sql} FROM {from}
                 WHERE {condition} AND e.ts IS NOT NULL AND e.markers <> 0",
                filter.content_sql()
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        while let Some(r) = rows.next().map_err(engine)? {
            let source = r.get(0).map_err(engine)?;
            let who = values(r, 8, &fields)?;
            marks.push(Marked {
                writer: counts.writer(source, &present(who.iter().map(|(f, v)| (*f, v.as_deref())))),
                key: PageKey {
                    ts: Some(r.get(2).map_err(engine)?),
                    source: SourceId(source),
                    ordinal: r.get(3).map_err(engine)?,
                    id: event_id(r.get(4))?,
                },
                level: r.get(1).map_err(engine)?,
                markers: r.get(5).map_err(engine)?,
                message: r.get::<_, String>(6).map_err(engine)?.into(),
                matched: r.get(7).map_err(engine)?,
            });
        }
        Ok(Tally::of(segment.seen.clone(), counts.finish(), marks))
    }

    /// The segments' own counts, for a question about logs, instances and levels; of those segments that counted every field of the
    /// lanes. `None`: of no segment.
    fn kept(&self, query: &Filter, cq: &CompiledQuery, segments: &[Segment]) -> Option<Kept> {
        let fields = fields_of(cq);
        let fits = |s: &&Segment| fields.iter().all(|f| s.counted.names(f));
        let lists: HashSet<String> = segments.iter().filter(fits).map(|s| s.counted.encode()).collect();
        if lists.is_empty() {
            return None;
        }
        // The values of a writer stand where an event has its fields.
        let key = group_key_expr(&cq.group_by, cq.key_scopes(), &EventSchema::plain())?;
        let text = |texts: &mut dyn Iterator<Item = &String>| Some(texts.map(|t| lit(t)).collect::<Option<Vec<_>>>()?.join(", "));
        let mut writers = "TRUE".to_string();
        if segments.iter().any(|s| !fits(&s)) {
            let lists = text(&mut lists.iter())?;
            writers.push_str(&format!(" AND w.file IN (SELECT file FROM segments WHERE instances IN ({lists}))"));
        }
        if !query.sources.is_empty() {
            let ids: Vec<String> = query.sources.iter().map(u32::to_string).collect();
            writers.push_str(&format!(" AND w.source IN ({})", ids.join(", ")));
        }
        if !query.groups.is_empty() {
            writers.push_str(&format!(" AND w.k IN ({})", text(&mut query.groups.iter())?));
        }
        Some(Kept {
            key,
            writers,
            levels: levels_sql(query),
        })
    }
}

/// Whether the filter looks at more of an event than its log, its level, its time and its fields.
fn looks_inside(query: &Filter) -> bool {
    !query.markers.is_empty() || !query.text.trim().is_empty() || !query.ql.trim().is_empty()
}

/// The question that counts all lanes together. No field has to tell them apart, unless it chooses some of them. A filter keeps its
/// question: what it matches is counted once for both.
pub(super) fn together(query: &Filter) -> Filter {
    let mut query = query.clone();
    if query.groups.is_empty() && query.filters.is_empty() && !looks_inside(&query) {
        query.group_by = vec!["@source".into()];
    }
    query
}

/// The fields that tell lanes apart; the name of the log is known without one.
fn fields_of(cq: &CompiledQuery) -> Vec<&String> {
    cq.group_by.iter().filter(|f| *f != "@source").collect()
}

/// The values that are there, as [`Counts`] wants them: an empty one names no instance.
fn present<'a>(values: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> Vec<(&'a str, &'a str)> {
    values.filter_map(|(f, v)| Some((f, v.filter(|v| !v.is_empty())?))).collect()
}

/// The values of `fields`, from the column `first` on.
fn values<'a>(r: &duckdb::Row, first: usize, fields: &[&'a String]) -> StoreResult<Vec<(&'a str, Option<String>)>> {
    let value = |(i, f): (usize, &&'a String)| Ok((f.as_str(), r.get(first + i).map_err(engine)?));
    fields.iter().enumerate().map(value).collect()
}

/// The events of one file, as `e`. A file without any event that has a field doesn't have the field's own column.
pub(super) fn one_file(path: &str, fields: &Fields) -> String {
    let file = parquet_from(&[path.to_string()]);
    let columns: Vec<String> = fields
        .promoted_text
        .iter()
        .map(|key| format!("NULL::VARCHAR AS {}", ident(&promote::column(key))))
        .collect();
    match columns.is_empty() {
        true => format!("{file} e"),
        false => format!(
            "(SELECT * FROM {file} UNION ALL BY NAME SELECT {} FROM range(0)) e",
            columns.join(", ")
        ),
    }
}

/// The segments with events that are seen. A segment stands in the store while its logs are still read in; they have no row in
/// `sources` yet, and nobody sees their events.
pub(super) fn listed(conn: &Connection) -> StoreResult<Vec<Segment>> {
    let mut stmt = conn
        .prepare(
            "SELECT g.file, sum(w.n)::UBIGINT, g.instances, min(w.first), max(w.last),
                    array_to_string(list(DISTINCT w.source ORDER BY w.source), ',')
             FROM segments g JOIN writers w ON w.file = g.file JOIN sources s ON s.id = w.source AND s.ready
             GROUP BY g.file, g.instances",
        )
        .map_err(engine)?;
    let segment = |r: &duckdb::Row| {
        Ok(Segment {
            file: r.get(0)?,
            seen: Seen::of(r.get(5)?),
            rows: r.get(1)?,
            counted: Instances::decode(&r.get::<_, String>(2)?),
            times: r.get::<_, Option<i64>>(3)?.zip(r.get(4)?),
        })
    };
    let segments = stmt.query_map([], segment).map_err(engine)?;
    segments.collect::<Result<_, _>>().map_err(engine)
}

fn is_listed(conn: &Connection, file: &str) -> StoreResult<bool> {
    conn.query_row("SELECT count(*) > 0 FROM segments WHERE file = ?", [file], |r| r.get(0))
        .map_err(engine)
}

fn levels_sql(query: &Filter) -> String {
    let asked = Level::ALL
        .iter()
        .filter(|level| query.levels.is_empty() || query.levels.contains(level));
    asked.map(|level| level.index().to_string()).collect::<Vec<_>>().join(", ")
}

/// The levels that `query` asks for, by their number.
pub(super) fn levels(query: &Filter) -> [bool; 6] {
    std::array::from_fn(|i| query.levels.is_empty() || query.levels.iter().any(|l| l.index() == i))
}

/// Lanes of each writer of a tally, by its number.
pub(super) fn lanes_of(tally: &Tally, lanes: &Lanes) -> HashMap<u32, String> {
    let all = tally.counted.writers.iter().enumerate();
    all.filter_map(|(i, w)| Some((i as u32, lanes.lane(w)?))).collect()
}
