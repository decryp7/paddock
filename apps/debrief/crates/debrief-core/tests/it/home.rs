//! The Home dashboard's summary (`debrief_core::home::home_summary`) over the in-memory store ports, on the generated
//! incident in /samples: its counts agree with the store's own queries, the history covers every timed event, and
//! an empty store gives an empty, timeless summary.

use crate::common;

use common::delegate::Delegating;
use debrief_core::analysis::{Anomaly, AnomalyKind};
use debrief_core::api::QueryRequest;
use debrief_core::home::{home_summary, HomeRequest, MAX_HOME_BUCKETS, MAX_HOME_MARKS, MIN_HOME_BUCKETS};
use debrief_core::limits::{FieldPath, Selection, PATTERNS};
use debrief_core::ports::{Analysis as _, Bounded, Cut, Query as _, Total};
use debrief_core::query::Query;
use debrief_core::time_span::TimeSpan;
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{Profile, Workspace};
use std::path::PathBuf;
use std::sync::OnceLock;

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

fn store() -> &'static WorkspaceStore {
    static S: OnceLock<WorkspaceStore> = OnceLock::new();
    S.get_or_init(|| {
        let text = std::fs::read_to_string(samples().join("profiles/orderservice.debriefprofile.toml")).unwrap();
        let mut ws = Workspace::new(Profile::from_toml(&text).unwrap()).unwrap();
        ws.open(&[samples().join("serilog-clef")]).unwrap();
        WorkspaceStore::new(ws)
    })
}

#[test]
fn counts_agree_with_the_store_queries() {
    let s = store();
    let home = home_summary(s, &HomeRequest::default()).unwrap();
    let summary = s.summary().unwrap();
    assert!(home.events > 0);
    assert_eq!(home.events, summary.total);
    assert_eq!(home.sources, summary.sources.len());
    assert_eq!((home.from, home.to), (summary.from, summary.to));
    let all = QueryRequest { query: Query::default() };
    let anomalies = s.anomalies(&all).unwrap().result.into_parts().0;
    let exact = |n: usize| Total::Exact { n: n as u64 };
    assert_eq!(home.found_anomalies(), exact(anomalies.len()));
    let (marks, cuts) = home.anomalies.parts();
    assert_eq!(marks.len(), anomalies.len().min(MAX_HOME_MARKS));
    assert_eq!(cuts.is_empty(), anomalies.len() <= MAX_HOME_MARKS);
    assert!(
        marks.windows(2).all(|w| w[0].span.from() <= w[1].span.from()),
        "anomalies by start time"
    );
    let groups = s.exception_groups(&all).unwrap().result.into_parts().0;
    assert_eq!(home.found_exception_groups(), exact(groups.len()));
    assert_eq!(home.found_exception_events(), exact(groups.iter().map(|g| g.count).sum()));
}

#[test]
fn history_covers_every_timed_event_with_the_trends() {
    let s = store();
    let home = home_summary(s, &HomeRequest::default()).unwrap();
    let summary = s.summary().unwrap();
    let history = home.history.unwrap();
    assert_eq!(history.state, debrief_core::ports::timeline::BarsState::Exact);
    assert!((10..=60).contains(&history.histogram.len()), "{} buckets", history.histogram.len());
    let timed: u64 = history.histogram.iter().flatten().map(|&n| u64::from(n)).sum();
    assert_eq!(timed, (summary.total - summary.untimed) as u64);
    let bucket = history.bucket_ms as i64;
    let first = summary.from.unwrap();
    assert!(
        history.from <= first && first < history.from + bucket,
        "the first event is in the first bucket"
    );
    let errors: u64 = history.error_trend.iter().map(|&n| u64::from(n)).sum();
    let warnings: u64 = history.warning_trend.iter().map(|&n| u64::from(n)).sum();
    assert_eq!(history.error_trend.len(), history.histogram.len());
    assert_eq!(history.warning_trend.len(), history.histogram.len());
    assert!(errors <= home.errors as u64 && warnings <= home.warnings as u64);
    assert!(history.markers.parts().0.windows(2).all(|w| w[0].ts <= w[1].ts), "markers by time");
}

#[test]
fn bucket_counts_are_clamped() {
    let s = store();
    let few = home_summary(
        s,
        &HomeRequest {
            query: Query::default(),
            buckets: 0,
            analyses: true,
        },
    )
    .unwrap();
    let few = few.history.unwrap().histogram.len();
    assert!((1..=MIN_HOME_BUCKETS).contains(&few), "{few}");
    let many = home_summary(
        s,
        &HomeRequest {
            query: Query::default(),
            buckets: 100_000,
            analyses: true,
        },
    )
    .unwrap();
    let many = many.history.unwrap().histogram.len();
    assert!(many > few && many <= MAX_HOME_BUCKETS, "{many}");
}

#[test]
fn an_empty_store_has_no_history() {
    let s = WorkspaceStore::new(Workspace::new(Profile::default_profile()).unwrap());
    let home = home_summary(&s, &HomeRequest::default()).unwrap();
    assert_eq!((home.sources, home.events), (0, 0));
    let none = Total::Exact { n: 0 };
    assert_eq!((home.found_anomalies(), home.found_exception_groups()), (none, none));
    assert_eq!((home.from, home.to), (None, None));
    assert_eq!(home.history, None);
}

#[test]
fn an_invalid_query_is_a_typed_error() {
    let s = store();
    let req = HomeRequest {
        query: Query {
            ql: "level = = (".into(),
            ..Default::default()
        },
        buckets: 60,
        analyses: true,
    };
    assert!(home_summary(s, &req).is_err());
}

#[test]
fn without_analyses_the_counts_and_history_come_back_and_the_slow_parts_are_skipped() {
    let s = store();
    let full = home_summary(s, &HomeRequest::default()).unwrap();
    let fast = home_summary(
        s,
        &HomeRequest {
            analyses: false,
            ..HomeRequest::default()
        },
    )
    .unwrap();
    assert!(full.found.is_some() && fast.found.is_none());
    assert_eq!((fast.events, fast.errors, fast.warnings), (full.events, full.errors, full.warnings));
    assert_eq!(fast.history, full.history);
    assert!(fast.anomalies.parts().0.is_empty());
    assert_eq!(fast.found_anomalies(), Total::Unknown, "nobody looked");
    assert_eq!(fast.found_of(AnomalyKind::Crash), Total::Unknown);
    assert_eq!(
        (fast.found_exception_groups(), fast.found_exception_events()),
        (Total::Unknown, Total::Unknown)
    );
}

/// `crashes` sure crashes, `possible` ones and `others`, all at the same score.
fn anomalies(crashes: usize, possible: usize, others: usize) -> Vec<Anomaly> {
    let of = |kind: AnomalyKind, n: usize| {
        (0..n).map(move |i| Anomaly {
            kind,
            instance: None,
            span: TimeSpan::holding(i as i64, i as i64),
            score: 1.0,
            message: String::new(),
            sample_ids: vec![],
        })
    };
    let all = of(AnomalyKind::SlowOutlier, others).chain(of(AnomalyKind::PossibleCrash, possible));
    all.chain(of(AnomalyKind::Crash, crashes)).collect()
}

#[test]
fn planted_marks_cut() {
    each_kind_of_anomaly_is_counted_over_all_of_them();
}

#[test]
fn each_kind_of_anomaly_is_counted_over_all_of_them() {
    for (crashes, possible, others) in [(0, 0, 200), (300, 0, 0), (200, 0, 100), (0, 7, 300), (1, 2, 3)] {
        let mut s = Delegating::new(store());
        s.anomalies = Some(Bounded::with(anomalies(crashes, possible, others), None));
        let home = home_summary(&s, &HomeRequest::default()).unwrap();
        let exact = |n: usize| Total::Exact { n: n as u64 };
        assert_eq!(home.found_of(AnomalyKind::Crash), exact(crashes));
        assert_eq!(home.found_of(AnomalyKind::PossibleCrash), exact(possible));
        let all = crashes + possible + others;
        assert_eq!(home.found_anomalies(), exact(all));
        let cuts: Vec<String> = home.anomalies.parts().1.iter().map(|cut| cut.describe()).collect();
        match all {
            300 | 307 => {
                let said = format!("anomalies: showing the top 200 by score descending of {all} (home.anomalies)");
                assert_eq!(cuts, [said]);
            }
            _ => assert_eq!(cuts, [""; 0]),
        }
    }
}

#[test]
fn planted_marks_left_out() {
    what_was_left_out_makes_only_the_numbers_of_its_own_list_uncertain();
}

#[test]
fn what_was_left_out_makes_only_the_numbers_of_its_own_list_uncertain() {
    let cut = || Cut::maybe(&PATTERNS, FieldPath::root(), 1, Selection::First { from: 0 });
    let whole = home_summary(store(), &HomeRequest::default()).unwrap();
    let (Total::Exact { n: groups }, Total::Exact { n: events }) = (whole.found_exception_groups(), whole.found_exception_events()) else {
        panic!("{:?}", whole.found)
    };
    let number = |n: u64, cut: bool| if cut { Total::AtLeast { n } } else { Total::Exact { n } };
    for (of_anomalies, of_exceptions) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = Delegating::new(store());
        s.anomalies = Some(Bounded::with(anomalies(2, 0, 1), of_anomalies.then(cut)));
        s.groups_cut = of_exceptions.then(cut);
        let home = home_summary(&s, &HomeRequest::default()).unwrap();
        assert_eq!(home.found_of(AnomalyKind::Crash), number(2, of_anomalies));
        assert_eq!(home.found_of(AnomalyKind::PossibleCrash), number(0, of_anomalies));
        assert_eq!(home.found_anomalies(), number(3, of_anomalies));
        assert_eq!(home.found_exception_groups(), number(groups, of_exceptions));
        assert_eq!(home.found_exception_events(), number(events, of_exceptions));
        assert!(home.history.unwrap().markers.is_complete());
        assert_eq!(home.anomalies.is_complete(), !of_anomalies, "marks that nobody looked for");
        let found = home.found.unwrap();
        assert_eq!(found.anomalies_left_out().is_empty(), !of_anomalies);
        assert_eq!(found.exceptions_left_out().is_empty(), !of_exceptions);
    }
}
