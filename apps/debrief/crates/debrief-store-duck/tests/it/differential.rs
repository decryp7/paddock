//! Differential tests: the DuckDB store answers like the in-memory `Workspace` on `/samples` (page,
//! timeline and facet: counts and order). Rows are matched by source path and line; untimed events are
//! left out where the two differ by design (text before a file's first event is an untimed event in
//! the new import, skipped lines in the old one).

use crate::common;
use debrief_core::query::Times;
use debrief_core::time_span::TimeSpan;

use common::{pair, ranged, sample_profile, store_with, Pair, TempDir};
use debrief_core::api::{FacetRequest, PageRequest};
use debrief_core::model::Level;
use debrief_core::ports::page::{Anchored, PageAnchor, PageQuery, ScreenPages, ScrollModel};
use debrief_core::ports::timeline::{
    Bar, BarsOf, BarsReply, BarsState, LaneKey, LaneOrder, LanesReply, LanesRequest, MAX_BAR_LANES, MAX_LANES_PAGE,
};
use debrief_core::ports::{Diagnostics, Filter, Ingest, Profiles, Query, ReadQuery, StoreError};
use debrief_core::query::FieldFilter;
use debrief_core::Profile;
use debrief_store_duck::DuckStore;
use std::collections::{BTreeMap, HashMap};
use std::ops::ControlFlow;

/// Queries covering the SQL path (time, levels, text, sources, markers) and the scan fallback (regex,
/// field filters, instance selection, query language).
fn queries(p: &Pair) -> Vec<(&'static str, Filter)> {
    let mid = (p.range.0 + p.range.1) / 2;
    let first_source = *p.ws_paths.keys().min().unwrap();
    let marker = p.ws.summary().marker_kinds.first().map(|m| m.kind.clone());
    let mut qs = vec![
        ("all", Filter::default()),
        (
            "levels",
            Filter {
                levels: vec![Level::Warning, Level::Error, Level::Fatal],
                ..Filter::default()
            },
        ),
        (
            "text",
            Filter {
                text: "timeout".into(),
                ..Filter::default()
            },
        ),
        (
            "live window: the last hour before the newest event",
            Filter {
                time: Times::Live { last_ms: 3_600_000 },
                ..Filter::default()
            },
        ),
        (
            "smart search: words, the last a prefix",
            Filter {
                text: "timeout req".into(),
                text_mode: debrief_core::query::TextMode::Words,
                ..Filter::default()
            },
        ),
        (
            "smart search: words or substrings",
            Filter {
                text: "imeout".into(),
                text_mode: debrief_core::query::TextMode::WordsOrSubstring,
                ..Filter::default()
            },
        ),
        (
            "smart search: a phrase",
            Filter {
                text: "\"timed out\" ".into(),
                text_mode: debrief_core::query::TextMode::Words,
                levels: vec![Level::Warning, Level::Error],
                ..Filter::default()
            },
        ),
        (
            "text in the fields too",
            Filter {
                text: "timeout".into(),
                text_in: debrief_core::query::TextIn::TextAndFields,
                ..Filter::default()
            },
        ),
        (
            "words in the fields too",
            Filter {
                text: "order".into(),
                text_in: debrief_core::query::TextIn::TextAndFields,
                text_mode: debrief_core::query::TextMode::Words,
                ..Filter::default()
            },
        ),
        (
            "text, case-sensitive",
            Filter {
                text: "Order".into(),
                case_sensitive: true,
                ..Filter::default()
            },
        ),
        (
            "time window",
            Filter {
                time: Times::During(TimeSpan::holding(mid - 600_000, mid + 600_000)),
                ..Filter::default()
            },
        ),
        (
            "regex (scan)",
            Filter {
                text: r"time[ds]? ?out".into(),
                regex: true,
                ..Filter::default()
            },
        ),
        (
            "field filter (scan)",
            Filter {
                filters: vec![FieldFilter {
                    field: "MachineName".into(),
                    op: "exists".into(),
                    value: None,
                }],
                ..Filter::default()
            },
        ),
        (
            "query language (scan)",
            Filter {
                ql: "level >= warning".into(),
                ..Filter::default()
            },
        ),
    ];
    // Source ids may differ between the stores: the source filter is built per store below.
    let _ = first_source;
    if let Some(m) = marker {
        qs.push((
            "markers",
            Filter {
                markers: vec![m],
                ..Filter::default()
            },
        ));
    }
    qs
}

/// Rows as (path, line, ts, level, message), the identity both stores share.
type Row = (String, u32, Option<i64>, Level, String);

fn ws_rows(p: &Pair, q: &Filter, offset: usize, limit: usize, descending: bool) -> (usize, Vec<Row>) {
    let page =
        p.ws.page(&PageRequest {
            query: q.clone(),
            offset,
            limit,
            descending,
            anchor: None,
        })
        .unwrap();
    let rows = page
        .rows
        .iter()
        .map(|r| (p.ws_paths[&r.source].clone(), r.line, r.ts, r.level, r.message.to_string()))
        .collect();
    (page.total, rows)
}

fn duck_rows(p: &Pair, q: &Filter, offset: usize, limit: usize, descending: bool) -> (usize, Vec<Row>) {
    let page = p
        .duck
        .page(&PageQuery {
            query: q.clone(),
            anchor: PageAnchor::Position(offset as u64),
            before: 0,
            after: limit as u32 - 1,
            descending,
        })
        .unwrap();
    let rows = page
        .rows
        .iter()
        .map(|r| (p.duck_paths[&r.source.0].clone(), r.line, r.ts, r.level, r.message.clone()))
        .collect();
    assert_eq!(page.first, page.rows.first().map(|_| offset as u64));
    match page.scroll {
        ScrollModel::Position { total } => (total as usize, rows),
        other => panic!("{other:?}"),
    }
}

fn check_pages(p: &Pair) {
    check_pages_of(p, true);
}

/// Pages of every query; `samples`: the queries are about /samples, so each must match events.
fn check_pages_of(p: &Pair, samples: bool) {
    for (name, q) in queries(p) {
        let q = ranged(p, q);
        for (offset, desc) in [(0, false), (0, true), (1000, false), (7777, true)] {
            let (wt, wr) = ws_rows(p, &q, offset, 300, desc);
            let (dt, dr) = duck_rows(p, &q, offset, 300, desc);
            assert_eq!(dt, wt, "{name}: total");
            assert!((wt > 0 || !samples) && (offset < wt || dr.is_empty()), "{name} matches events");
            assert_eq!(dr, wr, "{name}: page at {offset} (descending: {desc})");
        }
    }
    // Without a range, untimed events come last; the timed ones before them match.
    let (wt, wr) = ws_rows(p, &Filter::default(), 0, 500, false);
    let (dt, dr) = duck_rows(p, &Filter::default(), 0, 500, false);
    assert!(dt >= wt, "the new import adds untimed events, never loses any ({dt} < {wt})");
    assert_eq!(dr, wr);
}

fn check_sources_filter(p: &Pair) {
    let path = p.ws_paths.values().min().unwrap().clone();
    let ws_id = *p.ws_paths.iter().find(|(_, v)| **v == path).unwrap().0;
    let duck_id = *p.duck_paths.iter().find(|(_, v)| **v == path).unwrap().0;
    let ws_q = ranged(
        p,
        Filter {
            sources: vec![ws_id],
            ..Filter::default()
        },
    );
    let duck_q = Filter {
        sources: vec![duck_id],
        ..ws_q.clone()
    };
    let (wt, wr) = ws_rows(p, &ws_q, 0, 200, false);
    let (dt, dr) = duck_rows(p, &duck_q, 0, 200, false);
    assert_eq!((dt, dr), (wt, wr), "source filter");
}

fn check_anchor(p: &Pair) {
    let q = ranged(
        p,
        Filter {
            levels: vec![Level::Error],
            ..Filter::default()
        },
    );
    for desc in [false, true] {
        let ws_all =
            p.ws.page(&PageRequest {
                query: q.clone(),
                offset: 0,
                limit: 5000,
                descending: desc,
                anchor: None,
            })
            .unwrap();
        let target = &ws_all.rows[ws_all.rows.len() * 2 / 3];
        let key = (p.ws_paths[&target.source].clone(), target.line);
        let ws =
            p.ws.page(&PageRequest {
                query: q.clone(),
                offset: 0,
                limit: 100,
                descending: desc,
                anchor: Some(target.id),
            })
            .unwrap();
        // The same event's id in the DuckDB store.
        let mut duck_id = None;
        p.duck
            .scan(&q, &mut |b| {
                for r in b.rows() {
                    if (p.duck_paths[&r.source().0].clone(), r.line()) == key {
                        duck_id = Some(r.id());
                        return ControlFlow::Break(());
                    }
                }
                ControlFlow::Continue(())
            })
            .unwrap();
        let duck = p
            .duck
            .page(&PageQuery {
                query: q.clone(),
                anchor: PageAnchor::Event(duck_id.unwrap()),
                before: 7,
                after: 9,
                descending: desc,
            })
            .unwrap();
        let Some(Anchored::Found(at)) = duck.anchor else {
            panic!("{:?}", duck.anchor);
        };
        let place = duck.first.unwrap() as usize + at as usize;
        assert_eq!(Some(place), ws.anchor_index, "anchor (descending: {desc})");
        let row = &duck.rows[at as usize];
        assert_eq!((p.duck_paths[&row.source.0].clone(), row.line), key);
    }
}

/// Bucket counts the timelines are compared at: every query at the fine count, and the coarse count with the queries of
/// [`COARSE_TIMELINE_QUERIES`], the ones whose answer interacts with the bucket edges (all events, levels, a scan, and the
/// two time-bounded windows). Not the full cross product: that cost the most of the test's time, which passed 120 s on a
/// loaded Mac runner in CI 7825.
const TIMELINE_BUCKETS: u64 = 400;
/// The coarse bucket count, and the queries it runs with.
const COARSE_TIMELINE_BUCKETS: u64 = 10;
const COARSE_TIMELINE_QUERIES: [&str; 5] = [
    "all",
    "levels",
    "regex (scan)",
    "time window",
    "live window: the last hour before the newest event",
];

/// Panics when a query named in one of the lists below is no longer in [`queries`] (the list would silently cover nothing).
fn assert_named_queries(p: &Pair, names: &[&str]) {
    let all: Vec<_> = queries(p).into_iter().map(|(n, _)| n).collect();
    for n in names {
        assert!(all.contains(n), "no query named {n:?} in {all:?}");
    }
}

fn check_timelines(p: &Pair) {
    assert_named_queries(p, &COARSE_TIMELINE_QUERIES);
    check_lane_pages(p, "in SQL", Filter::default());
    let every_text = Filter {
        text: ".".into(),
        regex: true,
        ..Filter::default()
    };
    check_lane_pages(p, "by a scan", every_text);
    let mut with_lanes = 0;
    for (name, q) in queries(p) {
        let coarse = COARSE_TIMELINE_QUERIES.contains(&name).then_some(COARSE_TIMELINE_BUCKETS);
        let most: Vec<u64> = std::iter::once(TIMELINE_BUCKETS).chain(coarse).collect();
        let (lanes, _) = same_timeline(p, name, &q, &most);
        with_lanes += usize::from(lanes.all > 0);
    }
    assert!(with_lanes > queries(p).len() / 2, "{with_lanes} queries have lanes");
    check_bars_count_what_a_page_lists(p);
}

/// One lane as both stores can say it: its logs by their paths, its marks without the numbers of their events.
#[derive(Debug, PartialEq)]
struct DrawnRow {
    lane: Option<LaneKey>,
    state: BarsState,
    bars: Vec<Bar>,
    marks: Vec<(Box<str>, i64, u32, Box<str>)>,
    /// `None`: some were left out, and which ones depends on the numbers of the logs.
    sources: Option<Vec<String>>,
}

fn drawn(reply: &BarsReply, paths: &HashMap<u32, String>) -> Vec<DrawnRow> {
    let row = |row: &debrief_core::ports::timeline::LaneBars| {
        let mut sources: Vec<String> = row.sources.parts().0.iter().map(|id| paths[&id.0].clone()).collect();
        sources.sort();
        let marks = row.marks.parts().0.iter();
        DrawnRow {
            lane: row.lane.clone(),
            state: row.state.clone(),
            bars: row.bars.clone(),
            marks: marks.map(|m| (m.kind.clone(), m.ts, m.count, m.message.clone())).collect(),
            sources: row.sources.is_complete().then_some(sources),
        }
    };
    reply.rows.iter().map(row).collect()
}

/// Both stores have the same lanes, and the same bars of each and of all together, with at most so many bars as `most` says.
/// Returns the lanes, and the bars of each in the in-memory store.
fn same_timeline(p: &Pair, name: &str, q: &Filter, most: &[u64]) -> (LanesReply, Vec<DrawnRow>) {
    let asked = LanesRequest::first(q.clone(), LaneOrder::Name, MAX_LANES_PAGE).unwrap();
    let (w, d) = (p.ws.lanes(&asked).unwrap(), p.duck.timeline_lanes(&asked).unwrap());
    let told = |r: &LanesReply| (r.lanes.clone(), r.all, r.span, r.rule.clone(), r.counted.clone());
    assert_eq!(told(&d), told(&w), "{name}: lanes");
    assert!(w.lanes.is_complete(), "{name}");
    assert_eq!(w.span.is_none(), w.lanes.parts().0.is_empty(), "{name}");
    if w.span.is_none() {
        return (w, vec![]);
    }
    let keys: Vec<LaneKey> = w.lanes.parts().0.iter().map(|l| l.key.clone()).collect();
    let mut rows = Vec::new();
    for &most in most {
        for of in keys
            .chunks(MAX_BAR_LANES)
            .map(|k| BarsOf::Each(k.to_vec()))
            .chain([BarsOf::Together])
        {
            let asked = w.bars(q.clone(), of, most).unwrap();
            let (wb, db) = (p.ws.bars(&asked).unwrap(), p.duck.timeline_bars(&asked).unwrap());
            assert_eq!((db.step, db.from), (wb.step, wb.from), "{name}");
            let ws_rows = drawn(&wb, &p.ws_paths);
            assert_eq!(drawn(&db, &p.duck_paths), ws_rows, "{name}: at most {most} bars");
            rows.extend(ws_rows.into_iter().filter(|r| r.lane.is_some()));
        }
    }
    (w, rows)
}

/// A bar stands for the time that the answer says: a page of that time has as many events.
fn check_bars_count_what_a_page_lists(p: &Pair) {
    let asked = LanesRequest::first(Filter::default(), LaneOrder::Name, 1).unwrap();
    let lanes = p.duck.timeline_lanes(&asked).unwrap();
    let asked = lanes.bars(Filter::default(), BarsOf::Together, COARSE_TIMELINE_BUCKETS).unwrap();
    let (ws, duck) = (p.ws.bars(&asked).unwrap(), p.duck.timeline_bars(&asked).unwrap());
    assert!(duck.rows[0].bars.len() > 1);
    type Rows = fn(&Pair, &Filter, usize, usize, bool) -> (usize, Vec<Row>);
    for (store, reply, rows) in [("in memory", ws, ws_rows as Rows), ("DuckDB", duck, duck_rows)] {
        for bar in &reply.rows[0].bars {
            let time = reply.span(&reply.rows[0], bar);
            let q = Filter {
                time: Times::During(time),
                ..Filter::default()
            };
            let counted: usize = bar.levels.iter().map(|n| *n as usize).sum();
            assert_eq!(rows(p, &q, 0, 1, false).0, counted, "{store}: {time:?}");
        }
    }
}

/// The caller gets the page it asks for, and hears how many lanes there are.
fn check_lane_pages(p: &Pair, name: &str, query: Filter) {
    let ask = |offset, most| {
        let mut asked = LanesRequest::first(query.clone(), LaneOrder::FirstSeen, most).unwrap();
        asked.page.offset = offset;
        asked
    };
    let all = p.duck.timeline_lanes(&ask(0, MAX_LANES_PAGE)).unwrap();
    let lanes = all.lanes.parts().0;
    assert!(lanes.len() > 3 && all.lanes.is_complete(), "{name}: {} lanes", lanes.len());
    for offset in [0, 2] {
        let asked = ask(offset as u64, 2);
        for page in [p.duck.timeline_lanes(&asked).unwrap(), p.ws.lanes(&asked).unwrap()] {
            assert_eq!(page.lanes.parts().0[..], lanes[offset..lanes.len().min(offset + 2)], "{name}");
            assert_eq!((page.all, page.lanes.is_complete()), (lanes.len() as u64, false), "{name}");
        }
    }
}

/// The store answers timelines from counts that it keeps: the same lanes, bars and marks as from the events.
fn check_counted_timelines(p: &Pair) {
    check_lane_pages(p, "from the kept counts", Filter::default());
    // One lane per source, and instance lanes, several in some sources.
    let by_source = Filter {
        group_by: vec!["@source".into()],
        ..Filter::default()
    };
    let levels = vec![Level::Error, Level::Warning];
    for (name, q) in [
        ("everything", by_source.clone()),
        (
            "levels",
            Filter {
                levels: levels.clone(),
                ..by_source
            },
        ),
        ("instances", Filter::default()),
        (
            "instance levels",
            Filter {
                levels,
                ..Filter::default()
            },
        ),
    ] {
        let before = p.duck.answered_from_counts();
        let (_, rows) = same_timeline(p, name, &q, &[COARSE_TIMELINE_BUCKETS]);
        assert!(
            p.duck.answered_from_counts() >= before + 3,
            "{name}: the lanes, each and all together"
        );
        if name == "instances" {
            let mut seen = std::collections::HashSet::new();
            let shared = rows
                .iter()
                .flat_map(|r| r.sources.iter().flatten())
                .any(|s| !seen.insert(s.clone()));
            assert!(shared, "some source of the samples holds several instances");
        }
        // Steps that the counts are too coarse for.
        drop(same_timeline(p, name, &q, &[TIMELINE_BUCKETS * 10]));
    }
    // By a field that names no instance: only the events know it.
    let by_logger = Filter {
        group_by: vec!["SourceContext".into()],
        ..Filter::default()
    };
    let before = p.duck.answered_from_counts();
    let (lanes, _) = same_timeline(p, "a field that isn't counted", &by_logger, &[COARSE_TIMELINE_BUCKETS]);
    assert!(lanes.all > 2, "{} lanes", lanes.all);
    assert_eq!(
        p.duck.answered_from_counts(),
        before + 1,
        "only all lanes together, which need no field"
    );
}

/// Facet fields compared with every query: a built-in one and an extracted one.
const FACET_FIELDS_EVERY_QUERY: [&str; 2] = ["@level", "MachineName"];
/// Every facet field, compared with the queries of [`FULL_FACET_QUERIES`] (all events, a text search, a time window and a
/// scan): a subset of the full cross product, which CI 7825 could not afford; the other queries get
/// [`FACET_FIELDS_EVERY_QUERY`].
const FACET_FIELDS: [&str; 7] = ["@level", "@source", "@group", "MachineName", "SourceContext", "@line", "nope"];
const FULL_FACET_QUERIES: [&str; 4] = ["all", "text", "time window", "field filter (scan)"];

fn check_facets(p: &Pair) {
    assert_named_queries(p, &FULL_FACET_QUERIES);
    for (name, q) in queries(p) {
        let q = ranged(p, q);
        let fields: &[&str] = if FULL_FACET_QUERIES.contains(&name) {
            &FACET_FIELDS
        } else {
            &FACET_FIELDS_EVERY_QUERY
        };
        for &field in fields {
            let req = FacetRequest {
                query: q.clone(),
                field: field.into(),
                limit: 50,
                search: String::new(),
            };
            let w = p.ws.facet(&req).unwrap();
            let d = p.duck.facet(&req).unwrap();
            assert_eq!((d.total, d.distinct()), (w.total, w.distinct()), "{name}: facet {field}");
            let values = |f: &debrief_core::api::Facet| f.values.parts().0.iter().map(|v| (v.value.clone(), v.count)).collect::<Vec<_>>();
            assert_eq!(values(&d), values(&w), "{name}: facet {field}");
        }
    }
}

fn check_summary(p: &Pair) {
    let w = p.ws.summary();
    let d = p.duck.summary().unwrap();
    assert_eq!(d.default_group_by, w.default_group_by);
    assert_eq!((d.from, d.to), (w.from, w.to));
    let timed = |m: &BTreeMap<String, usize>| m.clone();
    let mut ws_sources: BTreeMap<String, usize> = BTreeMap::new();
    for s in &w.sources {
        ws_sources.insert(s.path.clone(), s.records);
    }
    let mut duck_sources: BTreeMap<String, usize> = BTreeMap::new();
    for s in &d.sources {
        duck_sources.insert(s.path.clone(), s.records);
    }
    assert_eq!(
        timed(&duck_sources).keys().collect::<Vec<_>>(),
        timed(&ws_sources).keys().collect::<Vec<_>>(),
        "the same sources"
    );
    let orphans = d.total - w.total;
    for (path, n) in &duck_sources {
        let old = ws_sources[path];
        assert!(*n == old || *n == old + 1, "{path}: {n} events, the in-memory store has {old}");
    }
    assert_eq!(duck_sources.values().sum::<usize>(), d.total);
    assert!(orphans <= d.sources.len());
    eprintln!(
        "{} events ({} untimed, {orphans} from text before a first event), {} sources, {} unrecognized, group by {:?}, {} marker kinds",
        d.total,
        d.untimed,
        d.sources.len(),
        d.unrecognized.len(),
        d.default_group_by,
        d.marker_kinds.len()
    );
    let names: Vec<(String, usize, usize)> = w.fields.parts().0.iter().map(|f| (f.name.clone(), f.count, f.distinct)).collect();
    let duck_names: Vec<(String, usize, usize)> = d.fields.parts().0.iter().map(|f| (f.name.clone(), f.count, f.distinct)).collect();
    assert_eq!(duck_names, names, "fields");
    assert_eq!(
        d.unrecognized.iter().map(|u| (&u.path, &u.reason)).collect::<Vec<_>>(),
        w.unrecognized.iter().map(|u| (&u.path, &u.reason)).collect::<Vec<_>>()
    );
}

/// Every condition operator (as a field filter) and every query-language form: the SQL compiler
/// matches the engine's evaluator (the in-memory store) on the samples.
fn check_operators(p: &Pair) {
    let filters: &[(&str, &str, Option<&str>)] = &[
        ("MachineName", "eq", Some("WEB01")),
        ("MachineName", "ne", Some("WEB01")),
        ("@level", "eq", Some("warning")),
        ("@level", "ne", Some("Warning")),
        ("@message", "contains", Some("order")),
        ("@message", "notContains", Some("order")),
        ("Path", "matches", Some("^/api/.*s$")),
        ("StatusCode", "exists", None),
        ("StatusCode", "missing", None),
        ("ElapsedMs", "gt", Some("250")),
        ("ElapsedMs", "lt", Some("20")),
        ("ElapsedMs", "eq", Some("12")),
        ("@level", "gt", Some("2")),
        ("@line", "lt", Some("100")),
        ("MachineName", "in", Some("WEB01|WEB02")),
        ("@source", "contains", Some("web")),
        ("CpuPercent", "gt", Some("50")),
        ("Threads", "lt", Some("40")),
        ("WorkingSetMb", "eq", Some("512")),
    ];
    let mut cases: Vec<(String, Filter)> = filters
        .iter()
        .map(|(field, op, value)| {
            (
                format!("{field} {op} {value:?}"),
                Filter {
                    filters: vec![FieldFilter {
                        field: field.to_string(),
                        op: op.to_string(),
                        value: value.map(str::to_string),
                    }],
                    ..Filter::default()
                },
            )
        })
        .collect();
    for ql in [
        "ElapsedMs > 250",
        "ElapsedMs <= 3",
        "ElapsedMs != 5",
        "Path = '/api/orders'",
        "MachineName != WEB01",
        "level in (warning, error)",
        "level < information",
        "StatusCode in (500, 404)",
        "message contains timeout",
        "message !contains order",
        "not exists(StatusCode)",
        "missing(Upstream) or level >= error",
        "Path ~ 'orders$'",
        "Path !~ 'orders'",
        "timeout",
        "\"payment failed\"",
        "@line >= 10 and @line < 20",
        "source contains gateway",
        "Upstream > m",
        "CpuPercent >= 50 or Threads < 30",
        "| where ElapsedMs > 100 | where MachineName = WEB02",
    ] {
        cases.push((
            format!("ql {ql}"),
            Filter {
                ql: ql.into(),
                ..Filter::default()
            },
        ));
    }
    let group =
        p.ws.facet(&FacetRequest {
            query: Filter::default(),
            field: "@group".into(),
            limit: 3,
            search: String::new(),
        })
        .unwrap();
    cases.push((
        "instance selection".into(),
        Filter {
            groups: group.values.parts().0.iter().take(2).map(|v| v.value.clone()).collect(),
            ..Filter::default()
        },
    ));
    let mut matched = 0;
    for (name, q) in cases {
        let q = ranged(p, q);
        let (wt, wr) = ws_rows(p, &q, 0, 300, false);
        let (dt, dr) = duck_rows(p, &q, 0, 300, false);
        assert_eq!(dt, wt, "{name}: total");
        assert_eq!(dr, wr, "{name}: rows");
        matched += usize::from(wt > 0);
    }
    assert!(matched > 20, "most cases match events ({matched})");
}

/// `@id` lists (the Console's "Open all in Events") select exactly the events whose ids they name, in DuckDB and in the
/// Workspace alike. The two number events differently (import order), so each store is asked for its own ids.
fn check_id_lists(p: &Pair) {
    let list = |ids: &[u64]| ids.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
    let ws_ids: Vec<u64> =
        p.ws.page(&PageRequest {
            query: ranged(p, Filter::default()),
            offset: 0,
            limit: 6,
            descending: false,
            anchor: None,
        })
        .unwrap()
        .rows
        .iter()
        .map(|r| r.id as u64)
        .collect();
    let duck_ids: Vec<u64> = p
        .duck
        .read(&ReadQuery::first(ranged(p, Filter::default()), 6))
        .unwrap()
        .rows
        .iter()
        .map(|r| r.id.get())
        .collect();
    assert_eq!((ws_ids.len(), duck_ids.len()), (6, 6));
    for (ws_ql, duck_ql, n) in [
        (
            format!("@id in ({})", list(&ws_ids[..4])),
            format!("@id in ({})", list(&duck_ids[..4])),
            4,
        ),
        (
            format!("@id in ({})", list(&ws_ids[..1])),
            format!("@id in ({})", list(&duck_ids[..1])),
            1,
        ),
        (
            format!("@id in ({0}, {0}, {0})", ws_ids[2]),
            format!("@id in ({0}, {0}, {0})", duck_ids[2]),
            1,
        ),
        (format!("@id = {}", ws_ids[3]), format!("@id = {}", duck_ids[3]), 1),
        ("@id in (99999999)".into(), "@id in (99999999)".into(), 0),
    ] {
        let ws_q = ranged(
            p,
            Filter {
                ql: ws_ql.clone(),
                ..Filter::default()
            },
        );
        let duck_q = ranged(
            p,
            Filter {
                ql: duck_ql.clone(),
                ..Filter::default()
            },
        );
        assert_eq!(ws_rows(p, &ws_q, 0, 50, false).0, n, "{ws_ql}");
        assert_eq!(duck_rows(p, &duck_q, 0, 50, false).0, n, "{duck_ql}");
    }
}

#[test]
fn planted_any_source() {
    answers_like_the_workspace_with_the_default_profile();
}

#[test]
fn planted_mark_matched() {
    answers_like_the_workspace_with_the_default_profile();
}

#[test]
fn answers_like_the_workspace_with_the_default_profile() {
    let p = pair(Profile::default_profile());
    check_summary(&p);
    check_operators(&p);
    check_id_lists(&p);
    check_pages(&p);
    check_sources_filter(&p);
    check_anchor(&p);
    check_facets(&p);
    check_timelines(&p);
    check_counted_timelines(&p);
}

#[test]
fn planted_few_at_work() {
    answers_like_the_workspace_with_the_sample_profile();
}

#[test]
fn answers_like_the_workspace_with_the_sample_profile() {
    // Typed extractor fields (declared columns), marker rules, an instance key.
    let p = pair(sample_profile());
    check_summary(&p);
    check_operators(&p);
    check_pages(&p);
    check_facets(&p);
    check_timelines(&p);
    for field in ["CpuPercent", "Threads", "WorkingSetMb", "Backlog"] {
        let req = FacetRequest {
            query: Filter::default(),
            field: field.into(),
            limit: 20,
            search: String::new(),
        };
        let (w, d) = (p.ws.facet(&req).unwrap(), p.duck.facet(&req).unwrap());
        assert_eq!((d.total, d.distinct()), (w.total, w.distinct()), "declared field {field}");
        assert!(d.total > 0 || field == "Backlog", "{field} has values");
    }
}

/// Mixed sources (ADR 0020) on the DuckDB path: one file written by several products, every line read with its own
/// format (Serilog text, log4net, CLEF lines, unmatched haproxy lines) and the instance key chosen per source.
#[test]
fn answers_like_the_workspace_on_a_file_of_several_products() {
    let apps = common::samples().join("linux/logserver01/apps-20261014.log");
    // At the app's own thread counts: the other differential tests use the tests' lean budgets (common::test_options).
    let p = common::pair_of_with(
        Profile::default_profile(),
        std::slice::from_ref(&apps),
        debrief_store_duck::StoreOptions::default(),
    );
    check_summary(&p);
    check_pages_of(&p, false);
    check_facets(&p);
    check_timelines(&p);
    for field in ["Application", "Logger", "ProcessId", "SourceContext"] {
        let req = FacetRequest {
            query: Filter::default(),
            field: field.into(),
            limit: 50,
            search: String::new(),
        };
        let (w, d) = (p.ws.facet(&req).unwrap(), p.duck.facet(&req).unwrap());
        assert_eq!((d.total, d.distinct()), (w.total, w.distinct()), "{field}");
    }
    // Lanes per product's process: the per-source instance key (`check_summary` compared the keys).
    let (w, d) = (p.ws.summary(), p.duck.summary().unwrap());
    assert!(!d.default_group_by.is_empty(), "an instance key was chosen");
    // The lines no format reads are reported per source the same way (the Explorer lists them).
    let unmatched = |s: &[debrief_core::api::SourceInfo]| {
        s.iter()
            .flat_map(|s| s.problems.iter())
            .filter(|p| p.kind == debrief_core::ingest::ProblemKind::UnmatchedLine)
            .map(|p| (p.count, p.sample_lines.clone()))
            .collect::<Vec<_>>()
    };
    assert!(!unmatched(&w.sources).is_empty(), "the haproxy lines");
    assert_eq!(unmatched(&d.sources), unmatched(&w.sources));
}

/// A parser's identity field (hadoop-spark's `Logger`) splits only the sources that parser reads: another file with a
/// `Logger` field (log4net's PatternLayout) stays one lane, in the database's SQL as in the workspace.
#[test]
fn identity_fields_split_only_the_sources_of_their_parser() {
    let dir = common::TempDir::new("identity");
    let mut paths = Vec::new();
    for id in ["hadoop-spark", "log4net-pattern"] {
        let f = debrief_core::parser::builtin::file(id).unwrap();
        let path = dir.0.join(f.sample_name);
        std::fs::write(&path, f.sample).unwrap();
        paths.push(path);
    }
    let p = common::pair_of(Profile::default_profile(), &paths);
    check_summary(&p);
    check_facets(&p);
    check_timelines(&p);
    let log4net = debrief_core::parser::builtin::file("log4net-pattern").unwrap().sample_name;
    let summary = p.duck.summary().unwrap();
    let source = summary.sources.iter().find(|s| s.name.ends_with(log4net)).unwrap();
    let req = FacetRequest {
        query: Filter {
            sources: vec![source.id],
            ..Filter::default()
        },
        field: "@group".into(),
        limit: 50,
        search: String::new(),
    };
    let lanes: Vec<String> = p
        .duck
        .facet(&req)
        .unwrap()
        .values
        .into_parts()
        .0
        .into_iter()
        .map(|v| v.value)
        .collect();
    assert_eq!(lanes, std::slice::from_ref(&source.name), "one lane for the log4net file");
}

/// The Spark log declares `Logger`. The other log is larger and has a field of that name, which its reader doesn't declare: there
/// its values make no lanes, and they don't decide for the Spark log either, whether that has one logger or several.
#[test]
fn planted_values_of_all() {
    a_field_of_another_log_decides_nothing_for_the_log_that_declares_it();
}

#[test]
fn a_field_of_another_log_decides_nothing_for_the_log_that_declares_it() {
    let spark = debrief_core::parser::builtin::file("hadoop-spark").unwrap();
    let one_logger = spark
        .sample
        .replace("TaskSetManager:", "SparkContext:")
        .replace("Executor:", "SparkContext:");
    let line = |n: usize| {
        let (time, logger, process) = (format!("{:02}:{:02}", n / 60, n % 60), n % 7, n % 3);
        format!(r#"{{"@t":"2026-10-14T10:{time}Z","@mt":"tick","Logger":"Shop.{logger}","ProcessId":{process}}}"#) + "\n"
    };
    let large: String = (0..3_000).map(line).collect();
    for (name, small) in [("declared", spark.sample), ("declared-one", one_logger.as_str())] {
        let dir = common::TempDir::new(name);
        let paths = [dir.0.join(spark.sample_name), dir.0.join("large.clef")];
        std::fs::write(&paths[0], small).unwrap();
        std::fs::write(&paths[1], &large).unwrap();
        let p = common::pair_of(Profile::default_profile(), &paths);
        check_summary(&p);
        check_timelines(&p);
        let first = LanesRequest::first(Filter::default(), LaneOrder::Name, 1_000).unwrap();
        let lanes = p.duck.timeline_lanes(&first).unwrap();
        let names: Vec<&str> = lanes.lanes.parts().0.iter().map(|l| l.key.as_str()).collect();
        assert!(names.iter().all(|name| !name.contains("Shop.")), "{name}: {names:?}");
        for process in ["0", "1", "2"] {
            assert!(names.iter().any(|lane| lane.ends_with(process)), "{name}: {names:?}");
        }
    }
}

#[test]
fn reports_problems_refuses_what_is_not_built_yet_and_reopens() {
    let dir = TempDir::new("misc");
    let paths = vec![common::samples().join("serilog-text"), common::samples().join("sqlserver")];
    let (store, report) = store_with(&dir, Profile::default_profile(), &paths).unwrap();
    assert!(report.events > 0 && report.unrecognized.is_empty(), "{:?}", report.unrecognized);
    // A second open of the same folders reads nothing new.
    let again = store.open(&paths).unwrap().wait().unwrap();
    assert_eq!(again.events, 0);
    let problems = store.problems().unwrap().into_parts().0;
    assert!(problems.iter().all(|p| p.count > 0 && p.sample_lines.len() <= 20));
    assert_eq!(store.active_profile().unwrap().name, Profile::default_profile().name);
    assert!(store.validate_profile(&Profile::default_profile()).is_ok());
    let total = store.summary().unwrap().total;
    drop(store);
    let reopened = DuckStore::open(&dir.0, Profile::default_profile(), debrief_core::PluginRegistry::new()).unwrap();
    assert_eq!(reopened.summary().unwrap().total, total);
    let first = reopened.summary().unwrap().sources[0].id;
    reopened.remove_source(debrief_core::batch::SourceId(first)).unwrap();
    assert!(reopened.summary().unwrap().total < total);
    assert!(matches!(
        reopened.remove_source(debrief_core::batch::SourceId(first)),
        Err(StoreError::NotFound(_))
    ));
    reopened.clear().unwrap();
    assert_eq!(reopened.summary().unwrap().total, 0);
    assert!(matches!(
        DuckStore::open(&dir.0.join("none"), Profile::default_profile(), debrief_core::PluginRegistry::new()),
        Err(StoreError::NotFound(_))
    ));
}

/// The redaction summary (the profile's `[redact]` rules over the matching events) of the store equals the
/// in-memory reference's: the same events changed and the same hits per rule, for all events and for a query.
#[test]
fn the_redaction_summary_matches_the_workspace() {
    use debrief_core::ports::Redaction;
    use debrief_core::redact::RedactionSummaryRequest;
    let profile = Profile::from_toml("name = 'Redacting'\n[redact]\ndetectors = ['email', 'ipv4']\n").unwrap();
    let p = pair_of_samples(profile);
    let sorted = |mut h: Vec<debrief_core::redact::RuleHits>| {
        h.sort_by(|a, b| a.rule.cmp(&b.rule));
        h
    };
    for (name, query) in [
        ("all", Filter::default()),
        (
            "errors",
            Filter {
                levels: vec![Level::Error, Level::Fatal],
                ..Filter::default()
            },
        ),
    ] {
        let req = RedactionSummaryRequest { query, samples: 3 };
        let w = p.ws.redaction_summary(&req).unwrap();
        let d = Redaction::redaction_summary(&p.duck, &req).unwrap();
        assert!(d.is_complete() && w.is_complete());
        let (w, d) = (w.into_parts().0, d.into_parts().0);
        assert_eq!(
            sorted(d.hits.parts().0.clone()),
            sorted(w.hits.parts().0.clone()),
            "{name}: hits per rule"
        );
        assert_eq!(d.changed, w.changed, "{name}: events changed");
        assert!(d.samples.parts().0.len() <= 3 && w.samples.parts().0.len() <= 3);
        assert!(
            d.samples.parts().0.iter().all(|s| s.before != s.after),
            "{name}: a sample shows a change"
        );
        if name == "all" {
            assert!(
                d.changed > 0 && !d.hits.parts().0.is_empty(),
                "the samples hold emails or addresses"
            );
        }
    }
    // Nothing to redact without rules: both refuse alike.
    let none = pair_of_samples(Profile::default_profile());
    let req = RedactionSummaryRequest {
        query: Filter::default(),
        samples: 1,
    };
    assert_eq!(
        Redaction::redaction_summary(&none.duck, &req).is_err(),
        none.ws.redaction_summary(&req).is_err()
    );
}

fn pair_of_samples(profile: Profile) -> Pair {
    common::pair_of(profile, &common::log_samples())
}

/// The limit of a page, the next page, each order and a search: the same in both stores.
#[test]
fn lane_10_001_is_on_the_second_page_of_both_stores() {
    let logs = TempDir::new("many-lanes");
    let event = |i: u32| {
        let level = if i.is_multiple_of(7) { "Error" } else { "Information" };
        let (h, m, s) = (1 + i / 3_600, i / 60 % 60, i % 60);
        format!("{{\"@t\":\"2026-10-14T{h:02}:{m:02}:{s:02}Z\",\"@l\":\"{level}\",\"@m\":\"m\",\"App\":\"App {i:05}\"}}\n")
    };
    std::fs::write(logs.0.join("a.clef"), (0..10_001).map(event).collect::<String>()).unwrap();
    let p = common::pair_of(Profile::default_profile(), std::slice::from_ref(&logs.0));
    let query = Filter {
        group_by: vec!["App".into()],
        ..Filter::default()
    };
    let orders = [
        LaneOrder::Events,
        LaneOrder::Errors,
        LaneOrder::LastSeen,
        LaneOrder::FirstSeen,
        LaneOrder::Name,
    ];
    for order in orders {
        for (search, offset, shown) in [(None, 0, 10_000), (None, 10_000, 1), (Some("app 0999"), 0, 10)] {
            let mut asked = LanesRequest::first(query.clone(), order, MAX_LANES_PAGE).unwrap();
            asked.search = search.map(Into::into);
            asked.page.offset = offset;
            let (w, d) = (p.ws.lanes(&asked).unwrap(), p.duck.timeline_lanes(&asked).unwrap());
            assert_eq!(d.lanes, w.lanes, "{order:?} {search:?} {offset}");
            assert_eq!((d.lanes.parts().0.len(), d.all, w.all), (shown, 10_001, 10_001));
            assert_eq!(d.lanes.is_complete(), search.is_some());
        }
    }
}
