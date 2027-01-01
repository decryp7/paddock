//! The Home dashboard's summary (`debrief_core::home::home_summary`) over the in-memory store ports, on the generated
//! incident in /samples: its counts agree with the store's own queries, the history covers every timed event, and
//! an empty store gives an empty, timeless summary.

use debrief_core::api::QueryRequest;
use debrief_core::home::{home_summary, HomeRequest, MAX_HOME_BUCKETS, MAX_HOME_MARKS, MIN_HOME_BUCKETS};
use debrief_core::ports::{Analysis as _, Query as _};
use debrief_core::query::Query;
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
    assert_eq!(home.anomaly_count, anomalies.len());
    assert_eq!(home.anomalies.len(), anomalies.len().min(MAX_HOME_MARKS));
    assert!(
        home.anomalies.windows(2).all(|w| w[0].span.from() <= w[1].span.from()),
        "anomalies by start time"
    );
    let groups = s.exception_groups(&all).unwrap().result.into_parts().0;
    assert_eq!(home.exception_groups, groups.len());
    assert_eq!(home.exception_events, groups.iter().map(|g| g.count).sum::<usize>());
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
    assert!(history.markers.windows(2).all(|w| w[0].ts <= w[1].ts), "markers by time");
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
    assert_eq!((home.sources, home.events, home.anomaly_count, home.exception_groups), (0, 0, 0, 0));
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
    assert!(full.analysed && !fast.analysed);
    assert_eq!((fast.events, fast.errors, fast.warnings), (full.events, full.errors, full.warnings));
    assert_eq!(fast.history, full.history);
    assert_eq!((fast.anomaly_count, fast.exception_groups, fast.exception_events), (0, 0, 0));
    assert!(fast.anomalies.is_empty());
    assert!(fast.left_out.is_empty());
}
