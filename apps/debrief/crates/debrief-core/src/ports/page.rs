//! Pages of events: two questions that can't be mixed up (roadmap 2047; finding 1930).
//!
//! - [`PageQuery`] through [`ScreenPages`]: for the list on screen. It answers quickly, also when it is not finished, and says
//!   where it stopped ([`PageReply::stopped`]).
//! - [`ReadQuery`] through [`Query::read`](super::Query::read): for every reader in the program. It never stops early.
//!   What it doesn't know is an error, never an empty answer.
//!
//! [`ScreenPages`] isn't part of [`Store`](super::Store), so a reader that holds a `&dyn Store` can't ask the first question.
//!
//! **Beside the old forms until commit 6b:** [`super::PageQuery`] and [`super::PageReply`] are still what the stores answer.

use super::{EventView, StoreError, StoreResult, MAX_PAGE_ROWS};
use crate::batch::{EventId, SourceId};
use crate::query::Query;
use crate::time_span::TimeSpan;
use paddock_limits::Total;
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Ordering;
use std::num::NonZeroU64;

/// Reads a field whose `null` has a meaning of its own ("it did not stop", "everything was sent"). Serde would take a field
/// that is missing for `null`; here it is an error.
pub(crate) fn required<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

/// An event's place in the order of all events: time, source, number in the source, id. Events without a time come last.
/// A key keeps its place when its event is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageKey {
    /// Milliseconds since 1970, or `None` for an event without a time.
    #[serde(deserialize_with = "required")]
    pub ts: Option<i64>,
    pub source: SourceId,
    /// See [`crate::ordinal::OrdinalKind`].
    pub ordinal: u64,
    pub id: EventId,
}

impl Ord for PageKey {
    fn cmp(&self, other: &Self) -> Ordering {
        let parts = |k: &PageKey| (k.ts.is_none(), k.ts, k.source, k.ordinal, k.id);
        parts(self).cmp(&parts(other))
    }
}

impl PartialOrd for PageKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Where a page begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageAnchor {
    /// The first row on screen.
    Start,
    /// The last row on screen.
    End,
    /// Beside this key. Its own row is **not** sent: the one who asks has it. So "the next 200" is the last row's key and
    /// `after: 200`.
    Key(PageKey),
    /// At this event, whose row is sent. An event that doesn't exist any more is [`StoreError::EventGone`].
    Event(EventId),
    /// At this place, counted from 0 in the order on screen; the row is sent. [`StoreError::PlaceNotKnown`] when the store
    /// doesn't know the places.
    Position(u64),
    /// At the first row on screen that is at this time or past it; past the end, the last row.
    Time(i64),
}

/// Which page: the rows around an anchor. `before` and `after` go by what is on screen (above and below), whether the newest or
/// the oldest event comes first. The anchor's own row isn't counted in either.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageQuery {
    pub query: Query,
    pub anchor: PageAnchor,
    pub before: u32,
    pub after: u32,
    /// The newest event first.
    pub descending: bool,
}

impl PageQuery {
    /// The most rows this page can have: `before`, `after` and the anchor's own.
    ///
    /// # Errors
    /// [`StoreError::Invalid`] when `before` and `after` are more than [`MAX_PAGE_ROWS`] together. It isn't made smaller
    /// without a word, because a short page reads as "there are no more rows".
    pub fn rows_asked(&self) -> StoreResult<usize> {
        let asked = u64::from(self.before) + u64::from(self.after);
        match usize::try_from(asked) {
            Ok(n) if n <= MAX_PAGE_ROWS => Ok(n + 1),
            _ => Err(StoreError::Invalid(format!(
                "a page can have at most {MAX_PAGE_ROWS} rows, and {asked} were asked for; ask for the rest with the next page"
            ))),
        }
    }
}

/// Where the anchor stands in the rows of an answer. An answer has none of these (`None`) when there was no row to begin at:
/// the anchor was a key, or no event fits the filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Anchored {
    /// The anchor's row is `rows[n]`.
    Found(u32),
    /// The event exists, but the filter hides it. `n` rows stand above its place, so `rows[n]` is the first one below it. When
    /// none stands below it, `n` is `rows.len()`, and there is no `rows[n]`.
    Hidden(u32),
}

/// The version of the store's data. It is on disk, so it goes on after a restart; the store's counter in memory begins at 0
/// again and is never used here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DataVersion(u64);

impl DataVersion {
    pub fn new(version: u64) -> DataVersion {
        DataVersion(version)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// The answer for the list on screen. It may be unfinished: `rows` that are empty mean "nothing there" only when
/// [`PageReply::finished`] says so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct PageReply {
    pub rows: Vec<EventView>,
    /// The place of the first row, when places are known.
    #[serde(deserialize_with = "required")]
    pub first: Option<u64>,
    #[serde(deserialize_with = "required")]
    pub anchor: Option<Anchored>,
    pub stopped: Stopped,
    pub scroll: ScrollModel,
    pub version: DataVersion,
}

impl PageReply {
    /// Whether the reading ended by itself on both sides, not because the time was over.
    pub fn finished(&self) -> bool {
        self.stopped.above.is_none() && self.stopped.below.is_none()
    }
}

/// Where reading ended before that side of the page was full, because the time was over: the key of the **last event that was
/// looked at**, whether it fits the filter or not. To go on, ask with [`PageAnchor::Key`] of it; the answer begins with the
/// next event. `None`: that side is as full as it can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    #[serde(deserialize_with = "required")]
    pub above: Option<PageKey>,
    #[serde(deserialize_with = "required")]
    pub below: Option<PageKey>,
}

/// What the scroll bar can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ScrollModel {
    /// Every place is known.
    Position { total: u64 },
    /// The bar goes by time. `None`: no event has a time, and the bar has only one place.
    Time {
        #[serde(deserialize_with = "required")]
        span: Option<TimeSpan>,
        total: Total,
    },
    /// The bar goes by time, as in `Time`, while the store still counts: `found` events fit so far, and `looked` of `of` were looked at.
    Counting {
        #[serde(deserialize_with = "required")]
        span: Option<TimeSpan>,
        found: u64,
        looked: u64,
        of: u64,
    },
}

/// The pages of the list on screen. Only the window's own handle on the store gives it.
pub trait ScreenPages: Send + Sync {
    /// One page. It may stop when its time is over, and says where.
    fn page(&self, req: &PageQuery) -> StoreResult<PageReply>;
}

/// The question of a reader in the program.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadQuery {
    pub page: PageQuery,
    pub count: Count,
}

/// How far to count the events that match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Count {
    /// Only the rows: reading ends when the page is full.
    RowsOnly,
    /// Until so many are found.
    UpTo(NonZeroU64),
    /// All of them.
    All,
}

/// The answer to a reader in the program. There is no "stopped early" in it: a reading that couldn't end is an error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct ReadReply {
    pub rows: Vec<EventView>,
    #[serde(deserialize_with = "required")]
    pub anchor: Option<Anchored>,
    /// [`Total::Exact`]: everything was looked at. [`Total::AtLeast`]: the reading ended because it was enough.
    pub matches: Total,
    /// Logs are still being read in, so "all" isn't all yet.
    pub reading_in: bool,
    pub version: DataVersion,
}

impl ReadReply {
    /// How many events match in all the logs, when that is known: everything was looked at and nothing is being read in.
    pub fn all_matches(&self) -> Option<u64> {
        match self.matches {
            Total::Exact { n } if !self.reading_in => Some(n),
            Total::Exact { .. } | Total::AtLeast { .. } | Total::Unknown => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn key(ts: Option<i64>, source: u32, ordinal: u64, id: u64) -> PageKey {
        PageKey {
            ts,
            source: SourceId(source),
            ordinal,
            id: EventId::new(id).unwrap(),
        }
    }

    #[test]
    fn keys_go_by_time_source_number_and_id_and_events_without_a_time_come_last() {
        let in_order = [
            key(Some(-5), 9, 9, 9),
            key(Some(1), 0, 7, 9),
            // One source and one record number twice (an event log that was emptied): the id decides.
            key(Some(1), 1, 7, 3),
            key(Some(1), 1, 7, 4),
            key(Some(1), 1, 4_294_967_296, 2),
            key(Some(2), 0, 0, 0),
            key(None, 0, 1, 1),
            key(None, 0, 2, 0),
        ];
        let mut mixed = in_order;
        mixed.reverse();
        mixed.sort();
        assert_eq!(mixed, in_order);
    }

    #[test]
    fn a_page_over_the_limit_is_refused_and_not_cut() {
        let ask = |before, after| {
            PageQuery {
                query: Query::default(),
                anchor: PageAnchor::Start,
                before,
                after,
                descending: false,
            }
            .rows_asked()
        };
        assert_eq!(ask(0, 0), Ok(1), "the anchor's own row");
        assert_eq!(ask(2_000, 3_000), Ok(5_001));
        for (before, after) in [(2_001, 3_000), (0, u32::MAX), (u32::MAX, u32::MAX)] {
            let Err(StoreError::Invalid(why)) = ask(before, after) else {
                panic!("{before} and {after} were taken");
            };
            assert!(why.contains("at most 5000 rows") && why.contains("next page"), "{why}");
        }
    }

    /// Every field of the answer, its `null`s included.
    fn page_reply() -> Value {
        let k = json!({"ts": null, "source": 1, "ordinal": 7, "id": 9_007_199_254_740_991_u64});
        json!({
            "rows": [],
            "first": null,
            "anchor": null,
            "stopped": {"above": null, "below": k},
            "scroll": {"counting": {"span": {"from": 1, "until": 2}, "found": 12, "looked": 34, "of": 100}},
            "version": 3,
        })
    }

    #[test]
    fn no_rows_are_nothing_there_only_when_the_reading_ended() {
        let stopped: PageReply = serde_json::from_value(page_reply()).unwrap();
        assert!(stopped.rows.is_empty() && !stopped.finished());
        assert_eq!(stopped.stopped.below, Some(key(None, 1, 7, (1 << 53) - 1)));
        for side in ["above", "below"] {
            let mut v = page_reply();
            v["stopped"] = json!({"above": null, "below": null});
            assert!(serde_json::from_value::<PageReply>(v.clone()).unwrap().finished());
            v["stopped"][side] = page_reply()["stopped"]["below"].clone();
            assert!(!serde_json::from_value::<PageReply>(v).unwrap().finished(), "stopped {side}");
        }
    }

    /// Takes each field out, one at a time, and wants an error that names it.
    fn no_field_may_be_missing<T: serde::de::DeserializeOwned>(whole: &Value) {
        assert!(serde_json::from_value::<T>(whole.clone()).is_ok());
        let fields: Vec<String> = whole.as_object().unwrap().keys().cloned().collect();
        for field in fields {
            let mut v = whole.clone();
            v.as_object_mut().unwrap().remove(&field);
            let error = serde_json::from_value::<T>(v).err().map(|e| e.to_string());
            assert_eq!(error, Some(format!("missing field `{field}`")));
        }
    }

    #[test]
    fn an_answer_with_a_field_missing_is_an_error_and_never_did_not_stop() {
        no_field_may_be_missing::<PageReply>(&page_reply());
        no_field_may_be_missing::<Stopped>(&page_reply()["stopped"]);
        no_field_may_be_missing::<PageKey>(&page_reply()["stopped"]["below"]);
        no_field_may_be_missing::<ReadReply>(&json!({
            "rows": [], "anchor": null, "matches": {"kind": "exact", "n": 0}, "readingIn": false, "version": 1,
        }));
    }

    #[test]
    fn all_matches_are_known_only_after_everything_was_looked_at() {
        let reply = |matches, reading_in| ReadReply {
            rows: vec![],
            anchor: None,
            matches,
            reading_in,
            version: DataVersion::new(1),
        };
        assert_eq!(reply(Total::Exact { n: 0 }, false).all_matches(), Some(0));
        assert_eq!(reply(Total::Exact { n: 7 }, false).all_matches(), Some(7));
        assert_eq!(reply(Total::Exact { n: 0 }, true).all_matches(), None);
        assert_eq!(reply(Total::AtLeast { n: 7 }, false).all_matches(), None);
        assert_eq!(reply(Total::Unknown, false).all_matches(), None);
    }

    #[test]
    fn an_event_gives_its_key() {
        let mut view = crate::ports::dto::tests::view();
        view.ordinal = 4_294_967_296;
        assert_eq!(view.key(), key(None, 2, 4_294_967_296, 1));
    }

    /// Whether `T` gives the pages of the list on screen: the method of the type itself is taken only where its bound holds.
    struct Probe<T: ?Sized>(std::marker::PhantomData<T>);
    trait Otherwise {
        fn has_screen_pages(&self) -> bool {
            false
        }
    }
    impl<T: ?Sized> Otherwise for Probe<T> {}
    impl<T: ScreenPages + ?Sized> Probe<T> {
        fn has_screen_pages(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_reader_with_a_store_can_not_ask_for_a_page_of_the_screen() {
        use std::marker::PhantomData;
        assert!(Probe::<dyn ScreenPages>(PhantomData).has_screen_pages());
        assert!(!Probe::<dyn crate::ports::Store>(PhantomData).has_screen_pages());
        assert!(!Probe::<dyn crate::ports::Query>(PhantomData).has_screen_pages());
    }
}
