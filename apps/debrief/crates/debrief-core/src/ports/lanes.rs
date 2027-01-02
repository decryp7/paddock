//! What both stores do alike with the lanes and bars that they counted: search, order and pages of the list, and the place of each
//! bar and mark. So a lane stands on the same page, and a bar at the same place, whichever store answers (roadmap 2047).

use super::page::{DataVersion, PageKey};
use super::timeline::{
    Bar, BarsOf, BarsReply, BarsRequest, BarsState, Counted, LaneBars, LaneHead, LaneKey, LaneOrder, LaneRule, LanesOf, LanesReply,
    LanesRequest, Mark,
};
use super::{StoreError, StoreResult};
use crate::batch::SourceId;
use crate::limits::{LANES, LANE_MARKS, LANE_SOURCES};
use crate::model::Level;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, FieldPath};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Why the numbers are not the last ones while logs are read in.
const READING_IN: &str = "logs are being read in, and the numbers can still change";

/// How a store looked.
#[derive(Debug, Clone)]
pub struct Looked {
    pub rule: LaneRule,
    /// Logs were being read in meanwhile.
    pub reading_in: bool,
    /// The store didn't look at all events yet.
    pub part: Option<Part>,
    /// Read before the events: then it is never newer than they are.
    pub version: DataVersion,
}

/// A store counts `looked` of `of` events for one answer, and goes on when it is asked again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub looked: u64,
    pub of: u64,
}

impl Looked {
    fn counted(&self) -> Counted {
        match (self.reading_in, self.part) {
            (true, _) => Counted::NotKnown(READING_IN.into()),
            (false, Some(Part { looked, of })) => Counted::Counting { looked, of },
            (false, None) => Counted::Exact,
        }
    }
}

impl LaneRule {
    /// The rule that makes a lane from the values of these fields.
    pub fn of(columns: &[String]) -> LaneRule {
        let parts: Vec<&str> = columns.iter().map(String::as_str).collect();
        LaneRule {
            id: crate::exceptions::fnv1a(&parts),
            columns: columns.iter().map(|c| c.as_str().into()).collect(),
        }
    }
}

impl LanesRequest {
    /// The answer, from all lanes that the query has. `self.query` is the one that was asked, its live window made a range.
    pub fn answer(&self, mut lanes: Vec<LaneHead>, looked: Looked) -> LanesReply {
        let data = TimeSpan::of_times(lanes.iter().flat_map(|l| [l.first, l.last]));
        let span = data.and_then(|data| self.query.time.shown(Some(data)));
        let all = lanes.len() as u64;
        if let LanesOf::These(keys) = &self.of {
            let asked: HashSet<&LaneKey> = keys.iter().collect();
            lanes.retain(|l| asked.contains(&l.key));
        }
        if let Some(text) = &self.search {
            let text = text.to_lowercase();
            lanes.retain(|l| l.key.as_str().to_lowercase().contains(&text));
        }
        lanes.sort_unstable_by(|a, b| {
            let order = match self.order {
                LaneOrder::Events => b.total.cmp(&a.total),
                LaneOrder::Errors => b.errors.cmp(&a.errors),
                LaneOrder::LastSeen => b.last.cmp(&a.last),
                LaneOrder::FirstSeen => a.first.cmp(&b.first),
                LaneOrder::Name => std::cmp::Ordering::Equal,
            };
            order.then_with(|| a.key.cmp(&b.key))
        });
        let found = lanes.len() as u64;
        let offset = self.page.offset.min(found);
        let page = lanes
            .into_iter()
            .skip(usize::try_from(offset).unwrap_or(usize::MAX))
            .take(self.page.limit.get() as usize)
            .collect();
        LanesReply {
            lanes: Bounded::page(page, offset, found, &LANES, FieldPath::lit("lanes")),
            all,
            span,
            counted: looked.counted(),
            rule: looked.rule,
            version: looked.version,
        }
    }
}

/// One row of bars while it is made.
#[derive(Default)]
struct Row {
    bars: BTreeMap<u32, [u32; 6]>,
    /// By place and kind; the key is that of the mark's first event.
    marks: BTreeMap<(u32, Box<str>), (PageKey, Mark)>,
    /// Each log with the time of its first event in the lane.
    sources: BTreeMap<SourceId, i64>,
}

/// The bars of a question while a store counts them. It is told about events by their time, and decides itself which bar they
/// belong to, and whether anybody asked for them.
pub struct Drawing<'q> {
    asked: &'q BarsRequest,
    looked: Looked,
    bars: u32,
    /// With [`BarsOf::Together`] only one, and its key is empty.
    rows: HashMap<LaneKey, Row>,
}

impl<'q> Drawing<'q> {
    /// # Errors
    /// [`StoreError::RuleChanged`], and [`StoreError::Invalid`] for a question over its limits.
    pub fn begin(asked: &'q BarsRequest, looked: Looked) -> StoreResult<Drawing<'q>> {
        let bars = asked.bars()?;
        if asked.rule != looked.rule.id {
            return Err(StoreError::RuleChanged);
        }
        let rows = match &asked.of {
            BarsOf::Each(lanes) => lanes.iter().map(|l| (l.clone(), Row::default())).collect(),
            BarsOf::Together => HashMap::from([(LaneKey::new(""), Row::default())]),
        };
        Ok(Drawing { asked, looked, bars, rows })
    }

    /// The store looked at only a part of the events.
    pub fn part(&mut self, part: Option<Part>) {
        self.looked.part = part;
    }

    /// `None`: nobody asked for this lane.
    fn row(&mut self, lane: &str) -> Option<&mut Row> {
        let key = match self.asked.of {
            BarsOf::Each(_) => lane,
            BarsOf::Together => "",
        };
        self.rows.get_mut(key)
    }

    /// Which bar this time belongs to. `None`: it lies before the first or after the last one.
    fn at(&self, ts: i64) -> Option<u32> {
        let steps = self
            .asked
            .step
            .number(ts)
            .checked_sub(self.asked.step.number(self.asked.span.from()))?;
        u32::try_from(steps).ok().filter(|at| *at < self.bars)
    }

    /// `n` events that the query matches, in the step that `ts` lies in.
    pub fn count(&mut self, lane: &str, ts: i64, level: Level, n: u64) {
        let Some(at) = self.at(ts) else { return };
        let Some(row) = self.row(lane) else { return };
        let bar = &mut row.bars.entry(at).or_default()[level.index()];
        *bar = bar.saturating_add(u32::try_from(n).unwrap_or(u32::MAX));
    }

    /// `n` marked events in the step that the `first` of them lies in.
    pub fn mark(&mut self, lane: &str, kind: &str, n: u64, first: PageKey, message: &str) {
        const MESSAGE_CHARS: usize = 240;
        let Some((ts, at)) = first.ts.and_then(|ts| Some((ts, self.at(ts)?))) else {
            return;
        };
        let Some(row) = self.row(lane) else { return };
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        let (known, mark) = row.marks.entry((at, kind.into())).or_insert_with(|| {
            let empty = Mark {
                kind: kind.into(),
                ts,
                id: first.id,
                count: 0,
                message: message.chars().take(MESSAGE_CHARS).collect(),
            };
            (first, empty)
        });
        mark.count = mark.count.saturating_add(n);
        if first < *known {
            *known = first;
            (mark.ts, mark.id) = (ts, first.id);
            mark.message = message.chars().take(MESSAGE_CHARS).collect();
        }
    }

    /// `source` has events in the lane, at any time of the query, and `first` is the time of one of them: the earliest that the
    /// store knows. A lane without a source is none.
    pub fn source(&mut self, lane: &str, source: SourceId, first: i64) {
        if let Some(row) = self.row(lane) {
            row.sources.entry(source).and_modify(|t| *t = first.min(*t)).or_insert(first);
        }
    }

    pub fn finish(self) -> BarsReply {
        let row = |lane: Option<&LaneKey>, row: &Row| LaneBars {
            lane: lane.cloned(),
            state: match (self.looked.counted(), lane) {
                (Counted::NotKnown(why), _) => BarsState::NotKnown(why),
                (Counted::Counting { looked, of }, _) => BarsState::Counting { looked, of },
                (Counted::Exact, Some(_)) if row.sources.is_empty() => BarsState::NoSuchLane,
                (Counted::Exact, _) => BarsState::Exact,
            },
            bars: row.bars.iter().map(|(at, levels)| Bar { at: *at, levels: *levels }).collect(),
            marks: marks(row),
            sources: sources(row),
        };
        let none = Row::default();
        let found = |key: &LaneKey| self.rows.get(key).unwrap_or(&none);
        let rows = match &self.asked.of {
            BarsOf::Each(lanes) => lanes.iter().map(|lane| row(Some(lane), found(lane))).collect(),
            BarsOf::Together => vec![row(None, found(&LaneKey::new("")))],
        };
        BarsReply {
            step: self.asked.step,
            from: self.asked.span.from(),
            rows,
            // Nobody keeps what changed since a version yet.
            since: None,
            version: self.looked.version,
        }
    }
}

/// The marks in the order of time.
fn marks(row: &Row) -> Bounded<Vec<Mark>> {
    let mut marks: Vec<Mark> = row.marks.values().map(|(_, mark)| mark.clone()).collect();
    marks.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.kind.cmp(&b.kind)));
    let all = marks.len() as u64;
    marks.truncate(LANE_MARKS.limit() as usize);
    Bounded::counted(marks, all, &LANE_MARKS, FieldPath::lit("marks"))
}

/// The logs that began first, by their numbers.
fn sources(row: &Row) -> Bounded<Vec<SourceId>> {
    let mut by_time: Vec<(i64, SourceId)> = row.sources.iter().map(|(id, first)| (*first, *id)).collect();
    by_time.sort_unstable();
    let mut ids: Vec<SourceId> = by_time.iter().take(LANE_SOURCES.limit() as usize).map(|(_, id)| *id).collect();
    ids.sort_unstable();
    Bounded::counted(ids, by_time.len() as u64, &LANE_SOURCES, FieldPath::lit("sources"))
}

#[cfg(test)]
mod tests {
    use super::super::timeline::Step;
    use super::*;
    use crate::batch::EventId;
    use crate::query::Query;
    use paddock_limits::{Limit, Page, Total};

    fn looked(reading_in: bool) -> Looked {
        Looked {
            rule: LaneRule::of(&["App".into()]),
            reading_in,
            part: None,
            version: DataVersion::new(3),
        }
    }

    fn head(key: &str, first: i64, last: i64, total: u64, errors: u64) -> LaneHead {
        LaneHead {
            key: LaneKey::new(key),
            first,
            last,
            total,
            matched: total,
            errors,
        }
    }

    fn ask(of: LanesOf, search: Option<&str>, order: LaneOrder, offset: u64, limit: u32) -> LanesRequest {
        LanesRequest {
            query: Query::default(),
            of,
            search: search.map(Into::into),
            order,
            page: Page {
                offset,
                limit: Limit::new(limit).unwrap(),
            },
        }
    }

    fn keys(reply: &LanesReply) -> Vec<&str> {
        reply.lanes.parts().0.iter().map(|l| l.key.as_str()).collect()
    }

    #[test]
    fn each_order_has_the_name_for_equal_lanes() {
        let lanes = || {
            vec![
                head("d", 10, 40, 5, 0),
                head("b", 20, 90, 5, 2),
                head("c", 10, 90, 9, 1),
                head("a", 30, 40, 1, 2),
            ]
        };
        for (order, wanted) in [
            (LaneOrder::Events, ["c", "b", "d", "a"]),
            (LaneOrder::Errors, ["a", "b", "c", "d"]),
            (LaneOrder::LastSeen, ["b", "c", "a", "d"]),
            (LaneOrder::FirstSeen, ["c", "d", "b", "a"]),
            (LaneOrder::Name, ["a", "b", "c", "d"]),
        ] {
            let reply = ask(LanesOf::All, None, order, 0, 10).answer(lanes(), looked(false));
            assert_eq!(keys(&reply), wanted, "{order:?}");
            assert_eq!(reply.span, Some(TimeSpan::holding(10, 90)));
        }
    }

    #[test]
    fn lane_10_001_stands_on_the_second_page_and_a_search_changes_the_list_but_not_the_number_of_all() {
        let lanes: Vec<LaneHead> = (0..10_001).map(|i| head(&format!("Lane {i:05}"), i, i, 1, 0)).collect();
        let reply = |of, search, offset| ask(of, search, LaneOrder::Name, offset, 10_000).answer(lanes.clone(), looked(false));
        let first = reply(LanesOf::All, None, 0);
        assert_eq!((first.lanes.parts().0.len(), first.all), (10_000, 10_001));
        assert_eq!(crate::limits::found(&first.lanes), Total::Exact { n: 10_001 });
        let second = reply(LanesOf::All, None, 10_000);
        assert_eq!(keys(&second), ["Lane 10000"]);
        assert!(!second.lanes.is_complete(), "it says that it is a part");
        let past = reply(LanesOf::All, None, 20_000);
        assert!(
            past.lanes.parts().0.is_empty() && !past.lanes.is_complete(),
            "never read as no lanes"
        );

        let found = reply(LanesOf::All, Some("lane 0000"), 0);
        assert_eq!(
            (found.lanes.parts().0.len(), found.all, found.lanes.is_complete()),
            (10, 10_001, true)
        );
        let pinned = reply(LanesOf::These(vec![LaneKey::new("gone"), LaneKey::new("Lane 00007")]), None, 0);
        assert_eq!((keys(&pinned), pinned.all), (vec!["Lane 00007"], 10_001));
        assert_eq!(pinned.span, first.span, "the time of the query, not of the pinned lanes");
    }

    #[test]
    fn without_lanes_there_is_no_time_and_while_reading_in_no_number_is_called_right() {
        let none = ask(LanesOf::All, None, LaneOrder::Name, 0, 1).answer(Vec::new(), looked(true));
        assert_eq!((none.span, none.all), (None, 0));
        assert!(matches!(none.counted, Counted::NotKnown(why) if why.contains("being read in")));
        let one = ask(LanesOf::All, None, LaneOrder::Name, 0, 1).answer(vec![head("a", 1, 1, 1, 0)], looked(false));
        assert_eq!(one.counted, Counted::Exact);
    }

    #[test]
    fn a_rule_has_another_number_for_other_columns_or_another_order_of_them() {
        let id = |columns: &[&str]| LaneRule::of(&columns.iter().map(|c| c.to_string()).collect::<Vec<_>>()).id;
        assert_eq!(id(&["a", "b"]), id(&["a", "b"]));
        for other in [&["b", "a"][..], &["a"], &["ab"], &[]] {
            assert_ne!(id(&["a", "b"]), id(other), "{other:?}");
        }
    }

    /// 1.5 s to 3.2 s in steps of a second: bars 1, 2 and 3 s.
    fn bars(of: BarsOf) -> BarsRequest {
        BarsRequest {
            query: Query::default(),
            of,
            rule: looked(false).rule.id,
            step: Step::new(1_000).unwrap(),
            span: TimeSpan::holding(1_500, 3_200),
            since: None,
            always_show_lifecycle: false,
        }
    }

    fn key(ts: i64, id: u64) -> PageKey {
        PageKey {
            ts: Some(ts),
            source: SourceId(0),
            ordinal: id,
            id: EventId::new(id).unwrap(),
        }
    }

    #[test]
    fn bars_are_whole_and_stand_where_the_answer_says() {
        let asked = bars(BarsOf::Each(vec![LaneKey::new("a"), LaneKey::new("none"), LaneKey::new("a")]));
        let mut d = Drawing::begin(&asked, looked(false)).unwrap();
        d.source("a", SourceId(4), 0);
        for (ts, lane) in [(999, "a"), (1_000, "a"), (3_999, "a"), (4_000, "a"), (i64::MIN, "a"), (2_000, "b")] {
            d.count(lane, ts, Level::Error, 2);
        }
        let reply = d.finish();
        let times: Vec<TimeSpan> = reply.rows[0].bars.iter().map(|b| reply.span(&reply.rows[0], b)).collect();
        let second = |n: i64| TimeSpan::new(n * 1_000, (n + 1) * 1_000).unwrap();
        assert_eq!(
            times,
            [second(1), second(3)],
            "also what lies outside of the range, when its step is asked for"
        );
        assert_eq!(reply.rows[0].bars[0].levels, [0, 0, 0, 0, 2, 0]);
        assert_eq!((&reply.rows[1].state, reply.rows[1].bars.len()), (&BarsState::NoSuchLane, 0));
        assert_eq!(reply.rows[2], reply.rows[0], "a lane that is asked for twice has two rows");
        assert_eq!(reply.since, None);
    }

    #[test]
    fn a_mark_is_the_first_of_its_kind_in_its_step() {
        let asked = bars(BarsOf::Together);
        let mut d = Drawing::begin(&asked, looked(false)).unwrap();
        d.mark("a", "start", 1, key(1_700, 7), "second");
        d.mark("b", "start", 2, key(1_600, 5), &"first".repeat(100));
        d.mark("b", "stop", 1, key(1_650, 6), "stop");
        d.mark("b", "start", 1, key(2_000, 9), "another step");
        d.mark("b", "start", 1, key(9_000, 10), "nobody asked");
        let reply = d.finish();
        assert_eq!((&reply.rows[0].lane, &reply.rows[0].state), (&None, &BarsState::Exact));
        let found: Vec<(&str, i64, u64, u32, usize)> = reply.rows[0]
            .marks
            .parts()
            .0
            .iter()
            .map(|m| (&*m.kind, m.ts, m.id.get(), m.count, m.message.len()))
            .collect();
        assert_eq!(
            found,
            [("start", 1_600, 5, 3, 240), ("stop", 1_650, 6, 1, 4), ("start", 2_000, 9, 1, 12)]
        );
    }

    #[test]
    fn marks_and_logs_over_their_limits_say_how_many_there_are() {
        let asked = BarsRequest {
            step: Step::new(1).unwrap(),
            span: TimeSpan::holding(0, 3_999),
            ..bars(BarsOf::Together)
        };
        let marks = |kinds: &[&str], sources: u32| {
            let mut d = Drawing::begin(&asked, looked(false)).unwrap();
            for (n, kind) in (0..4_000).flat_map(|n| kinds.iter().map(move |k| (n, k))) {
                d.mark("a", kind, 1, key(n, n as u64), "");
            }
            for n in 0..sources {
                // The one with the highest number began first.
                d.source("a", SourceId(n), -i64::from(n));
            }
            d.finish().rows.remove(0)
        };
        let whole = marks(&["start"], 16);
        assert!(whole.marks.is_complete() && whole.sources.is_complete());
        let cut = marks(&["start", "stop"], 17);
        assert_eq!(cut.marks.parts().0.len(), 4_000);
        assert_eq!(crate::limits::found(&cut.marks), Total::Exact { n: 8_000 });
        assert_eq!(
            cut.sources.parts().0.first(),
            Some(&SourceId(1)),
            "the log that began last is left out"
        );
        assert_eq!(crate::limits::found(&cut.sources), Total::Exact { n: 17 });
    }

    #[test]
    fn bars_of_another_rule_are_refused_and_bars_while_reading_in_are_not_called_right() {
        let other = BarsRequest {
            rule: 1,
            ..bars(BarsOf::Together)
        };
        assert_eq!(Drawing::begin(&other, looked(false)).err(), Some(StoreError::RuleChanged));
        let asked = bars(BarsOf::Each(vec![LaneKey::new("a")]));
        let reply = Drawing::begin(&asked, looked(true)).unwrap().finish();
        assert!(matches!(reply.rows[0].state, BarsState::NotKnown(_)), "the lane can still come");
    }
}
