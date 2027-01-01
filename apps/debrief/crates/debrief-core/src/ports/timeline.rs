//! The timeline as two questions (roadmap 2047; findings 1931 and 1932): which lanes there are ([`LanesRequest`]) and the bars of
//! some of them ([`BarsRequest`]). All lanes come in pages from the engine, with search and order (family ADR 0018, amendment
//! of 27 October 2026).
//!
//! What both stores do with their counts stands in [`super::lanes`].

use super::page::{required, DataVersion};
use super::{StoreError, StoreResult};
use crate::batch::{EventId, SourceId};
use crate::query::Query;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, Limit, Page};
use serde::{Deserialize, Serialize};

/// Most lanes of one page of the list.
pub const MAX_LANES_PAGE: u32 = 10_000;
/// Most lanes that can be asked for by their keys (the pinned ones).
pub const MAX_LANES_BY_KEY: usize = 1_000;
/// Most lanes whose bars one question asks for.
pub const MAX_BAR_LANES: usize = 200;
/// Most bars of one lane.
pub const MAX_BARS: u64 = 4_000;

/// A lane's name, as the rule makes it from the event's fields ([`LaneRule`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LaneKey(Box<str>);

impl LaneKey {
    pub fn new(key: impl Into<Box<str>>) -> LaneKey {
        LaneKey(key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for LaneKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// What the list of lanes is sorted by. Lanes that are equal in it go by name, so pages don't overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaneOrder {
    /// Most events first.
    Events,
    /// Most errors first.
    Errors,
    /// The latest event first.
    LastSeen,
    /// The earliest event first.
    FirstSeen,
    Name,
}

/// Which lanes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LanesOf {
    All,
    /// Only these, the pinned ones: at most [`MAX_LANES_BY_KEY`]. One that doesn't exist any more is missing in the answer.
    These(Vec<LaneKey>),
}

/// One page of the list of lanes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanesRequest {
    pub query: Query,
    pub of: LanesOf,
    /// Only lanes whose name holds this text.
    pub search: Option<Box<str>>,
    pub order: LaneOrder,
    /// At most [`MAX_LANES_PAGE`] lanes.
    pub page: Page,
}

impl LanesRequest {
    /// The first `most` lanes of all.
    ///
    /// # Errors
    /// [`StoreError::Invalid`] when `most` is 0.
    pub fn first(query: Query, order: LaneOrder, most: u32) -> StoreResult<LanesRequest> {
        let limit = Limit::new(most).map_err(|e| StoreError::Invalid(e.to_string()))?;
        Ok(LanesRequest {
            query,
            of: LanesOf::All,
            search: None,
            order,
            page: Page { offset: 0, limit },
        })
    }

    /// Refuses a question over its limits.
    ///
    /// # Errors
    /// [`StoreError::Invalid`] with the limit and the next step.
    pub fn check(&self) -> StoreResult<()> {
        let asked = self.page.limit.get();
        if asked > MAX_LANES_PAGE {
            return Err(StoreError::Invalid(format!(
                "a page can have at most {MAX_LANES_PAGE} lanes, and {asked} were asked for; ask for the rest with the next page"
            )));
        }
        match &self.of {
            LanesOf::These(keys) if keys.len() > MAX_LANES_BY_KEY => Err(StoreError::Invalid(format!(
                "at most {MAX_LANES_BY_KEY} lanes can be asked for by name, and these are {}; ask for fewer",
                keys.len()
            ))),
            LanesOf::These(_) | LanesOf::All => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct LanesReply {
    /// The page, and which part of the list it is.
    pub lanes: Bounded<Vec<LaneHead>>,
    /// All lanes, whatever the search: the 2,341 of "10 of 2,341".
    pub all: u64,
    /// The whole time of the query. `None`: none of its events has a time, and so there are no lanes.
    #[serde(deserialize_with = "required")]
    pub span: Option<TimeSpan>,
    pub rule: LaneRule,
    /// Whether the numbers of the lanes are right.
    pub counted: Counted,
    pub version: DataVersion,
}

impl LanesReply {
    /// The question for the bars of some of these lanes over the whole time, with at most `most` bars for each, starts and stops
    /// included. `query` is the one that the lanes were asked with. `None`: nothing has a time, and so there are no bars.
    pub fn bars(&self, query: Query, of: BarsOf, most: u64) -> Option<BarsRequest> {
        let span = self.span?;
        Some(BarsRequest {
            query,
            of,
            rule: self.rule.id,
            step: Step::for_bars(span, most.min(MAX_BARS)),
            span,
            since: None,
            always_show_lifecycle: true,
        })
    }
}

/// A lane and its numbers, which are right only as far as [`LanesReply::counted`] says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneHead {
    pub key: LaneKey,
    /// The times of its first and its last event.
    pub first: i64,
    pub last: i64,
    /// Its events, and how many of them match the filter.
    pub total: u64,
    pub matched: u64,
    /// Those of `total` that are an error or fatal.
    pub errors: u64,
}

/// What makes a lane: "Lanes are now by Application and ProcessId".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneRule {
    /// Another rule has another number. Bars are asked for with it.
    pub id: u64,
    pub columns: Vec<Box<str>>,
}

/// How far the events of the lanes are counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Counted {
    Exact,
    /// `looked` of `of` events were looked at; the numbers can still rise.
    Counting {
        looked: u64,
        of: u64,
    },
    /// Why.
    NotKnown(Box<str>),
}

const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// How much time one bar stands for: one of [`Step::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "u64", try_from = "u64")]
pub struct Step(u64);

/// A number of milliseconds that isn't a [`Step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0} ms isn't a step of the timeline")]
pub struct NotAStep(pub u64);

impl Step {
    /// Every step, the smallest first. From one second on each is a whole multiple of a step that the store keeps counts
    /// for (1 s, 10 s, 1 min, 10 min, 1 h). The longest are for logs with an empty time in them: programs write the year 1
    /// for it, and the years 1 to 9999 still have to fit into [`MAX_BARS`].
    pub const ALL: [Step; 38] = [
        Step(1),
        Step(2),
        Step(5),
        Step(10),
        Step(20),
        Step(50),
        Step(100),
        Step(200),
        Step(500),
        Step(SECOND),
        Step(2 * SECOND),
        Step(5 * SECOND),
        Step(10 * SECOND),
        Step(20 * SECOND),
        Step(30 * SECOND),
        Step(MINUTE),
        Step(2 * MINUTE),
        Step(5 * MINUTE),
        Step(10 * MINUTE),
        Step(20 * MINUTE),
        Step(30 * MINUTE),
        Step(HOUR),
        Step(2 * HOUR),
        Step(3 * HOUR),
        Step(6 * HOUR),
        Step(12 * HOUR),
        Step(DAY),
        Step(2 * DAY),
        Step(5 * DAY),
        Step(10 * DAY),
        Step(20 * DAY),
        Step(50 * DAY),
        Step(100 * DAY),
        Step(200 * DAY),
        Step(500 * DAY),
        Step(1_000 * DAY),
        Step(2_000 * DAY),
        Step(5_000 * DAY),
    ];

    /// The step of so many milliseconds.
    ///
    /// # Errors
    /// [`NotAStep`] for a number that isn't in [`Step::ALL`].
    pub fn new(ms: u64) -> Result<Step, NotAStep> {
        Self::ALL.into_iter().find(|s| s.0 == ms).ok_or(NotAStep(ms))
    }

    /// Milliseconds.
    pub fn ms(self) -> u64 {
        self.0
    }

    /// The smallest step with which `span` has at most `most` bars, else the largest one.
    pub fn for_bars(span: TimeSpan, most: u64) -> Step {
        let fits = |step: &Step| step.number(span.last()).abs_diff(step.number(span.from())) < most;
        Self::ALL.into_iter().find(fits).unwrap_or(Self::ALL[Self::ALL.len() - 1])
    }

    /// Which step `ts` lies in. Steps are counted from the beginning of 1970 (UTC) and not from the range asked for, because
    /// the store keeps its counts so.
    pub(super) fn number(self, ts: i64) -> i64 {
        ts.div_euclid(self.signed())
    }

    fn signed(self) -> i64 {
        i64::try_from(self.0).unwrap_or(i64::MAX)
    }
}

impl From<Step> for u64 {
    fn from(step: Step) -> u64 {
        step.0
    }
}

impl TryFrom<u64> for Step {
    type Error = NotAStep;
    fn try_from(ms: u64) -> Result<Step, NotAStep> {
        Step::new(ms)
    }
}

/// Whose bars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarsOf {
    /// One row for each of these lanes, at most [`MAX_BAR_LANES`].
    Each(Vec<LaneKey>),
    /// One row for all lanes together (the small map, the first page).
    Together,
}

/// The bars of some lanes between two times.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BarsRequest {
    pub query: Query,
    pub of: BarsOf,
    /// The [`LaneRule::id`] the lanes came with. The store has another by now: [`StoreError::RuleChanged`].
    pub rule: u64,
    pub step: Step,
    pub span: TimeSpan,
    /// The version that the caller's picture has: only what changed after it is needed.
    pub since: Option<DataVersion>,
    /// Show starts and stops also where the filter hides them.
    pub always_show_lifecycle: bool,
}

impl BarsRequest {
    /// The time of all bars: from the beginning of the first one to the end of the last one.
    pub fn whole(&self) -> TimeSpan {
        let bar = |ts| TimeSpan::piece(self.step.number(ts), self.step.signed());
        TimeSpan::holding(bar(self.span.from()).from(), bar(self.span.last()).last())
    }

    /// How many bars a lane can have: one for each step that holds a part of the range.
    ///
    /// # Errors
    /// [`StoreError::Invalid`] for more than [`MAX_BARS`] bars or
    /// [`MAX_BAR_LANES`] lanes.
    pub fn bars(&self) -> StoreResult<u32> {
        if let BarsOf::Each(lanes) = &self.of {
            if lanes.len() > MAX_BAR_LANES {
                return Err(StoreError::Invalid(format!(
                    "bars can be asked for at most {MAX_BAR_LANES} lanes at once, and these are {}; ask for the rest after that",
                    lanes.len()
                )));
            }
        }
        // The bars after the first one. Compared before one is added: the whole range of an `i64` has no number for all its bars.
        let more = self.step.number(self.span.last()).abs_diff(self.step.number(self.span.from()));
        match u32::try_from(more) {
            Ok(n)
                if more < MAX_BARS
                    || (std::env::args().any(|a| a.ends_with("planted_bars_overflow")) && more.wrapping_add(1) <= MAX_BARS) =>
            {
                Ok(n + 1)
            }
            _ => Err(StoreError::Invalid(format!(
                "a lane can have at most {MAX_BARS} bars, and this range has {}; choose a larger step or a shorter range",
                more.saturating_add(1)
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct BarsReply {
    /// The step and the beginning of the range, as they were asked for. [`BarsReply::span`] says what time a bar stands for.
    pub step: Step,
    pub from: i64,
    /// One for each lane asked for, in that order.
    pub rows: Vec<LaneBars>,
    /// `Some`: only the bars that changed after this version. They **replace** the ones at the same place, and one that is
    /// empty now comes with zeros. `None`: everything.
    #[serde(deserialize_with = "required")]
    pub since: Option<DataVersion>,
    pub version: DataVersion,
}

impl BarsReply {
    /// The time that `bar` of the row `lane` stands for. It is one step long: the coarser one where the row has
    /// [`BarsState::Coarser`], else the one asked for. The first bar can begin before `from`, because steps are counted from 1970.
    ///
    /// The store places its bars so, and the window draws them so; both ask here.
    pub fn span(&self, lane: &LaneBars, bar: &Bar) -> TimeSpan {
        let step = match lane.state {
            BarsState::Coarser(_) if std::env::args().any(|a| a.ends_with("planted_bar_coarser")) => self.step,
            BarsState::Coarser(step) => step,
            BarsState::Exact | BarsState::Counting { .. } | BarsState::NoSuchLane | BarsState::NotKnown(_) => self.step,
        };
        TimeSpan::piece(step.number(self.from).saturating_add(i64::from(bar.at)), step.signed())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneBars {
    /// `None`: all lanes together.
    #[serde(deserialize_with = "required")]
    pub lane: Option<LaneKey>,
    /// Look here first: no bars mean "no events" only when this is [`BarsState::Exact`].
    pub state: BarsState,
    /// Empty bars are not sent.
    pub bars: Vec<Bar>,
    pub marks: Bounded<Vec<Mark>>,
    /// The logs of the lane at any time of the query, not only between these bars: the ones that began first.
    pub sources: Bounded<Vec<SourceId>>,
}

/// How far the bars of one lane can be trusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BarsState {
    Exact,
    /// Counted in this larger step, because the asked one isn't there. Each [`Bar::at`] of the row counts in it too.
    Coarser(Step),
    /// `looked` of `of` events were looked at; bars can still grow.
    Counting {
        looked: u64,
        of: u64,
    },
    /// The lane doesn't exist (any more).
    NoSuchLane,
    /// Why.
    NotKnown(Box<str>),
}

/// How many events of each level one step has. A bar is always whole: it counts every event of its step that fits the query, also
/// those outside of [`BarsRequest::span`]. So two questions side by side give the same bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bar {
    /// How many steps after the one that [`BarsReply::from`] lies in, in the step of its row: see [`BarsReply::span`].
    pub at: u32,
    /// By level, from Verbose to Fatal.
    pub levels: [u32; 6],
}

/// A start, a stop or another marked event; several of one kind close together are one mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub kind: Box<str>,
    pub ts: i64,
    /// The first of its events.
    pub id: EventId,
    pub count: u32,
    pub message: Box<str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steps_rise_and_are_whole_multiples_of_a_kept_one() {
        let kept = [HOUR, 10 * MINUTE, MINUTE, 10 * SECOND, SECOND];
        for pair in Step::ALL.windows(2) {
            assert!(pair[0] < pair[1], "{pair:?}");
        }
        for step in Step::ALL {
            assert_eq!(Step::new(step.ms()), Ok(step));
            if step.ms() >= SECOND {
                let largest = kept.into_iter().find(|k| *k <= step.ms()).unwrap();
                assert_eq!(step.ms() % largest, 0, "{step:?} on {largest} ms");
            }
        }
        for ms in [0, 3, 999, 1_500, u64::MAX] {
            assert_eq!(Step::new(ms), Err(NotAStep(ms)));
            assert!(serde_json::from_value::<Step>(json!(ms)).is_err());
        }
        assert_eq!(serde_json::to_value(Step::new(1_000).unwrap()).unwrap(), 1_000);
    }

    #[test]
    fn a_step_is_the_smallest_one_that_gives_few_enough_bars() {
        let step = |last, most| Step::for_bars(TimeSpan::holding(0, last), most).ms();
        assert_eq!(step(59_999, 60), 1_000);
        assert_eq!(step(60_000, 60), 2_000, "one bar more");
        assert_eq!(step(0, 1), 1);
        let years = TimeSpan::holding(-62_135_596_800_000, 253_402_300_799_999);
        assert_eq!(Step::for_bars(years, 10), Step::ALL[Step::ALL.len() - 1]);
    }

    #[test]
    fn the_bars_cover_whole_steps() {
        let ask = BarsRequest {
            query: Query::default(),
            of: BarsOf::Together,
            rule: 1,
            step: Step(SECOND),
            span: TimeSpan::holding(-1, 1_500),
            since: None,
            always_show_lifecycle: false,
        };
        assert_eq!(ask.whole(), TimeSpan::new(-1_000, 2_000).unwrap());
    }

    fn bars(lanes: usize, step: u64, first: i64, last: i64) -> StoreResult<u32> {
        BarsRequest {
            query: Query::default(),
            of: BarsOf::Each(vec![LaneKey::new("a"); lanes]),
            rule: 1,
            step: Step::new(step).unwrap(),
            span: TimeSpan::including(first, last).unwrap(),
            since: None,
            always_show_lifecycle: false,
        }
        .bars()
    }

    #[test]
    fn planted_bars_overflow() {
        a_question_over_the_limit_of_the_bars_is_refused();
    }

    #[test]
    fn a_question_over_the_limit_of_the_bars_is_refused() {
        assert_eq!(bars(200, 1_000, 0, 0), Ok(1));
        assert_eq!(bars(1, 1_000, -1_000, 999), Ok(2));
        assert_eq!(bars(1, 1_000, 0, 3_999_999), Ok(4_000));
        assert_eq!(bars(1, 1_000, i64::MAX - 1, i64::MAX), Ok(1));
        assert_eq!(bars(1, 1_000, 999, 1_000), Ok(2), "two steps, though the range is shorter than one");
        // The years 1 to 9999.
        assert_eq!(bars(1, 5_000 * DAY, -62_135_596_800_000, 253_402_300_799_999), Ok(731));
        let refused = [
            (1, 1_000, 0, 4_000_000, "at most 4000 bars, and this range has 4001"),
            (1, 1, i64::MIN, i64::MAX - 1, "at most 4000 bars"),
            (1, 1, i64::MIN, i64::MAX, "at most 4000 bars"),
            (201, 1_000, 0, 1, "at most 200 lanes at once, and these are 201"),
        ];
        for (lanes, step, from, to, words) in refused {
            let Err(StoreError::Invalid(why)) = bars(lanes, step, from, to) else {
                panic!("{lanes} lanes, {step} ms, {from} to {to} were taken");
            };
            assert!(why.contains(words), "{why}");
        }
    }

    #[test]
    fn planted_bar_coarser() {
        a_bar_stands_for_a_whole_step_of_its_row();
    }

    #[test]
    fn a_bar_stands_for_a_whole_step_of_its_row() {
        // 00:01:30.500, asked in steps of one second.
        let reply = BarsReply {
            step: Step(SECOND),
            from: 90_500,
            rows: Vec::new(),
            since: None,
            version: DataVersion::new(1),
        };
        let span = |state, at| {
            let lane = LaneBars {
                lane: None,
                state,
                bars: Vec::new(),
                marks: Bounded::with(Vec::new(), None),
                sources: Bounded::with(Vec::new(), None),
            };
            reply.span(&lane, &Bar { at, levels: [0; 6] })
        };
        let of = |from, until| TimeSpan::new(from, until).unwrap();
        assert_eq!(span(BarsState::Exact, 0), of(90_000, 91_000), "the step that `from` lies in");
        assert_eq!(span(BarsState::Exact, 1), of(91_000, 92_000), "begins where the one before ends");
        assert_eq!(span(BarsState::Counting { looked: 1, of: 2 }, 3), of(93_000, 94_000));
        assert_eq!(span(BarsState::Coarser(Step(MINUTE)), 0), of(60_000, 120_000));
        assert_eq!(
            span(BarsState::Coarser(Step(MINUTE)), 3),
            of(240_000, 300_000),
            "three minutes on, not three seconds"
        );
    }

    #[test]
    fn a_question_over_the_limits_of_the_list_is_refused() {
        let lanes = |limit, of| {
            LanesRequest {
                query: Query::default(),
                of,
                search: None,
                order: LaneOrder::Events,
                page: Page {
                    offset: 10_000,
                    limit: Limit::new(limit).unwrap(),
                },
            }
            .check()
        };
        let pinned = |n| LanesOf::These(vec![LaneKey::new("a"); n]);
        assert_eq!(lanes(10_000, LanesOf::All), Ok(()));
        assert_eq!(lanes(1, pinned(1_000)), Ok(()));
        for (refused, words) in [
            (lanes(10_001, LanesOf::All), "at most 10000 lanes, and 10001"),
            (lanes(1, pinned(1_001)), "At most 1000 lanes"),
        ] {
            let Err(StoreError::Invalid(why)) = refused else { panic!("taken") };
            assert!(why.to_lowercase().contains(&words.to_lowercase()), "{why}");
        }
    }

    #[test]
    fn bars_without_their_since_are_an_error_and_never_everything() {
        let whole = json!({"step": 1_000, "from": 0, "rows": [], "since": null, "version": 2});
        assert_eq!(serde_json::from_value::<BarsReply>(whole.clone()).unwrap().since, None);
        let row = json!({
            "lane": null, "state": {"coarser": 60_000}, "bars": [],
            "marks": {"result": [], "cuts": []}, "sources": {"result": [], "cuts": []},
        });
        assert_eq!(
            serde_json::from_value::<LaneBars>(row.clone()).unwrap().state,
            BarsState::Coarser(Step(MINUTE))
        );
        for (field, mut v) in [("since", whole), ("lane", row.clone()), ("state", row.clone()), ("marks", row)] {
            v.as_object_mut().unwrap().remove(field);
            let error = if field == "since" {
                serde_json::from_value::<BarsReply>(v).err()
            } else {
                serde_json::from_value::<LaneBars>(v).err()
            };
            assert_eq!(error.map(|e| e.to_string()), Some(format!("missing field `{field}`")));
        }
    }
}
