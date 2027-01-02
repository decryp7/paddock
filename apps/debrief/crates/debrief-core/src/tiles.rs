//! Dashboard tiles over the store ports: each tile reuses an existing store query (charts, the query language,
//! facets, anomalies) or the host's annotations. The store evaluates; this composes (pure apart from the store
//! calls), so any store adapter (the store worker, the store in process) gives the same tiles.

use crate::api::{ChartRequest, FacetRequest, QueryRequest};
use crate::chart::ChartDef;
use crate::dashboard::{TileCfg, TileData, TileKind, TileRequest, MAX_TABLE_ROWS, SPARKLINE_POINTS};
use crate::limits::{shorter, FieldPath, TILE_ITEMS, TILE_ROWS};
use crate::model::value_number;
use crate::plugin::annotate::{AnnotationDto, AnnotationsRequest};
use crate::ports::{Analysis, Bounded, EventsRequest, Query as QueryPort, StoreError, StoreResult};
use crate::ql::QlResult;
use crate::query::{Query, Times};
use crate::time_span::TimeSpan;
use anyhow::Result;
use serde_json::Value;

/// What a tile needs from the store.
pub trait TileStore: QueryPort + Analysis {}
impl<T: QueryPort + Analysis + ?Sized> TileStore for T {}

/// Evaluates one tile over the dashboard's base query. `annotations` answers annotation tiles (the host's
/// plugin annotators).
pub fn evaluate<S: TileStore + ?Sized>(
    store: &S,
    annotations: &dyn Fn(&AnnotationsRequest) -> Bounded<Vec<AnnotationDto>>,
    req: &TileRequest,
) -> StoreResult<TileData> {
    let tile = &req.tile;
    tile.validate(crate::dashboard::MAX_COLUMNS)
        .map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
    let newest = || store.summary().map(|s| s.to);
    let base = resolve_window(
        tile_query(tile, &req.query).map_err(|e| StoreError::Invalid(format!("{e:#}")))?,
        newest,
    )?;
    match tile.kind {
        TileKind::Chart => chart_tile(store, tile, base),
        TileKind::Stat => stat_tile(store, tile, base),
        TileKind::Table => table_tile(store, tile, base),
        TileKind::Top => Ok(TileData::Top {
            facet: store.facet(&FacetRequest {
                query: with_ql(base, tile.query.as_deref()),
                field: tile.field.clone().unwrap_or_default(),
                limit: tile.limit_or(10, 100),
                search: String::new(),
            })?,
        }),
        TileKind::Alerts => {
            let found = store.anomalies(&QueryRequest {
                query: with_ql(base, tile.query.as_deref()),
            })?;
            Ok(TileData::Alerts {
                items: items(tile, found.result),
            })
        }
        TileKind::Annotations => {
            let found = annotations(&AnnotationsRequest {
                time: base.time.span(),
                instance: None,
            });
            Ok(TileData::Annotations { items: items(tile, found) })
        }
    }
}

/// As many as the tile asks for.
fn items<T>(tile: &TileCfg, found: Bounded<Vec<T>>) -> Bounded<Vec<T>> {
    shorter(
        found,
        tile.limit_or(20, TILE_ITEMS.limit() as usize),
        &TILE_ITEMS,
        FieldPath::lit("items"),
    )
}

/// A live window ("the last 15 minutes") as a time range ending at the newest event, or now when no event has a time.
pub fn resolve_window(mut q: Query, newest: impl FnOnce() -> StoreResult<Option<i64>>) -> StoreResult<Query> {
    if let Times::Live { last_ms } = q.time {
        let to = newest()?.unwrap_or_else(crate::query::wall_ms);
        q.during(TimeSpan::holding(to.saturating_sub(last_ms.max(0)), to));
    }
    Ok(q)
}

/// The time a sparkline covers, cut into [`SPARKLINE_POINTS`] pieces side by side; the last one takes what is left over. Fewer when
/// it has less milliseconds than that.
pub(crate) fn sparkline_pieces(span: TimeSpan) -> Vec<TimeSpan> {
    let (from, last) = (span.from(), span.last());
    let step = (last.saturating_sub(from) / SPARKLINE_POINTS as i64).max(1);
    (0..SPARKLINE_POINTS as i64)
        .map(|i| from.saturating_add(i.saturating_mul(step)))
        .take_while(|start| *start <= last)
        .enumerate()
        .map(|(i, start)| {
            let end = if i + 1 == SPARKLINE_POINTS {
                last
            } else {
                last.min(start.saturating_add(step - 1))
            };
            TimeSpan::holding(start, end)
        })
        .collect()
}

fn ql<S: TileStore + ?Sized>(store: &S, query: Query) -> StoreResult<QlResult> {
    store.run_query(&QueryRequest { query })
}

fn chart_tile<S: TileStore + ?Sized>(store: &S, tile: &TileCfg, base: Query) -> StoreResult<TileData> {
    let (chart_id, def) = match &tile.chart {
        Some(id) => (Some(id.clone()), None),
        None => (
            None,
            Some(ChartDef {
                id: tile.id.clone(),
                title: if tile.title.is_empty() {
                    tile.id.clone()
                } else {
                    tile.title.clone()
                },
                y: tile.value.clone().unwrap_or_default(),
                bucket: "auto".into(),
                split_by: tile.by.clone(),
                kind: tile.style.clone().unwrap_or_else(|| "line".into()),
                unit: tile.unit.clone().unwrap_or_default(),
            }),
        ),
    };
    let data = store.chart(&ChartRequest {
        query: with_ql(base, tile.query.as_deref()),
        chart_id,
        def,
        buckets: 120,
    })?;
    Ok(TileData::Chart { data })
}

fn stat_tile<S: TileStore + ?Sized>(store: &S, tile: &TileCfg, base: Query) -> StoreResult<TileData> {
    let program = tile.query.clone().unwrap_or_default();
    let (label, value) = first_value(ql(store, with_ql(base.clone(), Some(&program)))?);
    let whole = match base.time {
        Times::During(span) if span.closed() => Some(span),
        open => open.shown(
            store
                .summary()?
                .span()
                .map_err(|e| StoreError::Engine(format!("the store's own times: {e}")))?,
        ),
    };
    let mut sparkline = Vec::with_capacity(SPARKLINE_POINTS);
    for piece in whole.map(sparkline_pieces).unwrap_or_default() {
        let mut bucket = base.clone();
        bucket.during(piece);
        let (_, v) = first_value(ql(store, with_ql(bucket, Some(&program)))?);
        sparkline.push((piece.from(), v.as_ref().and_then(value_number)));
    }
    Ok(TileData::Stat {
        value: value.as_ref().and_then(value_number),
        text: value.as_ref().map(|v| crate::model::value_text(v).into_owned()).unwrap_or_default(),
        label,
        unit: tile.unit.clone(),
        sparkline,
    })
}

fn table_tile<S: TileStore + ?Sized>(store: &S, tile: &TileCfg, base: Query) -> StoreResult<TileData> {
    let limit = tile.limit_or(MAX_TABLE_ROWS, MAX_TABLE_ROWS);
    match ql(store, with_ql(base, tile.query.as_deref()))? {
        QlResult::Table { columns, rows } => Ok(TileData::Table {
            columns,
            rows: shorter(Bounded::complete(rows), limit, &TILE_ROWS, FieldPath::lit("rows")),
        }),
        QlResult::Events { ids, .. } => {
            let events = store.events(&EventsRequest {
                ids: ids.iter().take(limit).copied().collect(),
                group_by: Vec::new(),
            })?;
            let rows = events
                .rows
                .into_iter()
                .map(|e| {
                    vec![
                        e.ts.map(Value::from).unwrap_or(Value::Null),
                        Value::from(e.level.as_str()),
                        Value::from(e.message),
                    ]
                })
                .collect();
            Ok(TileData::Table {
                columns: vec!["@t".into(), "@level".into(), "@message".into()],
                rows: Bounded::counted(rows, ids.len() as u64, &TILE_ROWS, FieldPath::lit("rows")),
            })
        }
    }
}

/// The tile's base query: the dashboard's, or its own sliding window.
pub(crate) fn tile_query(tile: &TileCfg, base: &Query) -> Result<Query> {
    let mut q = base.clone();
    if let Some(ms) = tile.window_ms()? {
        q.time = Times::Live { last_ms: ms };
    }
    Ok(q)
}

/// `base` with the tile's query-language text added to its own: the base program, then the tile's filter as a
/// `where` stage, then its stages.
pub(crate) fn with_ql(mut base: Query, ql: Option<&str>) -> Query {
    let tile = ql.map(str::trim).unwrap_or("");
    if base.ql.trim().is_empty() || tile.is_empty() {
        if base.ql.trim().is_empty() {
            base.ql = tile.to_string();
        }
        return base;
    }
    let (filter, stages) = split_stages(tile);
    let mut text = base.ql.trim().to_string();
    if !filter.is_empty() {
        text = format!("{text} | where {filter}");
    }
    if !stages.is_empty() {
        text = format!("{text} | {stages}");
    }
    base.ql = text;
    base
}

/// Splits a query-language text at its first `|` outside quotes.
fn split_stages(text: &str) -> (&str, &str) {
    let mut quote: Option<char> = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '|') => return (text[..i].trim(), text[i + 1..].trim()),
            (None, _) => {}
        }
    }
    (text.trim(), "")
}

/// The first value of a result: the last column of the first row, or the number of events.
pub(crate) fn first_value(result: QlResult) -> (String, Option<Value>) {
    match result {
        QlResult::Table { columns, rows } => {
            let label = columns.last().cloned().unwrap_or_default();
            (label, rows.into_iter().next().and_then(|r| r.into_iter().last()))
        }
        QlResult::Events { ids, .. } => ("events".into(), Some(Value::from(ids.len()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sparkline_counts_each_millisecond_once() {
        for (from, last) in [(0, 0), (5, 9), (0, 29), (0, 30), (1_000, 61_234)] {
            let pieces = sparkline_pieces(TimeSpan::holding(from, last));
            assert!(!pieces.is_empty() && pieces.len() <= SPARKLINE_POINTS);
            assert_eq!((pieces[0].from(), pieces[pieces.len() - 1].last()), (from, last));
            assert!(
                pieces.windows(2).all(|two| two[0].until() == Some(two[1].from())),
                "{from} to {last}: {pieces:?}"
            );
        }
    }

    #[test]
    fn tile_queries_combine_with_the_base() {
        let base = Query {
            ql: "level >= warning".into(),
            time: Times::During(TimeSpan::since(1)),
            ..Default::default()
        };
        assert_eq!(with_ql(base.clone(), None).ql, "level >= warning");
        assert_eq!(with_ql(base.clone(), Some("x = 1")).ql, "level >= warning | where x = 1");
        assert_eq!(
            with_ql(base.clone(), Some("| stats count()")).ql,
            "level >= warning | stats count()"
        );
        assert_eq!(
            with_ql(base.clone(), Some("m = \"a|b\" | stats count() by m")).ql,
            "level >= warning | where m = \"a|b\" | stats count() by m"
        );
        assert_eq!(with_ql(Query::default(), Some(" a ")).ql, "a");
        for text in [
            "level >= warning | where x = 1",
            "level >= warning | stats count()",
            "level >= warning | where m = \"a|b\" | stats count() by m",
        ] {
            crate::ql::parse(text).unwrap();
        }
        let mut tile: TileCfg = toml::from_str("id='t'\ntype='annotations'\nwindow='1m'").unwrap();
        let q = tile_query(&tile, &base).unwrap();
        assert_eq!(q.time, Times::Live { last_ms: 60_000 });
        let resolved = resolve_window(q.clone(), || Ok(Some(100_000))).unwrap();
        assert_eq!(resolved.time, Times::During(TimeSpan::holding(40_000, 100_000)));
        assert!(
            matches!(resolve_window(q, || Ok(None)).unwrap().time, Times::During(_)),
            "without an event that has a time it isn't all times"
        );
        tile.window = None;
        assert_eq!(tile_query(&tile, &base).unwrap().time, base.time);
        assert_eq!(
            first_value(QlResult::Events {
                ids: vec![crate::batch::EventId::from(1), crate::batch::EventId::from(2)],
                fields: None
            })
            .1,
            Some(Value::from(2))
        );
        let empty = QlResult::Table {
            columns: vec![],
            rows: vec![],
        };
        assert_eq!(first_value(empty), (String::new(), None));
    }
}
