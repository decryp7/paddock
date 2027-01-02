//! Differential tests of the analyses: the DuckDB store (events streamed from the database) answers
//! like the in-memory `Workspace` on `/samples`. Event ids differ between the stores, so results are
//! compared with every event id replaced by its source path and line.

use crate::common;
use debrief_core::query::Times;
use debrief_core::time_span::TimeSpan;

use common::{pair, ranged, sample_profile, Pair};
use debrief_core::api::{LastWordsRequest, LogLook, QueryRequest};
use debrief_core::ports::{Analysis, Filter, Query};
use debrief_core::Profile;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ops::ControlFlow;

/// 2102: many logs in one question are looked at each by itself, also where one instance writes into several of them.
#[test]
fn the_ends_in_many_logs_match_the_workspace_asked_log_by_log() {
    let dir = common::TempDir::new("ends-in-many-logs");
    let logs = dir.0.join("logs");
    std::fs::create_dir(&logs).unwrap();
    let line = |s: usize, level: &str, machine: &str| {
        format!("2026-10-14 10:00:{s:02}.000 +00:00 [{level}] said at {s} {{\"MachineName\": \"{machine}\"}}\n")
    };
    for log in 0..6 {
        // WEB01 writes into every log and ends in each of them; in the even ones it goes on.
        let mut text = [
            line(log, "FTL", "WEB01"),
            line(log + 10, "INF", "DB01"),
            line(log + 20, "FTL", "DB02"),
        ]
        .concat();
        if log % 2 == 0 {
            text += &line(log + 30, "INF", "WEB01");
        }
        std::fs::write(logs.join(format!("service{log}.log")), text).unwrap();
    }
    let profile = Profile::from_toml("[instance]\nkey = [\"MachineName\"]\n").unwrap();
    let p = common::pair_of(profile, &[logs]);
    let ids = ids(&p);
    let whole = common::whole_logs(&p.duck);
    assert_eq!(whole.logs.len(), 6, "{whole:?}");
    let asked = |req: &LastWordsRequest| p.duck.last_words(req).unwrap().result.into_parts().0;
    let here = |log: &LogLook| {
        let sources = p
            .ws_paths
            .iter()
            .filter(|(_, path)| log.sources.iter().any(|id| p.duck_paths[id] == **path));
        let query = Filter {
            time: Times::During(log.span),
            sources: sources.map(|(id, _)| *id).collect(),
            groups: log.instances.clone(),
            ..Filter::default()
        };
        p.ws.last_words(&query).unwrap().into_parts().0
    };
    let one_by_one = |req: &LastWordsRequest| req.logs.iter().flat_map(here).collect::<Vec<_>>();
    let found = asked(&whole);
    same("ends", to(one_by_one(&whole)), to(&found), &ids);
    let ended = |who: &str| found.iter().filter(|w| w.instance == who).collect::<Vec<_>>();
    let (web, db) = (ended("WEB01"), ended("DB02"));
    assert_eq!((web.len(), db.len(), found.len()), (6, 6, 12));
    assert_eq!(
        web.iter().filter(|w| w.next.is_some()).count(),
        3,
        "it went on in three of the logs"
    );

    // Each log with times and instances of its own: in every other one DB02 alone, in the rest all but the first event.
    let mut parts = whole.clone();
    for (i, log) in parts.logs.iter_mut().enumerate() {
        match i % 2 {
            0 => log.instances = vec!["DB02".into()],
            _ => log.span = TimeSpan::holding(log.span.from() + 1, log.span.last()),
        }
    }
    let fewer = asked(&parts);
    assert!(!fewer.is_empty() && fewer.len() < found.len());
    same("ends of some", to(one_by_one(&parts)), to(&fewer), &ids);

    let nothing = LastWordsRequest {
        logs: whole.logs.iter().cloned().map(|log| LogLook { sources: vec![], ..log }).collect(),
    };
    assert_eq!(asked(&nothing), [], "no file is not every file");
    let twice = LastWordsRequest {
        logs: [&whole.logs[..1], &whole.logs[..1]].concat(),
    };
    assert!(p.duck.last_words(&twice).unwrap_err().to_string().contains("stands twice"));
}

/// Event id -> "path:line", per store.
struct Ids {
    ws: HashMap<u64, String>,
    duck: HashMap<u64, String>,
}

fn ids(p: &Pair) -> Ids {
    let ws =
        p.ws.records()
            .iter()
            .map(|r| (u64::from(r.id), format!("{}:{}", p.ws_paths[&r.source], r.line)))
            .collect();
    let mut duck = HashMap::new();
    p.duck
        .scan(&Filter::default(), &mut |b| {
            for r in b.rows() {
                duck.insert(r.id().get(), format!("{}:{}", p.duck_paths[&r.source().0], r.line()));
            }
            ControlFlow::Continue(())
        })
        .unwrap();
    Ids { ws, duck }
}

/// `v` with event ids replaced by "path:line" (fields that hold event ids: `sampleIds`, `firstError`,
/// `recordId`, `event`, and `id` of objects with a `ts`).
fn normalize(v: &Value, map: &HashMap<u64, String>) -> Value {
    let id = |x: &Value| match x.as_u64() {
        Some(n) => Value::String(map.get(&n).cloned().unwrap_or_else(|| format!("unknown {n}"))),
        None => x.clone(),
    };
    match v {
        Value::Array(a) => Value::Array(a.iter().map(|x| normalize(x, map)).collect()),
        Value::Object(o) => {
            let has_ts = o.contains_key("ts");
            Value::Object(
                o.iter()
                    .map(|(k, x)| {
                        let x = match k.as_str() {
                            "sampleIds" => Value::Array(x.as_array().into_iter().flatten().map(id).collect()),
                            "firstError" | "recordId" | "event" => id(x),
                            // The stores number the logs each in their own way; the event names the log.
                            "source" if o.contains_key("event") => Value::Null,
                            "id" if has_ts => id(x),
                            _ => normalize(x, map),
                        };
                        (k.clone(), x)
                    })
                    .collect(),
            )
        }
        // Sums in SQL add in another order than the engine: compare floats to 10 significant digits.
        Value::Number(n) if n.is_f64() => n
            .as_f64()
            .and_then(|f| format!("{f:.9e}").parse::<f64>().ok())
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| v.clone(), Value::Number),
        _ => v.clone(),
    }
}

fn req<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

fn same(name: &str, ws: Value, duck: Value, ids: &Ids) {
    let (w, d) = (normalize(&ws, &ids.ws), normalize(&duck, &ids.duck));
    if w != d {
        let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap();
        let (w, d) = (pretty(&w), pretty(&d));
        let line = w.lines().zip(d.lines()).position(|(a, b)| a != b).unwrap_or(0);
        panic!(
            "{name}: the stores differ at line {line}\n--- workspace ---\n{}\n--- duckdb ---\n{}",
            w.lines().skip(line.saturating_sub(5)).take(15).collect::<Vec<_>>().join("\n"),
            d.lines().skip(line.saturating_sub(5)).take(15).collect::<Vec<_>>().join("\n")
        );
    }
}

fn to<T: serde::Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap()
}

fn check_analyses(p: &Pair) {
    let ids = ids(p);
    let all = ranged(p, Filter::default());
    let mid = (p.range.0 + p.range.1) / 2;
    let queries = [
        ("all", all.clone()),
        (
            "warnings and errors",
            ranged(
                p,
                Filter {
                    ql: "level >= warning".into(),
                    ..Filter::default()
                },
            ),
        ),
        (
            "regex (scan)",
            ranged(
                p,
                Filter {
                    text: "order|payment".into(),
                    regex: true,
                    ..Filter::default()
                },
            ),
        ),
    ];
    let mut covered = 0;
    for (name, q) in &queries {
        let r = QueryRequest { query: q.clone() };
        let d = p.duck.patterns(&r).unwrap();
        assert!(d.result.is_complete(), "{name}: {:?}", d.result.cuts());
        assert!(!d.result.parts().0.is_empty(), "{name}: patterns");
        covered += d.result.parts().0.iter().map(|p| p.count).sum::<usize>();
        same(
            &format!("patterns {name}"),
            to(p.ws.patterns(&r).unwrap()),
            to(d.result.parts().0),
            &ids,
        );
        // A second request is served from the cache.
        assert_eq!(p.duck.patterns(&r).unwrap(), d);
        same(
            &format!("exceptions {name}"),
            to(p.ws.exception_groups(&r).unwrap()),
            to(p.duck.exception_groups(&r).unwrap().result.into_parts().0),
            &ids,
        );
        same(
            &format!("anomalies {name}"),
            to(p.ws.anomalies(&r).unwrap()),
            to(p.duck.anomalies(&r).unwrap().result.into_parts().0),
            &ids,
        );
        same(
            &format!("overview {name}"),
            to(p.ws.overview(&r).unwrap()),
            to(p.duck.overview(&r).unwrap().into_parts().0),
            &ids,
        );
        same(
            &format!("traces {name}"),
            to(p.ws.traces(&req(json!({"query": q}))).unwrap()),
            to(p.duck.traces(&req(json!({"query": q}))).unwrap().result),
            &ids,
        );
        for field in ["ElapsedMs", "MachineName", "@level", "@source", "CpuPercent"] {
            let fr = req(json!({"query": q, "field": field, "buckets": 20}));
            same(
                &format!("field stats {field} {name}"),
                to(p.ws.field_stats(&fr).unwrap()),
                to(p.duck.field_stats(&fr).unwrap().into_parts().0),
                &ids,
            );
        }
        let rr = req(json!({"query": q, "idField": "RequestId|CorrelationId"}));
        same(
            &format!("requests {name}"),
            to(p.ws.requests(&rr).unwrap()),
            to(p.duck.requests(&rr).unwrap().result),
            &ids,
        );
        for def in [
            json!({"id": "c", "title": "Events", "y": "count()", "splitBy": ["@level"]}),
            json!({"id": "d", "title": "Elapsed", "y": "avg(ElapsedMs)", "splitBy": ["MachineName"], "bucket": "1m"}),
            json!({"id": "e", "title": "Slowest", "y": "max(ElapsedMs)", "splitBy": ["MachineName"]}),
            json!({"id": "f", "title": "Fastest", "y": "min(ElapsedMs)"}),
            json!({"id": "g", "title": "Latest", "y": "last(ElapsedMs)", "bucket": "5m"}),
        ] {
            let cr = req(json!({"query": q, "def": def, "buckets": 100}));
            same(
                &format!("chart {name}"),
                to(p.ws.chart(&cr).unwrap()),
                to(p.duck.chart(&cr).unwrap()),
                &ids,
            );
        }
    }
    assert!(covered > 10_000);
    let r = QueryRequest { query: all.clone() };
    let found = (
        p.duck.exception_groups(&r).unwrap().result.parts().0.len(),
        p.duck.anomalies(&r).unwrap().result.parts().0.len(),
        p.duck.overview(&r).unwrap().parts().0.len(),
    );
    assert!(found.0 > 0 && found.1 > 0 && found.2 > 0, "{found:?}");
    // Every detector (computed in SQL by the store) finds something in the samples, as in memory.
    let kinds: std::collections::BTreeSet<String> = p
        .duck
        .anomalies(&r)
        .unwrap()
        .result
        .parts()
        .0
        .iter()
        .map(|a| format!("{:?}", a.kind))
        .collect();
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        [
            "Crash",
            "ErrorSpike",
            "MemoryGrowth",
            "PossibleCrash",
            "RateChange",
            "Silence",
            "SlowOutlier"
        ]
    );
    // Runs between lifecycle markers (the default profile's span rules), and a filtered page of them.
    for rr in [
        json!({}),
        json!({"time": TimeSpan::since(mid), "sort": "duration", "descending": true, "limit": 5}),
    ] {
        let rr: debrief_core::spans::RunsRequest = req(rr);
        same("runs", to(p.ws.runs(&rr)), to(p.duck.runs(&rr).unwrap()), &ids);
    }
    assert!(
        !p.duck.runs(&req(json!({}))).unwrap().runs.parts().0.is_empty(),
        "the samples have runs"
    );
    // A trace's waterfall.
    let traces = p.ws.traces(&req(json!({"query": all}))).unwrap().traces.into_parts().0;
    if let Some(t) = traces.first() {
        let tr = req(json!({"query": all, "traceId": t.trace_id}));
        same(
            "waterfall",
            to(p.ws.traces(&tr).unwrap()),
            to(p.duck.traces(&tr).unwrap().result),
            &ids,
        );
    }
    // Compare two halves of the samples.
    let cr = req(json!({
        "a": Filter { time: Times::During(TimeSpan::up_to(mid)), ..all.clone() },
        "b": Filter { time: Times::During(TimeSpan::since(mid + 1)), ..all.clone() },
    }));
    let d = p.duck.compare(&cr).unwrap();
    assert!(d.is_complete());
    same("compare", to(p.ws.compare(&cr).unwrap()), to(d.into_parts().0), &ids);
    // The moment around the middle.
    let mr = req(json!({"query": Filter::default(), "span": TimeSpan::holding(mid - 1_800_000, mid + 1_800_000)}));
    same(
        "moment",
        to(p.ws.moment(&mr).unwrap()),
        to(p.duck.moment(&mr).unwrap().into_parts().0),
        &ids,
    );
    // Correlation across all events.
    let host = p
        .duck
        .facet(&req(json!({"query": all, "field": "MachineName", "limit": 1})))
        .unwrap();
    if let Some(v) = host.values.parts().0.first() {
        let cr = req(json!({"field": "MachineName", "value": v.value}));
        let w: Vec<String> =
            p.ws.correlate(&cr)
                .parts()
                .0
                .iter()
                .map(|i| ids.ws[&u64::from(*i)].clone())
                .collect();
        let d = p.duck.correlate(&cr).unwrap();
        let d: Vec<String> = d.result.parts().0.iter().map(|i| ids.duck[&i.get()].clone()).collect();
        assert_eq!(d, w, "correlate");
        assert!(!w.is_empty());
    }
}

/// The places of an exception are values. Without the fields they come from nobody can say whether these are files or hosts.
#[test]
fn a_group_of_exceptions_names_the_fields_of_its_places() {
    let dir = common::TempDir::new("places-data");
    let path = dir.0.join("app.clef");
    let boom = |i: u32| {
        let (minute, second, host) = (i / 60, i % 60, i % 120);
        format!(
            r#"{{"@t":"2026-10-14T10:{minute:02}:{second:02}Z","@l":"Error","@mt":"failed","@x":"System.InvalidOperationException: nope\n   at Shop.Pay()","MachineName":"WEB{host:03}","Env":"prod"}}"#
        )
    };
    let bare =
        |t: &str| format!(r#"{{"@t":"2026-10-14T11:00:00Z","@l":"Error","@mt":"failed","@x":"System.{t}: nope\n   at Shop.Old()"}}"#);
    let boom_in_old = boom(0).replace(",\"MachineName\":\"WEB000\",\"Env\":\"prod\"", "");
    std::fs::write(&path, (0..240).map(boom).collect::<Vec<_>>().join("\n")).unwrap();
    let old = dir.0.join("legacy.clef");
    std::fs::write(&old, [bare("TimeoutException"), boom_in_old].join("\n")).unwrap();
    let p = common::pair_of(Profile::default_profile(), &[path, old]);
    let places = |group_by: &[&str]| {
        let query = Filter {
            group_by: group_by.iter().map(|f| f.to_string()).collect(),
            ..Filter::default()
        };
        let req = QueryRequest { query };
        let of_duck = p.duck.exception_groups(&req).unwrap().result.into_parts().0;
        let of_memory = p.ws.exception_groups(&req).unwrap();
        for (one, other) in of_duck.iter().zip(&of_memory) {
            assert_eq!((&one.instance_fields, &one.instances), (&other.instance_fields, &other.instances));
        }
        let said = of_duck
            .iter()
            .map(|g| (g.instance_fields.join(", "), g.instances.parts().0.len(), g.instance_count()));
        said.collect::<Vec<_>>()
    };
    // 2602: an event without the field is named by its log, and the group says that too.
    let of_a_log = ("@source".to_string(), 1, 1);
    let of_both = ("@source, MachineName".to_string(), 100, 121);
    assert_eq!(places(&[]), [of_both, of_a_log.clone()], "what the logs themselves say");
    assert_eq!(
        places(&["Env"]),
        [("@source, Env".to_string(), 2, 2), of_a_log],
        "what was asked for"
    );
}

/// 2366: ten events, one in each second, and an analysis looks at three. Each that reads events says so, in its own list; those
/// that SQL answers from all events are complete.
#[test]
fn every_analysis_says_how_many_events_it_did_not_look_at() {
    use debrief_core::ports::Bounded;
    fn said<T>(list: &Bounded<T>) -> Vec<String> {
        let cuts = list.cuts().iter();
        cuts.map(|c| format!("{}: {} of {:?}", c.of().as_str(), c.shown(), c.total()))
            .collect()
    }
    let data = common::TempDir::new("unread-data");
    let path = data.0.join("app.log");
    let event =
        |s: u32| format!("2026-10-14 10:00:0{s}.000 +00:00 [ERR] failed {s}\nSystem.InvalidOperationException: boom\n   at Shop.Pay()\n");
    std::fs::write(&path, (0..10).map(event).collect::<String>()).unwrap();
    let folder = common::TempDir::new("unread-store");
    let (store, _) = common::store_with(&folder, Profile::default_profile(), &[path]).unwrap();
    store.set_analysed_at_most(3);
    let first = store.summary().unwrap().from.unwrap();
    let half = |from: i64| TimeSpan::holding(first + from, first + from + 4_999);
    let of = |from: i64| Filter {
        time: Times::During(half(from)),
        ..Filter::default()
    };
    let all = QueryRequest { query: Filter::default() };
    let ten = ["events: 3 of Exact { n: 10 }"];
    assert_eq!(said(&store.patterns(&all).unwrap().result), ten, "patterns");
    assert_eq!(said(&store.exception_groups(&all).unwrap().result), ten, "exceptions");
    assert_eq!(said(&store.overview(&all).unwrap()), ten, "overview");
    assert_eq!(said(&store.traces(&req(json!({}))).unwrap().result.traces), ten, "traces");
    assert_eq!(said(&store.requests(&req(json!({}))).unwrap().result), ten, "requests");
    let sides = debrief_core::api::CompareRequest { a: of(0), b: of(5_000) };
    let compared = said(&store.compare(&sides).unwrap());
    assert_eq!(compared, ["a.events: 3 of Exact { n: 5 }", "b.events: 3 of Exact { n: 5 }"]);
    let moment = debrief_core::api::MomentRequest {
        query: Filter::default(),
        span: half(5_000),
    };
    assert_eq!(said(&store.moment(&moment).unwrap()), ["events: 3 of Exact { n: 5 }"]);
    // The query language never answers from a part of the events.
    let refused = store.run_query(&all).unwrap_err().to_string();
    assert!(refused.contains("matches 10 events, more than the 3"), "{refused}");
    assert!(store.anomalies(&all).unwrap().result.is_complete());
    assert!(store.last_words(&common::whole_logs(&store)).unwrap().result.is_complete());
}

#[test]
fn analyses_match_the_workspace_with_the_default_profile() {
    check_analyses(&pair(Profile::default_profile()));
}

#[test]
fn analyses_match_the_workspace_with_the_sample_profile() {
    let p = pair(sample_profile());
    check_analyses(&p);
    // The profile's own charts (with `when` conditions).
    let summary = p.ws.summary();
    let ids = ids(&p);
    for c in debrief_core::chart::chart_defs(&p.ws.profile().clone()) {
        let cr = req(json!({"query": ranged(&p, Filter::default()), "chartId": c.id, "buckets": 50}));
        same(
            &format!("profile chart {}", c.id),
            to(p.ws.chart(&cr).unwrap()),
            to(p.duck.chart(&cr).unwrap()),
            &ids,
        );
    }
    assert!(summary.total > 0);
}

/// The result of an analysis is kept beside the data that it was made from: asked again, also after a start, it is the same one.
/// When the data changes, it is gone.
#[test]
fn planted_not_forgotten() {
    a_kept_result_lives_as_long_as_the_data_it_was_made_from();
}

#[test]
fn a_kept_result_lives_as_long_as_the_data_it_was_made_from() {
    paddock_testkit::only_on_ci!("cleans up folders");
    use debrief_core::ports::{Ingest, Inspect, Maintain, MaintenanceAction};
    let logs = common::TempDir::new("kept-result-logs");
    let log = logs.0.join("a.log");
    let text: String = (0..60)
        .map(|s| format!("2026-10-14 10:00:{s:02} ERROR disk {s} of web is full\n2026-10-14 10:00:{s:02} INFO tick\n"))
        .collect();
    std::fs::write(&log, &text).unwrap();
    let dir = common::TempDir::new("kept-result");
    let (store, _) = common::store_with(&dir, Profile::default_profile(), std::slice::from_ref(&log)).unwrap();
    let all = QueryRequest { query: Filter::default() };
    let first = store.patterns(&all).unwrap();
    assert!(first.run.is_some() && !first.result.parts().0.is_empty(), "{first:?}");
    assert_eq!(store.patterns(&all).unwrap(), first, "asked again");
    assert_ne!(store.anomalies(&all).unwrap().run, first.run, "another question");
    drop(store);
    let store = debrief_store_duck::DuckStore::open(&dir.0, Profile::default_profile(), debrief_core::PluginRegistry::new()).unwrap();
    assert_eq!(store.patterns(&all).unwrap(), first, "after a start");
    store.maintain(MaintenanceAction::ClearCachedAnalyses).unwrap();
    assert_eq!(store.store_memory().unwrap().cached_analyses, 0);
    let emptied = store.patterns(&all).unwrap();
    assert!(emptied.run != first.run && emptied.result == first.result, "{emptied:?}");
    std::fs::write(&log, text + "2026-10-14 10:02:00 WARN something else\n").unwrap();
    store.append_tail(&[log]).unwrap();
    store.append_tail(&[]).unwrap();
    let changed = store.patterns(&all).unwrap();
    assert!(changed.version > emptied.version && changed.run != emptied.run, "{changed:?}");
    assert_ne!(changed.result, emptied.result);
}
