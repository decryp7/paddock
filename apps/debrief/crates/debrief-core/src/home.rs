//! The Home dashboard's summary over the store ports: headline counts, the events over time by level (with the
//! error and warning trends), markers and anomalies to mark on that history, and the exception groups. Each part
//! reuses an existing store query (summary, timeline, anomalies, exception groups); this composes them (pure apart
//! from the store calls), so any store adapter gives the same summary. A query: no side effects.

use crate::analysis::Anomaly;
use crate::api::{QueryRequest, Timeline, TimelineRequest};
use crate::model::Level;
use crate::ports::{Analysis, Analyzed, Coverage, Query as QueryPort, StoreResult};
use crate::query::Query;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Fewest and most history buckets a request may ask for (the request is clamped into this range).
pub const MIN_HOME_BUCKETS: usize = 10;
pub const MAX_HOME_BUCKETS: usize = 240;
/// Most markers and anomalies the summary carries for the history chart (the counts are always complete).
pub const MAX_HOME_MARKS: usize = 200;

/// What the Home dashboard asks for: the base query (usually no filters, just the grouping) and how many
/// history buckets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeRequest {
    #[serde(default)]
    pub query: Query,
    #[serde(default = "default_buckets")]
    pub buckets: usize,
    /// Whether to run the analyses (anomalies, exception groups). They are the slow part on a large store (seconds
    /// when cold); the dashboard asks without them first, so the counts and the history appear at once, then with.
    #[serde(default = "default_analyses")]
    pub analyses: bool,
}

fn default_analyses() -> bool {
    true
}

fn default_buckets() -> usize {
    60
}

impl Default for HomeRequest {
    fn default() -> Self {
        HomeRequest {
            query: Query::default(),
            buckets: default_buckets(),
            analyses: default_analyses(),
        }
    }
}

/// How many markers of one kind a history bucket holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeMarkerCount {
    pub kind: String,
    pub count: u32,
}

/// The marker a history bucket shows: the most severe kind present in it (nothing hides another, user decision 428),
/// with every kind and its count for the tooltip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeMarker {
    /// The most severe kind in the bucket.
    pub kind: String,
    /// [`marker_severity`] of `kind`: higher is more severe.
    pub severity: u8,
    /// The first marker's time of `kind` in the bucket (Unix ms).
    pub ts: i64,
    /// Markers of `kind` in the bucket.
    pub count: u32,
    /// Every kind in the bucket with its count, most severe first (the first is `kind`).
    pub kinds: Vec<HomeMarkerCount>,
}

/// How severe a marker kind is, 0 (least) to 6: fatal > error > exception > warning > any other kind > stop > start.
/// The one definition of the order; the history chart stacks and picks by it (user decision 428). A kind the profile or a
/// plugin adds outranks the lifecycle kinds and yields to the built-in problem kinds.
pub fn marker_severity(kind: &str) -> u8 {
    match kind {
        "fatal" => 6,
        "error" => 5,
        "exception" => 4,
        "warning" => 3,
        "stop" => 1,
        "start" => 0,
        _ => 2,
    }
}

/// One anomaly to mark on the history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeAnomaly {
    pub kind: crate::analysis::AnomalyKind,
    pub from: i64,
    pub to: i64,
    pub message: String,
}

/// The Home dashboard's numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeSummary {
    pub sources: usize,
    pub events: usize,
    /// Error and Fatal events.
    pub errors: usize,
    pub warnings: usize,
    /// The time span of the timed events (Unix ms); `None` without timestamps.
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Width of one history bucket in ms (0 without timestamps).
    pub bucket_ms: f64,
    /// `[bucket][level index]` = events, levels in ascending severity (empty without timestamps).
    pub histogram: Vec<[u32; 6]>,
    /// Error and Fatal events per bucket.
    pub error_trend: Vec<u32>,
    /// Warning events per bucket.
    pub warning_trend: Vec<u32>,
    /// Markers per kind and bucket, by time (at most [`MAX_HOME_MARKS`]).
    pub markers: Vec<HomeMarker>,
    /// Every anomaly found.
    pub anomaly_count: usize,
    /// The anomalies to mark, by start time (at most [`MAX_HOME_MARKS`]).
    pub anomalies: Vec<HomeAnomaly>,
    pub exception_groups: usize,
    /// Events in all exception groups.
    pub exception_events: usize,
    /// Whether the analyses ran (the request's `analyses`): when false the anomaly and exception numbers are zero
    /// because they were not asked for, not because none were found.
    pub analysed: bool,
    /// How much of the data the analyses (anomalies, exceptions) covered.
    pub coverage: Coverage,
}

/// The result of an analysis that was not asked for: empty, covering nothing.
fn not_run<T>() -> Analyzed<Vec<T>> {
    Analyzed {
        result: Vec::new(),
        coverage: Coverage::default(),
    }
}

/// What the summary needs from the store.
pub trait HomeStore: QueryPort + Analysis {}
impl<T: QueryPort + Analysis + ?Sized> HomeStore for T {}

/// The Home dashboard's summary of everything matching `req.query`.
pub fn home_summary<S: HomeStore + ?Sized>(store: &S, req: &HomeRequest) -> StoreResult<HomeSummary> {
    let summary = store.summary()?;
    let level = |l: Level| summary.levels.get(&l).copied().unwrap_or(0);
    let analysis = QueryRequest { query: req.query.clone() };
    let (anomalies, groups) = if req.analyses {
        (store.anomalies(&analysis)?, store.exception_groups(&analysis)?)
    } else {
        (not_run(), not_run())
    };
    let timed = summary.from.is_some() && summary.to.is_some();
    let timeline = if timed {
        Some(store.timeline(&TimelineRequest {
            query: req.query.clone(),
            buckets: req.buckets.clamp(MIN_HOME_BUCKETS, MAX_HOME_BUCKETS),
            always_show_lifecycle: true,
        })?)
    } else {
        None
    };
    let (bucket_ms, histogram, markers) = match timeline {
        Some(t) => {
            let markers = markers_of(&t);
            (t.bucket_ms, t.histogram, markers)
        }
        None => (0.0, Vec::new(), Vec::new()),
    };
    Ok(HomeSummary {
        sources: summary.sources.len(),
        events: summary.total,
        errors: level(Level::Error) + level(Level::Fatal),
        warnings: level(Level::Warning),
        from: summary.from,
        to: summary.to,
        bucket_ms,
        error_trend: histogram
            .iter()
            .map(|b| b[Level::Error.index()].saturating_add(b[Level::Fatal.index()]))
            .collect(),
        warning_trend: histogram.iter().map(|b| b[Level::Warning.index()]).collect(),
        histogram,
        markers,
        anomaly_count: anomalies.result.len(),
        anomalies: marks_of(&anomalies.result),
        exception_groups: groups.result.len(),
        exception_events: groups.result.iter().map(|g| g.count).sum(),
        analysed: req.analyses,
        coverage: anomalies.coverage.and(groups.coverage),
    })
}

/// The timeline's marker clusters merged over the lanes into one marker per history bucket: the most severe kind in it
/// ([`marker_severity`]; equal severity by kind name), with every kind's count. By time, at most [`MAX_HOME_MARKS`].
fn markers_of(t: &Timeline) -> Vec<HomeMarker> {
    // Per bucket and kind: the first time and the count over the lanes.
    let mut merged: BTreeMap<usize, BTreeMap<&str, (i64, u32)>> = BTreeMap::new();
    for m in t.lanes.iter().flat_map(|l| &l.markers) {
        merged
            .entry(m.bucket)
            .or_default()
            .entry(m.kind.as_str())
            .and_modify(|e| {
                e.0 = e.0.min(m.ts);
                e.1 = e.1.saturating_add(m.count);
            })
            .or_insert((m.ts, m.count));
    }
    let mut out: Vec<HomeMarker> = merged
        .into_values()
        .filter_map(|kinds| {
            let mut ranked: Vec<(&str, (i64, u32))> = kinds.into_iter().collect();
            ranked.sort_by(|a, b| marker_severity(b.0).cmp(&marker_severity(a.0)).then_with(|| a.0.cmp(b.0)));
            let &(kind, (ts, count)) = ranked.first()?;
            Some(HomeMarker {
                kind: kind.to_owned(),
                severity: marker_severity(kind),
                ts,
                count,
                kinds: ranked
                    .iter()
                    .map(|&(k, (_, n))| HomeMarkerCount {
                        kind: k.to_owned(),
                        count: n,
                    })
                    .collect(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.kind.cmp(&b.kind)));
    out.truncate(MAX_HOME_MARKS);
    out
}

/// The highest-scored anomalies, at most [`MAX_HOME_MARKS`], by start time (so a noisy log keeps its worst ranges, not
/// merely its earliest).
fn marks_of(anomalies: &[Anomaly]) -> Vec<HomeAnomaly> {
    let mut ranked: Vec<&Anomaly> = anomalies.iter().collect();
    ranked.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.from.cmp(&b.from))
            .then_with(|| a.to.cmp(&b.to))
    });
    ranked.truncate(MAX_HOME_MARKS);
    let mut out: Vec<HomeAnomaly> = ranked
        .into_iter()
        .map(|a| HomeAnomaly {
            kind: a.kind,
            from: a.from,
            to: a.to,
            message: a.message.clone(),
        })
        .collect();
    out.sort_by_key(|a| (a.from, a.to));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AnomalyKind;
    use crate::api::{Lane, MarkerCluster};

    fn cluster(kind: &str, bucket: usize, ts: i64, count: u32) -> MarkerCluster {
        MarkerCluster {
            kind: kind.into(),
            bucket,
            ts,
            id: 0,
            count,
            message: String::new(),
        }
    }

    fn lane(markers: Vec<MarkerCluster>) -> Lane {
        Lane {
            key: "a".into(),
            first: 0,
            last: 0,
            total: 0,
            matched: 0,
            density: Vec::new(),
            markers,
            sources: Vec::new(),
        }
    }

    fn timeline_of(lanes: Vec<Lane>) -> Timeline {
        Timeline {
            from: 0,
            to: 100,
            bucket_ms: 10.0,
            histogram: Vec::new(),
            lanes,
            truncated_lanes: 0,
        }
    }

    fn counts(kinds: &[(&str, u32)]) -> Vec<HomeMarkerCount> {
        kinds
            .iter()
            .map(|&(kind, count)| HomeMarkerCount { kind: kind.into(), count })
            .collect()
    }

    #[test]
    fn markers_merge_over_lanes_per_kind_and_bucket() {
        let t = timeline_of(vec![
            lane(vec![cluster("start", 1, 15, 1), cluster("crash", 5, 55, 2)]),
            lane(vec![cluster("start", 1, 12, 3)]),
        ]);
        assert_eq!(
            markers_of(&t),
            vec![
                HomeMarker {
                    kind: "start".into(),
                    severity: 0,
                    ts: 12,
                    count: 4,
                    kinds: counts(&[("start", 4)]),
                },
                HomeMarker {
                    kind: "crash".into(),
                    severity: 2,
                    ts: 55,
                    count: 2,
                    kinds: counts(&[("crash", 2)]),
                },
            ]
        );
    }

    #[test]
    fn a_bucket_shows_its_most_severe_kind_and_lists_every_kind() {
        // Error and Warning in one bucket: Error is shown, both are listed (user decision 428, test 1).
        let t = timeline_of(vec![
            lane(vec![cluster("warning", 3, 31, 4), cluster("error", 3, 35, 2)]),
            lane(vec![cluster("error", 3, 33, 1), cluster("start", 3, 30, 1)]),
        ]);
        let got = markers_of(&t);
        assert_eq!(
            got,
            vec![HomeMarker {
                kind: "error".into(),
                severity: 5,
                ts: 33,
                count: 3,
                kinds: counts(&[("error", 3), ("warning", 4), ("start", 1)]),
            }]
        );
    }

    #[test]
    fn the_severity_order_is_fatal_error_exception_warning_other_stop_start() {
        // Test 2: the whole order, whatever order the clusters arrive in.
        let order = ["fatal", "error", "exception", "warning", "plugin/custom", "stop", "start"];
        let ranks: Vec<u8> = order.iter().map(|k| marker_severity(k)).collect();
        assert!(ranks.windows(2).all(|w| w[0] > w[1]), "strictly descending: {ranks:?}");
        for (i, top) in order.iter().enumerate() {
            let mut kinds: Vec<&str> = order[i..].to_vec();
            kinds.reverse();
            let t = timeline_of(vec![lane(kinds.iter().map(|k| cluster(k, 0, 5, 1)).collect())]);
            let got = markers_of(&t);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].kind, *top);
            let listed: Vec<&str> = got[0].kinds.iter().map(|k| k.kind.as_str()).collect();
            assert_eq!(listed, order[i..].to_vec(), "most severe first");
        }
    }

    #[test]
    fn markers_and_anomalies_are_capped() {
        let many: Vec<MarkerCluster> = (0..MAX_HOME_MARKS + 5).map(|i| cluster("m", i, i as i64, 1)).collect();
        let t = Timeline {
            from: 0,
            to: 1,
            bucket_ms: 1.0,
            histogram: Vec::new(),
            lanes: vec![lane(many)],
            truncated_lanes: 0,
        };
        assert_eq!(markers_of(&t).len(), MAX_HOME_MARKS);
        let anomalies: Vec<Anomaly> = (0..MAX_HOME_MARKS + 5)
            .rev()
            .map(|i| Anomaly {
                kind: AnomalyKind::ErrorSpike,
                instance: None,
                from: i as i64,
                to: i as i64 + 1,
                score: 1.0,
                message: format!("spike {i}"),
                sample_ids: Vec::new(),
            })
            .collect();
        let marks = marks_of(&anomalies);
        assert_eq!(marks.len(), MAX_HOME_MARKS);
        assert_eq!(marks[0].from, 0, "equal scores keep the earliest, in time order");
        // A late, high-scored anomaly survives the cap, and the result is in time order.
        let mut with_worst = anomalies;
        with_worst.push(Anomaly {
            kind: AnomalyKind::Crash,
            instance: None,
            from: 10_000,
            to: 10_001,
            score: 99.0,
            message: "worst".into(),
            sample_ids: Vec::new(),
        });
        let marks = marks_of(&with_worst);
        assert_eq!(marks.len(), MAX_HOME_MARKS);
        assert_eq!(marks.last().map(|m| m.message.as_str()), Some("worst"));
        assert!(marks.windows(2).all(|w| w[0].from <= w[1].from));
    }

    #[test]
    fn requests_default_to_sixty_buckets() {
        let req: HomeRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(req.buckets, 60);
        assert!(req.analyses, "analyses are on unless the request leaves them out");
        assert_eq!(HomeRequest::default().buckets, 60);
    }
}
