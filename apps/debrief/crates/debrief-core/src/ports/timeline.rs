//! The timeline as two questions (roadmap 2047; findings 1931 and 1932): which lanes there are ([`LanesRequest`]) and the bars of
//! some of them ([`BarsRequest`]). All lanes come in pages from the engine, with search and order (family ADR 0018, amendment
//! of 27 October 2026).
//!
//! **Beside the old form until commit 6b:** the stores still answer [`crate::api::TimelineRequest`].

use super::page::{required, DataVersion};
use super::{StoreError, StoreResult};
use crate::batch::{EventId, SourceId};
use crate::query::Query;
use paddock_limits::{Bounded, Page};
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
    /// The whole time of the query.
    pub from: i64,
    pub to: i64,
    pub rule: LaneRule,
    /// Whether the numbers of the lanes are right.
    pub counted: Counted,
    pub version: DataVersion,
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
    /// for (1 s, 10 s, 1 min, 10 min, 1 h).
    pub const ALL: [Step; 32] = [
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
    pub from: i64,
    pub to: i64,
    /// The version that the caller's picture has: only what changed after it is needed.
    pub since: Option<DataVersion>,
    /// Show starts and stops also where the filter hides them.
    pub always_show_lifecycle: bool,
}

impl BarsRequest {
    /// How many bars a lane can have: one for each step that begins at `from` or later and not after `to`.
    ///
    /// # Errors
    /// [`StoreError::Invalid`] when the range ends before it begins, or for more than [`MAX_BARS`] bars or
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
        if self.to < self.from {
            return Err(StoreError::Invalid(format!(
                "the time range ends ({}) before it begins ({})",
                self.to, self.from
            )));
        }
        let bars = self.to.abs_diff(self.from) / self.step.ms() + 1;
        match u32::try_from(bars) {
            Ok(n) if bars <= MAX_BARS => Ok(n),
            _ => Err(StoreError::Invalid(format!(
                "a lane can have at most {MAX_BARS} bars, and this range has {bars}; choose a larger step or a shorter range"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct BarsReply {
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
    pub sources: Bounded<Vec<SourceId>>,
}

/// How far the bars of one lane can be trusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BarsState {
    Exact,
    /// Counted in this larger step, because the asked one isn't there.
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

/// How many events of each level one step has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bar {
    /// How many steps after [`BarsReply::from`].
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
    use paddock_limits::Limit;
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

    fn bars(lanes: usize, step: u64, from: i64, to: i64) -> StoreResult<u32> {
        BarsRequest {
            query: Query::default(),
            of: BarsOf::Each(vec![LaneKey::new("a"); lanes]),
            rule: 1,
            step: Step::new(step).unwrap(),
            from,
            to,
            since: None,
            always_show_lifecycle: false,
        }
        .bars()
    }

    #[test]
    fn a_question_over_the_limit_of_the_bars_is_refused() {
        assert_eq!(bars(200, 1_000, 0, 0), Ok(1));
        assert_eq!(bars(1, 1_000, -1_000, 999), Ok(2));
        assert_eq!(bars(1, 1_000, 0, 3_999_999), Ok(4_000));
        let refused = [
            (1, 1_000, 0, 4_000_000, "at most 4000 bars, and this range has 4001"),
            (1, 1, i64::MIN, i64::MAX - 1, "at most 4000 bars"),
            (1, 1, 5, 4, "ends (4) before it begins (5)"),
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
