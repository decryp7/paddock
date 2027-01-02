//! Each limit of an analysis at its edge: with exactly as many rows as it lets through the answer is complete, with one more it
//! says which list was cut, how many are there and how many there are.

use super::compare::{compare_windows, CompareConfig};
use super::moment::{trace_summaries, MetricCollector, MomentBuilder};
use super::trace::{rank_requests, RequestSpan, Span};
use super::{last_words_of, AnomalyConfig};
use crate::api::{AnalysisCoverage, MomentSummary};
use crate::batch::EventId;
use crate::chart::{Agg, Buckets, ChartDef, SeriesBuilder};
use crate::limits::{CHART_SERIES, EVENTS, FIELD_DISTINCT, FIELD_VALUES, OFFSET_IDS, REQUESTS, TRACES};
use crate::model::{Level, Record};
use crate::profile::ActivityCfg;
use crate::row::RecordRow;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, Cut, FieldPath, Total};
use serde_json::json;

/// Each cut as "list: shown of total".
fn said<T>(list: &Bounded<T>) -> Vec<String> {
    let cuts = list.cuts().iter();
    cuts.map(|c| match c.total() {
        Total::Exact { n } => format!("{}: {} of {n}", c.of().as_str(), c.shown()),
        Total::AtLeast { n } => format!("{}: {} of at least {n}", c.of().as_str(), c.shown()),
        Total::Unknown => format!("{}: {} of ?", c.of().as_str(), c.shown()),
    })
    .collect()
}

fn event(n: u32, level: Level, fields: &[(&str, serde_json::Value)]) -> Record {
    let mut r = Record::new(n);
    r.ts = Some(i64::from(n));
    r.level = level;
    r.message = "x".into();
    for (name, value) in fields {
        r.fields.insert((*name).into(), value.clone());
    }
    r
}

#[test]
fn events_that_were_not_looked_at() {
    let at = |total| AnalysisCoverage::of(total, 10).cut(&EVENTS, FieldPath::lit("rows"));
    assert!(at(10).is_none());
    let cut: Cut = at(11).unwrap();
    assert_eq!((cut.shown(), cut.total()), (10, Total::Exact { n: 11 }));
}

#[test]
fn traces_and_requests() {
    let traces = |n: u64| {
        let spans: Vec<Span> = (0..n)
            .map(|i| Span {
                trace_id: format!("t{i}"),
                span_id: "s".into(),
                parent: None,
                name: "x".into(),
                start: 0,
                duration_ms: i as f64,
                events: 1,
                errors: 0,
                first_id: EventId::new(i).unwrap(),
            })
            .collect();
        trace_summaries(&spans)
    };
    assert!(traces(TRACES.limit()).is_complete());
    let cut = traces(TRACES.limit() + 1);
    assert_eq!(said(&cut), ["traces: 200 of 201"]);
    assert_eq!(cut.parts().0[0].trace_id, "t200", "the longest are kept");

    let requests = |n: u64| {
        let all = (0..n).map(|i| RequestSpan {
            id: format!("r{i}"),
            first: 0,
            last: i as i64,
            events: 1,
            errors: 0,
            instance: String::new(),
        });
        rank_requests(all.collect())
    };
    assert!(requests(REQUESTS.limit()).is_complete());
    assert_eq!(said(&requests(REQUESTS.limit() + 1)), ["requests: 500 of 501"]);
}

fn moment(events: &[Record]) -> MomentSummary {
    let cfg = ActivityCfg {
        user: vec!["User".into()],
        action: vec![],
        metrics: vec![],
    };
    let mut b = MomentBuilder::new(&cfg, TimeSpan::holding(0, 10_000));
    for e in events {
        b.add(&RecordRow { rec: e, source: "a.log" }, "A");
    }
    b.finish(MetricCollector::new(&cfg.metrics), vec![])
}

#[test]
fn the_lists_of_the_moment() {
    let users = |n: u32| {
        let all: Vec<Record> = (0..n)
            .map(|i| event(i, Level::Information, &[("User", json!(format!("u{i}")))]))
            .collect();
        moment(&all)
    };
    assert!(users(20).users.is_complete());
    assert_eq!(said(&users(21).users), ["users: 20 of 21"]);
    assert!(users(200).activity.is_complete());
    assert_eq!(said(&users(201).activity), ["activity: 200 of 201"]);

    let patterns = |texts: &[&str]| {
        let all: Vec<Record> = (0..)
            .zip(texts)
            .map(|(i, text)| Record {
                message: (*text).into(),
                ..event(i, Level::Error, &[])
            })
            .collect();
        said(&moment(&all).instances.parts().0[0].patterns)
    };
    assert!(patterns(&["disk full", "no route to host", "password expired today again"]).is_empty());
    let four = ["disk full", "no route to host", "password expired today again", "a b c d e f"];
    assert_eq!(patterns(&four), ["patterns: 3 of 4"]);
}

#[test]
fn the_lists_of_a_comparison() {
    let compared = |fields: usize| {
        let side = |value: &str| -> Vec<Record> {
            let names: Vec<String> = (0..fields).map(|f| format!("F{f}")).collect();
            (0..5)
                .map(|i| {
                    event(
                        i,
                        Level::Information,
                        &names.iter().map(|n| (n.as_str(), json!(value))).collect::<Vec<_>>(),
                    )
                })
                .collect()
        };
        compare_windows(side("old").iter(), side("new").iter(), &CompareConfig::default())
    };
    let ten = compared(10);
    assert!(ten.changed_fields.is_complete() && ten.new_values.is_complete() && ten.gone_values.is_complete());
    let eleven = compared(11);
    assert_eq!(said(&eleven.changed_fields), ["changedFields: 10 of 11"]);
    assert_eq!(said(&eleven.new_values), ["newValues: 10 of 11"]);
    assert_eq!(said(&eleven.gone_values), ["goneValues: 10 of 11"]);
    let sentence = "10 of 11 changed fields are listed, those that changed most";
    assert!(eleven.summary.iter().any(|s| s == sentence), "{:?}", eleven.summary);
    assert!(!ten.summary.iter().any(|s| s.contains("are listed")), "{:?}", ten.summary);

    // Fields with numbers are another list, and the sentence says which one it means.
    let numbers = |fields: usize| {
        let side = |plus: i64| -> Vec<Record> {
            let names: Vec<String> = (0..fields).map(|f| format!("N{f}")).collect();
            let of = |i: u32| {
                names
                    .iter()
                    .map(|n| (n.as_str(), json!(plus + i64::from(i) * 7)))
                    .collect::<Vec<_>>()
            };
            (0..40).map(|i| event(i, Level::Information, &of(i))).collect()
        };
        compare_windows(side(0).iter(), side(100_000).iter(), &CompareConfig::default())
    };
    let eleven = numbers(11);
    assert_eq!(said(&eleven.numeric_changes), ["numericChanges: 10 of 11"]);
    let sentence = "10 of 11 changed number fields are listed, those that changed most";
    assert!(eleven.summary.iter().any(|s| s == sentence), "{:?}", eleven.summary);

    // The events say nothing that is not followed, or every list may miss a field.
    assert!(!said(&compared(999).changed_fields).iter().any(|s| s.starts_with("fields")));
    let many = compared(1_001);
    for said in [
        said(&many.changed_fields),
        said(&many.numeric_changes),
        said(&many.new_values),
        said(&many.gone_values),
    ] {
        assert!(said.iter().any(|s| s.starts_with("fields: ")), "{said:?}");
    }
}

#[test]
fn the_instances_of_an_exception() {
    let named = |key: &String| crate::query::Instance {
        key: key.clone(),
        ..Default::default()
    };
    let groups = |instances: u32| {
        let all: Vec<(Record, String)> = (0..instances)
            .map(|i| {
                let mut r = event(i, Level::Error, &[]);
                r.exception = Some("System.InvalidOperationException: boom\n   at Shop.Pay()".into());
                (r, format!("WEB{i:03}"))
            })
            .collect();
        crate::exceptions::group(all.iter().map(|(r, key)| (r, named(key))), &[])
    };
    let hundred = groups(100);
    assert!(hundred[0].instances.is_complete());
    assert_eq!(hundred[0].instance_count(), 100);
    let more = groups(101);
    assert_eq!(said(&more[0].instances), ["instances: 100 of 101"]);
    assert_eq!(
        more[0].instance_count(),
        101,
        "a finding says how many there are, not how many are listed"
    );
}

#[test]
fn the_values_of_a_field() {
    // Each value twice, so that the last ones are counted again after the limit.
    let stats = |n: u64| {
        let value = |i: u64| event(i as u32, Level::Information, &[("F", json!(format!("v{i:05}")))]);
        let all: Vec<Record> = (0..n).chain(0..n).map(value).collect();
        let rows = all.iter().map(|rec| RecordRow { rec, source: "a.log" });
        super::field_stats(rows, "F", 10).top
    };
    assert!(stats(FIELD_VALUES.limit()).is_complete());
    assert_eq!(said(&stats(FIELD_VALUES.limit() + 1)), ["top: 20 of 21"]);
    assert_eq!(said(&stats(FIELD_DISTINCT.limit())), ["top: 20 of 10000"]);
    assert_eq!(
        said(&stats(FIELD_DISTINCT.limit() + 1)),
        ["top: 20 of ?"],
        "nobody counted the last one"
    );
}

#[test]
fn the_lines_of_a_chart() {
    let def = ChartDef {
        id: "c".into(),
        title: "c".into(),
        y: "count()".into(),
        bucket: "1s".into(),
        split_by: vec!["Host".into()],
        kind: "line".into(),
        unit: String::new(),
    };
    let lines = |n: u64| {
        let mut b = SeriesBuilder::new(Buckets::of(&def, 0, 1_000, 10).unwrap());
        (0..n).for_each(|i| b.add(0, 1.0, format!("host{i}")));
        b.finish(&def, Agg::Count)
    };
    assert!(lines(CHART_SERIES.limit()).is_complete());
    let cut = lines(CHART_SERIES.limit() + 1);
    assert_eq!(said(&cut), ["series: 7 of 9"]);
    assert_eq!(cut.parts().0.last().unwrap().key, "Other", "the other two are added up");
}

#[test]
fn the_ids_that_offsets_are_suggested_from() {
    let suggested = |n: u64| {
        let ids: Vec<String> = (0..n).map(|i| i.to_string()).collect();
        let events: Vec<crate::skew::IdEvent<'_>> = ids
            .iter()
            .map(|id| crate::skew::IdEvent {
                source: 0,
                id,
                original_ts: 0,
            })
            .collect();
        crate::skew::suggest(&events, &Default::default(), &Default::default())
    };
    assert!(suggested(OFFSET_IDS.limit()).is_complete());
    assert_eq!(said(&suggested(OFFSET_IDS.limit() + 1)), ["ids: 500000 of ?"]);
}

#[test]
fn ends_of_programs() {
    let ends = |n: u32| {
        // Each fatal event is followed by ten silent seconds, so each is an end.
        let all: Vec<Record> = (0..n).map(|i| event(i * 10_000, Level::Fatal, &[])).collect();
        last_words_of(
            all.iter().map(|r| (RecordRow { rec: r, source: "a.log" }, "A")),
            &AnomalyConfig::default(),
        )
    };
    assert_eq!(ends(1_000).parts().0.len(), 1_000);
    assert!(ends(1_000).is_complete());
    assert_eq!(said(&ends(1_001)), ["ends: 1000 of 1001"]);
}
