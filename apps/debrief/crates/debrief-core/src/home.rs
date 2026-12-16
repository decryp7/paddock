//! The Home dashboard's summary over the store ports: headline counts, the events over time by level (with the
//! error and warning trends), markers and anomalies to mark on that history, and the exception groups. Each part
//! reuses an existing store query (summary, timeline, anomalies, exception groups); this composes them (pure apart
//! from the store calls), so any store adapter gives the same summary. A query: no side effects.

use crate::analysis::Anomaly;
use crate::api::{QueryRequest, Timeline, TimelineRequest};
use crate::model::Level;
use crate::plugin::markers::MarkerRole;
use crate::ports::{Analysis, Analyzed, Coverage, Query as QueryPort, StoreResult};
use crate::query::Query;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(feature = "ts")]
use ts_rs::TS;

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

/// What a marker kind means for the history chart, from the most to the least severe (user decision 428). The one
/// definition of the order and of what the chart draws by (its shape, its stack position); the UI never matches a kind's
/// name. The generated `core/generated/home.ts` carries the table for the browser mock.
#[cfg_attr(feature = "ts", derive(TS))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HomeMarkerRole {
    Fatal,
    Error,
    Exception,
    Warning,
    /// A kind the profile or a plugin adds without a lifecycle role: outranks stop and start, yields to the problem kinds.
    Other,
    Stop,
    Start,
}

impl HomeMarkerRole {
    /// Every role, most severe first.
    pub const ALL: [HomeMarkerRole; 7] = [
        HomeMarkerRole::Fatal,
        HomeMarkerRole::Error,
        HomeMarkerRole::Exception,
        HomeMarkerRole::Warning,
        HomeMarkerRole::Other,
        HomeMarkerRole::Stop,
        HomeMarkerRole::Start,
    ];

    /// The built-in kinds and their roles (the default profile's `[[marker]]` kinds).
    pub const BUILT_IN: [(&'static str, HomeMarkerRole); 6] = [
        ("fatal", HomeMarkerRole::Fatal),
        ("error", HomeMarkerRole::Error),
        ("exception", HomeMarkerRole::Exception),
        ("warning", HomeMarkerRole::Warning),
        ("stop", HomeMarkerRole::Stop),
        ("start", HomeMarkerRole::Start),
    ];

    /// How severe the role is, 0 (start) to 6 (fatal): higher is more severe.
    pub fn severity(self) -> u8 {
        match self {
            HomeMarkerRole::Fatal => 6,
            HomeMarkerRole::Error => 5,
            HomeMarkerRole::Exception => 4,
            HomeMarkerRole::Warning => 3,
            HomeMarkerRole::Other => 2,
            HomeMarkerRole::Stop => 1,
            HomeMarkerRole::Start => 0,
        }
    }

    /// The role of a kind: the lifecycle role its profile or plugin declares (a crash is fatal), else the built-in kind of that
    /// name, else [`HomeMarkerRole::Other`].
    pub fn of_kind(kind: &str, declared: Option<MarkerRole>) -> HomeMarkerRole {
        match declared {
            Some(MarkerRole::Crash) => HomeMarkerRole::Fatal,
            Some(MarkerRole::Stop) => HomeMarkerRole::Stop,
            Some(MarkerRole::Start) => HomeMarkerRole::Start,
            None => Self::BUILT_IN
                .iter()
                .find(|(k, _)| *k == kind)
                .map_or(HomeMarkerRole::Other, |&(_, r)| r),
        }
    }
}

/// The text of the generated `core/generated/home.ts`: the role type and the table the browser mock reads, from the one
/// definition above (`generated_types` in the app writes it).
#[cfg(feature = "ts")]
pub fn generated_ts(header: &str) -> String {
    let role = |r: HomeMarkerRole| serde_json::to_string(&r).unwrap_or_default();
    let severity: Vec<String> = HomeMarkerRole::ALL
        .iter()
        .map(|&r| format!("  {}: {},", role(r).trim_matches('"'), r.severity()))
        .collect();
    let built_in: Vec<String> = HomeMarkerRole::BUILT_IN
        .iter()
        .map(|&(k, r)| format!("  {k}: {},", role(r)))
        .collect();
    format!(
        "{header}export {}\n\n/** Severity of each role, 0 to 6: higher is more severe. */\nexport const HOME_MARKER_SEVERITY: Record<HomeMarkerRole, number> = {{\n{}\n}};\n\n/** The role of each built-in marker kind. */\nexport const HOME_MARKER_BUILT_IN: Record<string, HomeMarkerRole> = {{\n{}\n}};\n",
        HomeMarkerRole::decl(),
        severity.join("\n"),
        built_in.join("\n"),
    )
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
    /// The most severe kind in the bucket (equal severity: the first by name).
    pub kind: String,
    /// What `kind` means ([`HomeMarkerRole::of_kind`]): the chart draws its shape and its stack position by it.
    pub role: HomeMarkerRole,
    /// [`HomeMarkerRole::severity`] of `role`: higher is more severe.
    pub severity: u8,
    /// The history bucket the marker sits in; the chart draws it at the bucket's centre, like the bars.
    pub bucket: usize,
    /// The first marker's time of `kind` in the bucket (Unix ms), for the tooltip.
    pub ts: i64,
    /// Markers of `kind` in the bucket.
    pub count: u32,
    /// Every kind in the bucket with its count, most severe first (the first is `kind`).
    pub kinds: Vec<HomeMarkerCount>,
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

/// The Home dashboard's summary of everything matching `req.query`. `declared` gives the lifecycle role a marker kind declares
/// (its profile's or plugin's), which sets how severe the kind is.
pub fn home_summary<S: HomeStore + ?Sized>(
    store: &S,
    req: &HomeRequest,
    declared: &dyn Fn(&str) -> Option<MarkerRole>,
) -> StoreResult<HomeSummary> {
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
            let markers = markers_of(&t, declared);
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
/// ([`HomeMarkerRole::severity`]; equal severity by kind name), with every kind's count. By time, at most [`MAX_HOME_MARKS`].
fn markers_of(t: &Timeline, declared: &dyn Fn(&str) -> Option<MarkerRole>) -> Vec<HomeMarker> {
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
        .into_iter()
        .filter_map(|(bucket, kinds)| {
            let role_of = |k: &str| HomeMarkerRole::of_kind(k, declared(k));
            let mut ranked: Vec<(&str, (i64, u32))> = kinds.into_iter().collect();
            ranked.sort_by(|a, b| role_of(b.0).severity().cmp(&role_of(a.0).severity()).then_with(|| a.0.cmp(b.0)));
            let &(kind, (ts, count)) = ranked.first()?;
            let role = role_of(kind);
            Some(HomeMarker {
                kind: kind.to_owned(),
                role,
                severity: role.severity(),
                bucket,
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

    /// No kind declares a lifecycle role.
    fn undeclared(_: &str) -> Option<MarkerRole> {
        None
    }

    #[test]
    fn markers_merge_over_lanes_per_kind_and_bucket() {
        let t = timeline_of(vec![
            lane(vec![cluster("start", 1, 15, 1), cluster("crash", 5, 55, 2)]),
            lane(vec![cluster("start", 1, 12, 3)]),
        ]);
        assert_eq!(
            markers_of(&t, &undeclared),
            vec![
                HomeMarker {
                    kind: "start".into(),
                    role: HomeMarkerRole::Start,
                    severity: 0,
                    bucket: 1,
                    ts: 12,
                    count: 4,
                    kinds: counts(&[("start", 4)]),
                },
                HomeMarker {
                    kind: "crash".into(),
                    role: HomeMarkerRole::Other,
                    severity: 2,
                    bucket: 5,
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
        assert_eq!(
            markers_of(&t, &undeclared),
            vec![HomeMarker {
                kind: "error".into(),
                role: HomeMarkerRole::Error,
                severity: 5,
                bucket: 3,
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
        let severities: Vec<u8> = HomeMarkerRole::ALL.iter().map(|r| r.severity()).collect();
        assert!(severities.windows(2).all(|w| w[0] > w[1]), "strictly descending: {severities:?}");
        for (i, top) in order.iter().enumerate() {
            let mut kinds: Vec<&str> = order[i..].to_vec();
            kinds.reverse();
            let t = timeline_of(vec![lane(kinds.iter().map(|k| cluster(k, 0, 5, 1)).collect())]);
            let got = markers_of(&t, &undeclared);
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].kind, *top);
            let listed: Vec<&str> = got[0].kinds.iter().map(|k| k.kind.as_str()).collect();
            assert_eq!(listed, order[i..].to_vec(), "most severe first");
        }
    }

    #[test]
    fn equal_severity_kinds_in_one_bucket_pick_the_first_by_name() {
        // Two kinds of the role Other: the marker is the same whichever lane or cluster comes first (the mock follows this rule).
        for kinds in [["plugin/custom", "crash"], ["crash", "plugin/custom"]] {
            let t = timeline_of(vec![lane(kinds.iter().map(|k| cluster(k, 2, 25, 1)).collect())]);
            let got = markers_of(&t, &undeclared);
            assert_eq!(got[0].kind, "crash");
            assert_eq!(got[0].role, HomeMarkerRole::Other);
            assert_eq!(got[0].kinds, counts(&[("crash", 1), ("plugin/custom", 1)]));
        }
    }

    #[test]
    fn a_declared_role_sets_the_severity_not_the_name() {
        // A plugin kind that declares the Crash role is fatal and outranks an error; a kind merely named `crash` is not.
        let declared = |k: &str| (k == "app/halt").then_some(MarkerRole::Crash);
        let t = timeline_of(vec![lane(vec![
            cluster("error", 0, 1, 1),
            cluster("app/halt", 0, 2, 1),
            cluster("crash", 1, 11, 1),
            cluster("warning", 1, 12, 1),
        ])]);
        let got = markers_of(&t, &declared);
        assert_eq!(
            (got[0].kind.as_str(), got[0].role, got[0].severity),
            ("app/halt", HomeMarkerRole::Fatal, 6)
        );
        assert_eq!((got[1].kind.as_str(), got[1].role), ("warning", HomeMarkerRole::Warning));
    }

    #[test]
    fn roles_of_declared_lifecycle_kinds_and_built_in_names() {
        assert_eq!(HomeMarkerRole::of_kind("x", Some(MarkerRole::Start)), HomeMarkerRole::Start);
        assert_eq!(HomeMarkerRole::of_kind("x", Some(MarkerRole::Stop)), HomeMarkerRole::Stop);
        assert_eq!(HomeMarkerRole::of_kind("x", Some(MarkerRole::Crash)), HomeMarkerRole::Fatal);
        for (kind, role) in HomeMarkerRole::BUILT_IN {
            assert_eq!(HomeMarkerRole::of_kind(kind, None), role);
        }
        assert_eq!(HomeMarkerRole::of_kind("warn", None), HomeMarkerRole::Other);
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
        assert_eq!(markers_of(&t, &undeclared).len(), MAX_HOME_MARKS);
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
