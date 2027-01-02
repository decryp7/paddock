//! The Home dashboard's summary over the store ports: headline counts, the events over time by level (with the
//! error and warning trends), markers and anomalies to mark on that history, and the exception groups. Each part
//! reuses an existing store query (summary, timeline, anomalies, exception groups); this composes them (pure apart
//! from the store calls), so any store adapter gives the same summary. A query: no side effects.

use crate::analysis::{Anomaly, AnomalyKind};
use crate::api::QueryRequest;
use crate::exceptions::ExceptionGroup;
use crate::limits::{highest, FieldPath, HOME_ANOMALIES, HOME_MARKS};
use crate::model::Level;
use crate::ports::timeline::{BarsOf, BarsReply, BarsRequest, BarsState, Counted, LaneOrder, LanesOf, LanesRequest};
use crate::ports::{Analysis, Bounded, Cut, Query as QueryPort, StoreError, StoreResult, Total};
use crate::query::Query;
use crate::time_span::{NotASpan, TimeSpan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Fewest and most history buckets a request may ask for (the request is clamped into this range).
pub const MIN_HOME_BUCKETS: usize = 10;
pub const MAX_HOME_BUCKETS: usize = 240;
/// Most markers and anomalies the summary carries for the history chart. The numbers count all that were found.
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

/// Markers of one kind in one history bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeMarker {
    pub kind: String,
    /// The first marker's time (Unix ms).
    pub ts: i64,
    pub count: u32,
}

/// One anomaly to mark on the history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeAnomaly {
    pub kind: AnomalyKind,
    pub span: TimeSpan,
    pub message: String,
}

/// The events over time, by level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeHistory {
    /// Look here first: the numbers are right only when this is [`BarsState::Exact`].
    pub state: BarsState,
    /// When the first bucket begins (Unix ms).
    pub from: i64,
    /// Width of one bucket in ms.
    pub bucket_ms: u64,
    /// `[bucket][level index]` = events, levels in ascending severity. Buckets without events stand here too.
    pub histogram: Vec<[u32; 6]>,
    /// Error and Fatal events per bucket.
    pub error_trend: Vec<u32>,
    /// Warning events per bucket.
    pub warning_trend: Vec<u32>,
    /// Markers per kind and bucket, by time (at most [`MAX_HOME_MARKS`]), and whether there are more.
    pub markers: Bounded<Vec<HomeMarker>>,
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
    /// The events over time. `None`: no event has a time.
    pub history: Option<HomeHistory>,
    /// The anomalies to mark, those with the highest score, by start time (at most [`MAX_HOME_MARKS`]).
    pub anomalies: Bounded<Vec<HomeAnomaly>>,
    /// What the analyses found. `None`: they were not asked for (the request's `analyses`).
    pub found: Option<HomeFound>,
}

/// How many anomalies and exceptions were found. The plain numbers can't be read: an analysis can have left something out, so ask
/// [`HomeSummary::found_anomalies`] and the functions beside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFound {
    anomalies: BTreeMap<AnomalyKind, u64>,
    anomalies_left_out: Vec<Cut>,
    exception_groups: u64,
    exception_events: u64,
    exceptions_left_out: Vec<Cut>,
}

impl HomeFound {
    /// Counts what the two analyses answered.
    pub fn of(anomalies: &Bounded<Vec<Anomaly>>, groups: &Bounded<Vec<ExceptionGroup>>) -> HomeFound {
        let ((anomalies, anomalies_left_out), (groups, exceptions_left_out)) = (anomalies.parts(), groups.parts());
        let mut kinds = BTreeMap::new();
        for a in anomalies {
            *kinds.entry(a.kind).or_insert(0) += 1;
        }
        HomeFound {
            anomalies: kinds,
            anomalies_left_out: anomalies_left_out.to_vec(),
            exception_groups: groups.len() as u64,
            exception_events: groups.iter().map(|g| g.count as u64).sum(),
            exceptions_left_out: exceptions_left_out.to_vec(),
        }
    }

    /// What the search for anomalies left out. Empty: nothing.
    pub fn anomalies_left_out(&self) -> &[Cut] {
        &self.anomalies_left_out
    }

    /// What the groups of exceptions lack. Empty: nothing.
    pub fn exceptions_left_out(&self) -> &[Cut] {
        &self.exceptions_left_out
    }
}

impl HomeSummary {
    /// The time of all events, the last one in it. `None`: no event has a time.
    ///
    /// # Errors
    /// [`NotASpan`] when the two times don't fit together; the numbers can't be trusted then.
    pub fn span(&self) -> Result<Option<TimeSpan>, NotASpan> {
        TimeSpan::of_log(self.from, self.to)
    }

    /// How many anomalies there are.
    pub fn found_anomalies(&self) -> Total {
        self.total(|f| (f.anomalies.values().sum(), &f.anomalies_left_out))
    }

    /// How many anomalies of this kind there are.
    pub fn found_of(&self, kind: AnomalyKind) -> Total {
        self.total(|f| (f.anomalies.get(&kind).copied().unwrap_or(0), &f.anomalies_left_out))
    }

    /// How many groups of exceptions there are.
    pub fn found_exception_groups(&self) -> Total {
        self.total(|f| (f.exception_groups, &f.exceptions_left_out))
    }

    /// How many events the groups of exceptions have together.
    pub fn found_exception_events(&self) -> Total {
        self.total(|f| (f.exception_events, &f.exceptions_left_out))
    }

    fn total<'a>(&'a self, of: impl Fn(&'a HomeFound) -> (u64, &'a Vec<Cut>)) -> Total {
        match self.found.as_ref().map(of) {
            None => Total::Unknown,
            Some((n, left_out)) if left_out.is_empty() => Total::Exact { n },
            Some((n, _)) => Total::AtLeast { n },
        }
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
    let (anomalies, found) = match req.analyses {
        true => {
            let anomalies = store.anomalies(&analysis)?.result;
            let groups = store.exception_groups(&analysis)?.result;
            (marks_of(&anomalies), Some(HomeFound::of(&anomalies, &groups)))
        }
        false => (Bounded::complete(Vec::new()), None),
    };
    let history = history(store, req)?;
    Ok(HomeSummary {
        sources: summary.sources.len(),
        events: summary.total,
        errors: level(Level::Error) + level(Level::Fatal),
        warnings: level(Level::Warning),
        from: summary.from,
        to: summary.to,
        history,
        anomalies,
        found,
    })
}

/// The events over time. `None`: no event has a time.
fn history<S: HomeStore + ?Sized>(store: &S, req: &HomeRequest) -> StoreResult<Option<HomeHistory>> {
    // No lane itself is needed, only the time of all of them.
    let asked = LanesRequest {
        of: LanesOf::These(Vec::new()),
        ..LanesRequest::first(req.query.clone(), LaneOrder::Name, 1)?
    };
    let lanes = counted(
        || store.timeline_lanes(&asked),
        |lanes| matches!(lanes.counted, Counted::Counting { .. }),
    )?;
    let most = req.buckets.clamp(MIN_HOME_BUCKETS, MAX_HOME_BUCKETS) as u64;
    match lanes.bars(req.query.clone(), BarsOf::Together, most) {
        Some(asked) => {
            let counting = |bars: &BarsReply| bars.rows.iter().any(|row| matches!(row.state, BarsState::Counting { .. }));
            drawn(&asked, counted(|| store.timeline_bars(&asked), counting)?).map(Some)
        }
        None => Ok(None),
    }
}

/// Asks until the store has counted everything: each answer gets further. Is it `counting` still after very many, the last answer
/// says so.
fn counted<T>(ask: impl Fn() -> StoreResult<T>, counting: impl Fn(&T) -> bool) -> StoreResult<T> {
    const MOST_ANSWERS: usize = 10_000;
    let mut reply = ask()?;
    for _ in 1..MOST_ANSWERS {
        if !counting(&reply) {
            break;
        }
        reply = ask()?;
    }
    Ok(reply)
}

/// The history of the one row that `reply` has.
fn drawn(asked: &BarsRequest, reply: BarsReply) -> StoreResult<HomeHistory> {
    let wrong = |what: &str| StoreError::Engine(format!("the history of the first page is damaged: {what}"));
    let row = reply.rows.into_iter().next().ok_or_else(|| wrong("its bars are missing"))?;
    let step = match row.state {
        BarsState::Coarser(step) => step,
        BarsState::Exact | BarsState::Counting { .. } | BarsState::NoSuchLane | BarsState::NotKnown(_) => asked.step,
    };
    let asked = BarsRequest { step, ..asked.clone() };
    let mut histogram = vec![[0; 6]; asked.bars()? as usize];
    for bar in &row.bars {
        *histogram
            .get_mut(bar.at as usize)
            .ok_or_else(|| wrong("a bar lies outside of its time"))? = bar.levels;
    }
    let (marks, cuts) = row.marks.into_parts();
    let mut markers: Vec<HomeMarker> = Vec::new();
    markers.extend(marks.iter().take(MAX_HOME_MARKS).map(|m| HomeMarker {
        kind: m.kind.to_string(),
        ts: m.ts,
        count: m.count,
    }));
    let markers = Bounded::counted(markers, marks.len() as u64, &HOME_MARKS, FieldPath::lit("markers"));
    let markers = cuts.into_iter().fold(markers, |markers, cut| markers.and(Some(cut)));
    Ok(HomeHistory {
        state: row.state,
        from: asked.whole().from(),
        bucket_ms: step.ms(),
        error_trend: histogram
            .iter()
            .map(|b| b[Level::Error.index()].saturating_add(b[Level::Fatal.index()]))
            .collect(),
        warning_trend: histogram.iter().map(|b| b[Level::Warning.index()]).collect(),
        histogram,
        markers,
    })
}

/// The highest-scored anomalies, at most [`MAX_HOME_MARKS`], by start time (so a noisy log keeps its worst ranges, not
/// merely its earliest).
fn marks_of(anomalies: &Bounded<Vec<Anomaly>>) -> Bounded<Vec<HomeAnomaly>> {
    let (anomalies, cuts) = anomalies.parts();
    let times = |span: TimeSpan| (span.from(), span.last());
    let mut ranked: Vec<&Anomaly> = anomalies.iter().collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| times(a.span).cmp(&times(b.span))));
    ranked.truncate(MAX_HOME_MARKS);
    let mut out: Vec<HomeAnomaly> = ranked
        .into_iter()
        .map(|a| HomeAnomaly {
            kind: a.kind,
            span: a.span,
            message: a.message.clone(),
        })
        .collect();
    out.sort_by_key(|a| times(a.span));
    let (shown, all, of) = (out.len() as u64, anomalies.len() as u64, FieldPath::lit("anomalies"));
    let marks = Bounded::with(out, Cut::counted_top(&HOME_ANOMALIES, of, shown, all, highest("score"), 0));
    cuts.iter().fold(marks, |marks, cut| marks.and(Some(cut.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::EventId;
    use crate::ports::page::DataVersion;
    use crate::ports::timeline::{Bar, LaneBars, Mark, Step};

    /// Two minutes before 1970 began until three after it, in steps of a minute.
    fn asked() -> BarsRequest {
        BarsRequest {
            query: Query::default(),
            of: BarsOf::Together,
            rule: 1,
            step: Step::new(60_000).unwrap(),
            span: TimeSpan::holding(-119_000, 179_000),
            since: None,
            always_show_lifecycle: true,
        }
    }

    fn reply(state: BarsState, bars: Vec<Bar>, marks: Vec<Mark>) -> BarsReply {
        BarsReply {
            step: asked().step,
            from: asked().span.from(),
            rows: vec![LaneBars {
                lane: None,
                state,
                bars,
                marks: Bounded::with(marks, None),
                sources: Bounded::with(Vec::new(), None),
            }],
            since: None,
            version: DataVersion::new(1),
        }
    }

    fn mark(kind: &str, ts: i64, count: u32) -> Mark {
        Mark {
            kind: kind.into(),
            ts,
            id: EventId::from(0),
            count,
            message: "".into(),
        }
    }

    #[test]
    fn empty_bars_have_their_place_in_the_history() {
        let bar = |at, warnings, fatal| Bar {
            at,
            levels: [0, 0, 1, warnings, 2, fatal],
        };
        let marks = vec![mark("start", 15, 4), mark("crash", 55, 2)];
        let history = drawn(&asked(), reply(BarsState::Exact, vec![bar(1, 7, 3), bar(4, 0, 0)], marks)).unwrap();
        assert_eq!((history.from, history.bucket_ms), (-120_000, 60_000));
        assert_eq!(history.histogram, [[0; 6], [0, 0, 1, 7, 2, 3], [0; 6], [0; 6], [0, 0, 1, 0, 2, 0]]);
        assert_eq!(
            (history.error_trend, history.warning_trend),
            (vec![0, 5, 0, 0, 2], vec![0, 7, 0, 0, 0])
        );
        let marker = |kind: &str, ts, count| HomeMarker {
            kind: kind.into(),
            ts,
            count,
        };
        let both = vec![marker("start", 15, 4), marker("crash", 55, 2)];
        assert_eq!(history.markers, Bounded::with(both, None));
        // Counted in a larger step than the one asked for: the places count in that one.
        let coarse = BarsState::Coarser(Step::new(300_000).unwrap());
        let history = drawn(&asked(), reply(coarse.clone(), vec![bar(1, 0, 0)], Vec::new())).unwrap();
        assert_eq!((history.state, history.from, history.bucket_ms), (coarse, -300_000, 300_000));
        assert_eq!(history.histogram, [[0; 6], [0, 0, 1, 0, 2, 0]]);
        // An answer that doesn't fit is an error, never a history with holes.
        assert!(drawn(&asked(), reply(BarsState::Exact, vec![bar(5, 0, 0)], Vec::new())).is_err());
        let none = BarsReply {
            rows: Vec::new(),
            ..reply(BarsState::Exact, Vec::new(), Vec::new())
        };
        assert!(drawn(&asked(), none).is_err());
    }

    #[test]
    fn markers_over_the_limit_say_how_many_there_are() {
        let many = (0..MAX_HOME_MARKS as i64 + 5).map(|i| mark("m", i, 1)).collect();
        let history = drawn(&asked(), reply(BarsState::Exact, Vec::new(), many)).unwrap();
        let (markers, cuts) = history.markers.into_parts();
        assert_eq!(markers.len(), MAX_HOME_MARKS);
        assert_eq!(markers[MAX_HOME_MARKS - 1].ts, MAX_HOME_MARKS as i64 - 1, "the first ones");
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0].total(), Total::Exact { n: 205 });
    }

    #[test]
    fn marks_that_the_store_left_out_are_missing_in_the_history_too() {
        let mut answer = reply(BarsState::Exact, Vec::new(), vec![mark("m", 1, 1)]);
        let of_the_store = Cut::at_least(&crate::limits::LANE_MARKS, FieldPath::lit("marks"), 1, 2);
        assert!(of_the_store.is_some());
        answer.rows[0].marks = Bounded::with(vec![mark("m", 1, 1)], of_the_store.clone());
        let (markers, cuts) = drawn(&asked(), answer).unwrap().markers.into_parts();
        assert_eq!((markers.len(), cuts), (1, Vec::from_iter(of_the_store)));
    }

    #[test]
    fn anomalies_are_capped() {
        let anomalies: Vec<Anomaly> = (0..MAX_HOME_MARKS + 5)
            .rev()
            .map(|i| Anomaly {
                kind: AnomalyKind::ErrorSpike,
                instance: None,
                span: TimeSpan::holding(i as i64, i as i64 + 1),
                score: 1.0,
                message: format!("spike {i}"),
                sample_ids: Vec::new(),
            })
            .collect();
        let (marks, cuts) = marks_of(&Bounded::complete(anomalies.clone())).into_parts();
        assert_eq!((cuts.len(), cuts[0].total()), (1, Total::Exact { n: 205 }));
        assert_eq!(marks.len(), MAX_HOME_MARKS);
        assert_eq!(marks[0].span.from(), 0, "equal scores keep the earliest, in time order");
        // A late, high-scored anomaly survives the cap, and the result is in time order.
        let mut with_worst = anomalies;
        with_worst.push(Anomaly {
            kind: AnomalyKind::Crash,
            instance: None,
            span: TimeSpan::holding(10_000, 10_001),
            score: 99.0,
            message: "worst".into(),
            sample_ids: Vec::new(),
        });
        let marks = marks_of(&Bounded::complete(with_worst)).into_parts().0;
        assert_eq!(marks.len(), MAX_HOME_MARKS);
        assert_eq!(marks.last().map(|m| m.message.as_str()), Some("worst"));
        assert!(marks.windows(2).all(|w| w[0].span.from() <= w[1].span.from()));
    }

    #[test]
    fn requests_default_to_sixty_buckets() {
        let req: HomeRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(req.buckets, 60);
        assert!(req.analyses, "analyses are on unless the request leaves them out");
        assert_eq!(HomeRequest::default().buckets, 60);
    }
}
