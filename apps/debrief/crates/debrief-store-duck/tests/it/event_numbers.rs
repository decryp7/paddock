//! An event's number comes back unchanged in every answer that names an event, also beyond what 32 bits hold, and a store that has no
//! number left says so. (What the type does with a number stands in debrief-batch.)

use crate::common::{test_options, TempDir};
use debrief_core::analysis::outliers::{error_outliers, OutlierRequest};
use debrief_core::api::MomentRequest;
use debrief_core::batch::EventId;
use debrief_core::ports::page::ScreenPages;
use debrief_core::ports::timeline::{BarsOf, LaneOrder};
use debrief_core::ports::{
    Analysis, Console, EventsRequest, Filter, Ingest, LanesRequest, Profiles, Query, ReadQuery, Redaction, Search, StoreResult,
};
use debrief_core::time_span::TimeSpan;
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::DuckStore;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::ops::ControlFlow;
use std::time::Duration;

/// The 32 bits end among the events of the second store.
const FAR: u64 = 4_294_967_290;
/// One each ten seconds, and then ten errors within a second.
const EVENTS: u64 = 34;
const BURST: u64 = 24;

const PROFILE: &str = r#"
[[extract]]
name = "phase"
from = "@message"
regex = 'phase=(?P<Phase>\w+)'
[[marker]]
kind = "run-start"
when = [{ field = "@message", op = "contains", value = "phase=begin" }]
[[marker]]
kind = "run-stop"
when = [{ field = "@message", op = "contains", value = "phase=end" }]
[[span]]
kind = "run"
start = "run-start"
stop = "run-stop"
"#;

fn log() -> String {
    let event = |i: u64| {
        let fails = i % 4 == 3 || i >= BURST;
        let mut e = json!({
            "@t": match i.checked_sub(BURST) {
                None => format!("2026-10-14T10:{:02}:{:02}Z", i / 6, i % 6 * 10),
                Some(n) => format!("2026-10-14T10:04:00.{n}00Z"),
            },
            "@m": match i % 8 { 1 => "run phase=begin".into(), 5 => "run phase=end".into(), _ => format!("served order {i} for a@b.io") },
            "MachineName": "WEB01", "CorrelationId": format!("c{}", i % 2), "Elapsed": i * 7,
            "Region": if fails { "north" } else { "south" },
        });
        if fails {
            e["@l"] = "Error".into();
            e["@x"] = "System.TimeoutException: too slow\n   at Shop.Pay() in Pay.cs:line 7".into();
        }
        format!("{e}\n")
    };
    (0..EVENTS).map(event).collect()
}

/// A store whose events have the numbers from `first` on.
fn store_from(dir: &TempDir, name: &str, first: u64) -> DuckStore {
    let path = dir.0.join("shop.clef");
    std::fs::write(&path, log()).unwrap();
    let profile = Profile::default_profile().with_override(PROFILE).unwrap();
    let store = DuckStore::create_with(&dir.0.join(name), profile, PluginRegistry::new(), test_options()).unwrap();
    store.set_next_event(first).unwrap();
    store.open(&[path]).unwrap().wait().unwrap();
    assert!(store.wait_for_index(Duration::from_secs(600)).unwrap().ready);
    store
}

fn of<T: DeserializeOwned>(request: Value) -> T {
    serde_json::from_value(request).unwrap()
}

fn said<T: Serialize>(answer: StoreResult<T>) -> Value {
    serde_json::to_value(answer.unwrap()).unwrap()
}

/// Each answer that can name an event, and how often it has to name one.
fn answers(s: &DuckStore) -> Vec<(&'static str, Value)> {
    let all = || Filter::default();
    let question = |text: &str| of(json!({ "query": { "ql": text } }));
    let any = || question("");
    let rows = s.read(&ReadQuery::first(all(), 100)).unwrap().rows;
    let id = |i: usize| rows[i].id;
    let spoken = |said_by_scan: &mut Vec<EventId>| {
        s.scan(&all(), &mut |batch| {
            said_by_scan.extend(batch.rows().map(|r| r.id()));
            ControlFlow::Continue(())
        })
        .map(|()| said_by_scan.clone())
    };
    let sql = s
        .sql_run(&of(
            json!({ "sql": "SELECT id, message FROM events ORDER BY id", "explain": false, "notes": [] }),
        ))
        .unwrap();
    let lanes = s.timeline_lanes(&LanesRequest::first(all(), LaneOrder::Name, 1).unwrap()).unwrap();
    let around = TimeSpan::new(rows[6].ts.unwrap(), rows[12].ts.unwrap()).unwrap();
    vec![
        ("read", said(s.read(&ReadQuery::first(all(), 100)))),
        ("read on", said(s.read(&ReadQuery::first(all(), 9).after(rows[4].key())))),
        ("screen", said(s.page(&ReadQuery::first(all(), 100).newest_first().page))),
        (
            "events",
            said(s.events(&EventsRequest {
                ids: vec![id(0), id(8), id(23)],
                group_by: vec![],
            })),
        ),
        ("scan", said(spoken(&mut Vec::new()))),
        ("search", said(s.search(&of(json!({ "text": "served", "limit": 50 }))))),
        ("query", said(s.run_query(&question("level = 'Error' | sort Elapsed desc")))),
        (
            "moment",
            said(s.moment(&MomentRequest {
                query: Default::default(),
                span: around,
            })),
        ),
        ("overview", said(s.overview(&any()))),
        ("bars", said(s.timeline_bars(&lanes.bars(all(), BarsOf::Together, 24).unwrap()))),
        ("patterns", said(s.patterns(&any()))),
        ("exceptions", said(s.exception_groups(&any()))),
        ("anomalies", said(s.anomalies(&any()))),
        ("last words", said(s.last_words(&crate::common::whole_logs(s)))),
        (
            "correlate",
            said(s.correlate(&of(json!({ "field": "CorrelationId", "value": "c1" })))),
        ),
        ("runs", said(s.runs(&of(json!({}))))),
        ("summary of a redaction", said(s.redaction_summary(&of(json!({ "samples": 5 }))))),
        (
            "extractor",
            said(s.preview_extractor(&of(json!({ "toml": PROFILE, "extractor": "phase", "limit": 9 })))),
        ),
        (
            "draft of a run",
            said(s.preview_spans(&of(json!({ "draft": {
                "kind": "run2", "start": { "type": "markers", "kinds": ["run-start"] }, "stop": { "type": "markers", "kinds": ["run-stop"] }
            } })))),
        ),
        (
            "outliers",
            said(error_outliers(
                s,
                &OutlierRequest {
                    limit: 20,
                    subset: "level = 'Error'".into(),
                    ..of(json!({}))
                },
            )),
        ),
        ("rows of SQL", serde_json::to_value(&sql.rows).unwrap()),
        ("events of SQL", said(s.sql_ids(&of(json!({ "result": sql.result }))))),
    ]
}

/// The answer with the numbers of the events counted from 0, and how many there are.
fn from_zero(answer: &Value, first: u64, seen: &mut u64) -> Value {
    match answer {
        Value::Number(n) => match n.as_u64().and_then(|n| n.checked_sub(first)).filter(|n| *n < EVENTS) {
            Some(n) => {
                *seen += 1;
                n.into()
            }
            None => answer.clone(),
        },
        Value::Array(of) => of.iter().map(|v| from_zero(v, first, seen)).collect(),
        Value::Object(of) => of.iter().map(|(k, v)| (k.clone(), from_zero(v, first, seen))).collect(),
        _ => answer.clone(),
    }
}

/// Two stores read the same log. In the second one the numbers begin just below the end of the 32 bits. Each answer is the same but
/// for the numbers.
#[test]
fn every_answer_names_an_event_beyond_32_bits_by_its_number() {
    let dir = TempDir::new("event-numbers");
    let (near, far) = (store_from(&dir, "near", 0), store_from(&dir, "far", FAR));
    let newest = far.read(&ReadQuery::first(Filter::default(), 1).newest_first()).unwrap().rows[0].id;
    assert_eq!(newest.get(), FAR + EVENTS - 1);
    let mut wrong = Vec::new();
    for ((name, of_near), (_, of_far)) in answers(&near).into_iter().zip(answers(&far)) {
        let mut seen = 0;
        let of_far = from_zero(&of_far, FAR, &mut seen);
        if seen == 0 {
            wrong.push(format!("{name} names no event: {of_far}"));
        } else if of_far != of_near {
            wrong.push(format!("{name}:\n  {of_near}\n  {of_far}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The writer gives the last number that JSON can hold, and refuses the one after it.
#[test]
fn a_store_without_a_number_left_says_so() {
    let dir = TempDir::new("event-numbers-end");
    let path = dir.0.join("shop.clef");
    std::fs::write(&path, log()).unwrap();
    for (left, fits) in [(EVENTS, true), (EVENTS - 1, false)] {
        let store = DuckStore::create_with(
            &dir.0.join(format!("left-{left}")),
            Profile::default_profile(),
            PluginRegistry::new(),
            test_options(),
        )
        .unwrap();
        store.set_next_event(EventId::LIMIT - left).unwrap();
        let outcome = store.open(std::slice::from_ref(&path)).unwrap().wait();
        let rows = store.read(&ReadQuery::first(Filter::default(), 100)).unwrap().rows;
        if fits {
            assert_eq!(rows.last().map(|r| r.id.get()), Some(9_007_199_254_740_991), "{outcome:?}");
        } else {
            let why = match outcome {
                Err(e) => e.to_string(),
                Ok(report) => format!("{:?}", report),
            };
            assert!(rows.is_empty() && why.contains("9007199254740992"), "{} rows: {why}", rows.len());
        }
    }
}
