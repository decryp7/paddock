//! Pages of events: two questions that can't be mixed up (roadmap 2047; finding 1930).
//!
//! - [`PageQuery`] through [`ScreenPages`]: for the list on screen. It answers quickly, also when it is not finished, and says
//!   where it stopped ([`PageReply::stopped`]).
//! - [`ReadQuery`] through [`Query::read`](super::Query::read): for every reader in the program. It never stops early.
//!   What it doesn't know is an error, never an empty answer.
//!
//! Both stores place a page with the same arithmetic: [`PageQuery::sought`], then [`PageQuery::cutout`].
//!
//! [`ScreenPages`] isn't part of [`Store`](super::Store), so a reader that holds a `&dyn Store` can't ask the first question.

use super::lanes::Part;
use super::{EventView, StoreError, StoreResult, MAX_PAGE_ROWS};
use crate::batch::{EventId, SourceId};
use crate::query::Query;
use crate::time_span::TimeSpan;
use paddock_limits::Total;
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Ordering;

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

/// Events that come earlier than these are counted to find a page's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Earlier {
    /// Earlier than this time; an event without a time never is.
    Than(i64),
    /// Before this key in the order of all events.
    ThanKey(PageKey),
}

impl Earlier {
    pub fn holds(self, event: &PageKey) -> bool {
        match self {
            Earlier::Than(t) => event.ts.is_some_and(|ts| ts < t),
            Earlier::ThanKey(key) => *event < key,
        }
    }
}

/// What a store counts among the events that match, from the earliest to the latest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Standing {
    pub total: u64,
    /// Those that are [`Earlier`] than [`PageQuery::sought`] said (0 when it said nothing).
    pub earlier: u64,
    /// Whether the event with exactly the sought key is one of them.
    pub own: bool,
}

/// Which rows a page has, counted from 0 in the order on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cutout {
    pub from: u64,
    pub to: u64,
    /// This one of them isn't sent: the one who asks has it.
    pub skip: Option<u64>,
    pub anchor: Option<Anchored>,
}

impl PageQuery {
    /// What to count to find the anchor. `key_of` looks an event up, whether the filter shows it or not.
    ///
    /// # Errors
    /// [`StoreError::EventGone`], and what `key_of` ends with.
    pub fn sought(&self, key_of: impl FnOnce(EventId) -> StoreResult<Option<PageKey>>) -> StoreResult<Option<Earlier>> {
        Ok(match self.anchor {
            PageAnchor::Start | PageAnchor::End | PageAnchor::Position(_) => None,
            // With the newest first, the rows at this time stand below the later ones.
            PageAnchor::Time(t) => Some(Earlier::Than(if self.descending { t.saturating_add(1) } else { t })),
            PageAnchor::Key(key) => Some(Earlier::ThanKey(key)),
            PageAnchor::Event(id) => Some(Earlier::ThanKey(key_of(id)?.ok_or(StoreError::EventGone(id))?)),
        })
    }

    /// The rows of the page, from what the store counted.
    pub fn cutout(&self, s: Standing) -> Cutout {
        enum Place {
            Row(u64),
            /// Between two rows: so many stand above it.
            Gap(u64),
            /// At a row that isn't sent.
            Beside(u64),
        }
        let above = match self.descending {
            true => s.total.saturating_sub(s.earlier + u64::from(s.own)),
            false => s.earlier,
        };
        let last = s.total.checked_sub(1);
        let place = match (self.anchor, last) {
            (_, None) => Place::Gap(0),
            (PageAnchor::Start, Some(_)) => Place::Row(0),
            (PageAnchor::End, Some(last)) => Place::Row(last),
            (PageAnchor::Position(n), Some(last)) if n <= last => Place::Row(n),
            (PageAnchor::Position(_), Some(last)) => Place::Gap(last + 1),
            (PageAnchor::Time(_), Some(last)) => Place::Row(above.min(last)),
            (PageAnchor::Event(_), Some(_)) if s.own => Place::Row(above),
            (PageAnchor::Key(_), Some(_)) if s.own => Place::Beside(above),
            (PageAnchor::Event(_) | PageAnchor::Key(_), Some(_)) => Place::Gap(above),
        };
        let (at, below) = match place {
            Place::Row(n) | Place::Beside(n) => (n, n + 1),
            Place::Gap(n) => (n, n),
        };
        let from = at.saturating_sub(u64::from(self.before));
        // No more than the limit of a page: a place in it fits.
        let index = u32::try_from(at - from).unwrap_or(u32::MAX);
        Cutout {
            from,
            to: (below + u64::from(self.after)).min(s.total),
            skip: matches!(place, Place::Beside(_)).then_some(at),
            anchor: match (place, self.anchor) {
                (Place::Row(_), _) => Some(Anchored::Found(index)),
                (Place::Gap(_), PageAnchor::Event(_)) => Some(Anchored::Hidden(index)),
                (Place::Gap(_) | Place::Beside(_), _) => None,
            },
        }
    }
}

impl Cutout {
    /// The places of the rows, from the top of the page to its end, counted from the earliest event.
    pub fn places(self, total: u64, descending: bool) -> impl Iterator<Item = u64> {
        (self.from..self.to)
            .filter(move |n| self.skip != Some(*n))
            .map(move |n| if descending { total - 1 - n } else { n })
    }
}

/// A page as a store found it: [`ReadReply`] and [`PageReply`] are made from it.
pub struct Look {
    pub rows: Vec<EventView>,
    pub place: Placed,
    pub matches: Total,
    /// Logs were being read in meanwhile.
    pub reading_in: bool,
    pub version: DataVersion,
}

/// How a store found the rows of a page.
pub enum Placed {
    /// It knows the place of each event that matches.
    Cut(Cutout),
    /// It read from the anchor on, in the order of the events.
    Walked(Walked),
}

pub struct Walked {
    /// How many rows the page has.
    pub rows: u64,
    pub anchor: Option<Anchored>,
    pub stopped: Stopped,
    /// How many events were looked at so far to count all that match. `None`: nobody counts them.
    pub counting: Option<Part>,
}

impl Look {
    /// The answer to [`Query::read`](super::Query::read).
    ///
    /// # Errors
    /// [`StoreError::Busy`] when rows of the page are missing: the logs changed between counting and reading.
    /// [`StoreError::Engine`] when the store stopped before it had them.
    pub fn read(self) -> StoreResult<ReadReply> {
        let (rows, anchor) = match &self.place {
            Placed::Cut(cut) => (cut.to.saturating_sub(cut.from) - u64::from(cut.skip.is_some()), cut.anchor),
            Placed::Walked(walked) if walked.stopped.nowhere() => (walked.rows, walked.anchor),
            Placed::Walked(_) => return Err(StoreError::Engine("the events were not read to the end of the page".into())),
        };
        if rows != self.rows.len() as u64 {
            return Err(StoreError::Busy("the logs changed while they were read; ask again".into()));
        }
        Ok(ReadReply {
            rows: self.rows,
            anchor,
            matches: self.matches,
            reading_in: self.reading_in,
            version: self.version,
        })
    }

    /// Whether the bar of the list goes by the time of all logs, because not every place is known.
    pub fn by_time(&self) -> bool {
        self.reading_in || !matches!((&self.place, self.matches), (Placed::Cut(_), Total::Exact { .. }))
    }

    /// The answer to [`ScreenPages::page`]. `span` is the time of all logs, for a bar that goes [by time](Self::by_time).
    pub fn screen(self, span: Option<TimeSpan>) -> PageReply {
        let at_least = |total| match total {
            Total::Exact { n } => Total::AtLeast { n },
            other => other,
        };
        let found = |total| match total {
            Total::Exact { n } | Total::AtLeast { n } => n,
            Total::Unknown => 0,
        };
        let scroll = match (&self.place, self.matches) {
            (Placed::Cut(_), Total::Exact { n }) if !self.reading_in => ScrollModel::Position { total: n },
            (Placed::Walked(Walked { counting: Some(part), .. }), total) if !self.reading_in => ScrollModel::Counting {
                span,
                found: found(total),
                looked: part.looked,
                of: part.of,
            },
            (_, total) => ScrollModel::Time {
                span,
                total: at_least(total),
            },
        };
        let (first, anchor, stopped) = match self.place {
            Placed::Cut(cut) => (Some(cut.from + u64::from(cut.skip == Some(cut.from))), cut.anchor, Stopped::NOWHERE),
            Placed::Walked(walked) => (None, walked.anchor, walked.stopped),
        };
        PageReply {
            first: first.filter(|_| matches!(scroll, ScrollModel::Position { .. }) && !self.rows.is_empty()),
            rows: self.rows,
            anchor,
            stopped,
            scroll,
            version: self.version,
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
        self.stopped.nowhere()
    }
}

/// Where reading ended before that side of the page was full, because the time was over: a place **right behind the last event
/// that was looked at**, whether that fits the filter or not. No event needs to stand there. To go on, ask with [`PageAnchor::Key`] of it; the answer begins with the
/// next event. `None`: that side is as full as it can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    #[serde(deserialize_with = "required")]
    pub above: Option<PageKey>,
    #[serde(deserialize_with = "required")]
    pub below: Option<PageKey>,
}

impl Stopped {
    pub const NOWHERE: Stopped = Stopped { above: None, below: None };

    /// Whether both sides are as full as they can be.
    pub fn nowhere(&self) -> bool {
        *self == Stopped::NOWHERE
    }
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

impl ReadQuery {
    /// The first `rows` events of `query` (one when it is 0), and how many there are.
    pub fn first(query: Query, rows: usize) -> ReadQuery {
        ReadQuery {
            page: PageQuery {
                query,
                anchor: PageAnchor::Start,
                before: 0,
                // A number that doesn't fit is over the limit of a page, and the store says so.
                after: u32::try_from(rows.saturating_sub(1)).unwrap_or(u32::MAX),
                descending: false,
            },
            count: Count::All,
        }
    }

    /// The newest event first.
    pub fn newest_first(mut self) -> ReadQuery {
        self.page.descending = true;
        self
    }

    /// Only the rows matter: nothing is counted for the number of events.
    pub fn rows_only(mut self) -> ReadQuery {
        self.count = Count::RowsOnly;
        self
    }

    /// The same number of rows from this place on.
    pub fn from_place(mut self, place: u64) -> ReadQuery {
        self.page.anchor = PageAnchor::Position(place);
        self
    }

    /// The same number of rows after `last`.
    pub fn after(mut self, last: PageKey) -> ReadQuery {
        // The anchor of the first page was a row of it; a key is none.
        if !matches!(self.page.anchor, PageAnchor::Key(_)) {
            self.page.after = self.page.after.saturating_add(1);
        }
        self.page.anchor = PageAnchor::Key(last);
        self
    }
}

/// How far to count the events that match. A store may count further than this and say so in [`ReadReply::matches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Count {
    /// Only the rows: reading ends when the page is full.
    RowsOnly,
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
    /// The answer that has every event that matches, for a stand-in of the store.
    pub fn whole(rows: Vec<EventView>) -> ReadReply {
        ReadReply {
            matches: Total::Exact { n: rows.len() as u64 },
            rows,
            anchor: None,
            reading_in: false,
            version: DataVersion::new(1),
        }
    }

    /// How many events match in what is read in so far.
    ///
    /// # Errors
    /// [`StoreError::Engine`] when they weren't counted, which a question with [`Count::All`] never gets.
    pub fn counted(&self) -> StoreResult<usize> {
        match self.matches {
            Total::Exact { n } => Ok(usize::try_from(n).unwrap_or(usize::MAX)),
            Total::AtLeast { .. } | Total::Unknown => Err(StoreError::Engine("the events were not counted to their end".into())),
        }
    }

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

    /// Six events: four at the times 10, 20, 20 and 30, and two without a time. Each row: what is asked, in which order, the
    /// numbers of the events on the page and where the anchor stands.
    #[test]
    fn a_page_begins_at_its_anchor_in_both_orders() {
        let all: Vec<PageKey> = [Some(10), Some(20), Some(20), Some(30), None, None]
            .into_iter()
            .zip(0..)
            .map(|(ts, n)| key(ts, 1, n, n))
            .collect();
        let hidden = key(Some(20), 1, 9, 9);
        let (found, hid) = (|n| Some(Anchored::Found(n)), |n| Some(Anchored::Hidden(n)));
        let event = |n: u64| PageAnchor::Event(EventId::new(n).unwrap());
        let rows: [(PageAnchor, bool, &[u64], Option<Anchored>); 20] = [
            (PageAnchor::Start, false, &[0, 1, 2], found(0)),
            (PageAnchor::Start, true, &[5, 4, 3], found(0)),
            (PageAnchor::End, false, &[4, 5], found(1)),
            (PageAnchor::End, true, &[1, 0], found(1)),
            (PageAnchor::Position(3), false, &[2, 3, 4, 5], found(1)),
            (PageAnchor::Position(3), true, &[3, 2, 1, 0], found(1)),
            (PageAnchor::Position(6), false, &[5], None),
            (PageAnchor::Key(all[2]), false, &[1, 3, 4], None),
            (PageAnchor::Key(all[2]), true, &[3, 1, 0], None),
            (PageAnchor::Key(hidden), false, &[2, 3, 4], None),
            (event(2), false, &[1, 2, 3, 4], found(1)),
            (event(2), true, &[3, 2, 1, 0], found(1)),
            (event(0), false, &[0, 1, 2], found(0)),
            (event(9), false, &[2, 3, 4], hid(1)),
            (event(9), true, &[3, 2, 1], hid(1)),
            (PageAnchor::Time(20), false, &[0, 1, 2, 3], found(1)),
            (PageAnchor::Time(20), true, &[3, 2, 1, 0], found(1)),
            (PageAnchor::Time(31), false, &[3, 4, 5], found(1)),
            (PageAnchor::Time(5), true, &[1, 0], found(1)),
            (PageAnchor::Time(5), false, &[0, 1, 2], found(0)),
        ];
        let ask = |anchor, descending, among: &[PageKey]| {
            let page = PageQuery {
                query: Query::default(),
                anchor,
                before: 1,
                after: 2,
                descending,
            };
            let sought = page
                .sought(|id| Ok(all.iter().chain([&hidden]).find(|k| k.id == id).copied()))
                .unwrap();
            let own = |earlier| matches!(earlier, Earlier::ThanKey(k) if among.contains(&k));
            let cut = page.cutout(Standing {
                total: among.len() as u64,
                earlier: sought.map_or(0, |e| among.iter().filter(|k| e.holds(k)).count() as u64),
                own: sought.is_some_and(own),
            });
            (cut.places(among.len() as u64, descending).collect::<Vec<_>>(), cut.anchor)
        };
        for (anchor, descending, numbers, place) in rows {
            let expected = (numbers.to_vec(), place);
            assert_eq!(ask(anchor, descending, &all), expected, "{anchor:?}, newest first: {descending}");
        }
        // No event fits the filter: no row, and only an event that is hidden has a place.
        for (anchor, place) in [
            (PageAnchor::Start, None),
            (PageAnchor::End, None),
            (PageAnchor::Time(1), None),
            (event(9), hid(0)),
        ] {
            assert_eq!(ask(anchor, false, &[]), (vec![], place), "{anchor:?}");
        }
    }

    #[test]
    fn a_reader_goes_on_with_as_many_rows_as_the_first_page_had() {
        let first = ReadQuery::first(Query::default(), 200);
        assert_eq!(first.page.rows_asked(), Ok(200));
        let next = first.after(key(Some(1), 1, 1, 1));
        assert_eq!((next.page.anchor, next.page.after), (PageAnchor::Key(key(Some(1), 1, 1, 1)), 200));
        let third = next.after(key(Some(2), 1, 1, 2));
        assert_eq!((third.page.anchor, third.page.after), (PageAnchor::Key(key(Some(2), 1, 1, 2)), 200));
        assert!(ReadQuery::first(Query::default(), usize::MAX).page.rows_asked().is_err());
    }

    #[test]
    fn a_page_with_missing_rows_is_an_error_for_a_reader() {
        let look = |to| Look {
            rows: Vec::new(),
            place: Placed::Cut(Cutout {
                from: 3,
                to,
                skip: Some(3),
                anchor: None,
            }),
            matches: Total::Exact { n: 9 },
            reading_in: false,
            version: DataVersion::new(1),
        };
        assert!(look(4).read().is_ok(), "the row at 3 isn't sent");
        assert!(matches!(look(5).read(), Err(StoreError::Busy(_))));
    }

    fn walked(stopped: Stopped, counting: Option<Part>, matches: Total) -> Look {
        Look {
            rows: Vec::new(),
            place: Placed::Walked(Walked {
                rows: 0,
                anchor: None,
                stopped,
                counting,
            }),
            matches,
            reading_in: false,
            version: DataVersion::new(1),
        }
    }

    #[test]
    fn a_reading_that_stopped_is_an_error_for_a_reader_and_goes_on_for_the_screen() {
        let below = Stopped {
            below: Some(key(Some(1), 1, 1, 1)),
            ..Stopped::NOWHERE
        };
        assert!(matches!(walked(below, None, Total::Unknown).read(), Err(StoreError::Engine(_))));
        assert!(walked(Stopped::NOWHERE, None, Total::Unknown).read().is_ok());
        let page = walked(below, Some(Part { looked: 30, of: 90 }), Total::AtLeast { n: 2 }).screen(None);
        assert!(!page.finished() && page.first.is_none());
        let counting = ScrollModel::Counting {
            span: None,
            found: 2,
            looked: 30,
            of: 90,
        };
        assert_eq!(page.scroll, counting);
        // Whoever read only a page doesn't know how many there are.
        let page = walked(Stopped::NOWHERE, None, Total::Exact { n: 2 }).screen(None);
        let total = Total::AtLeast { n: 2 };
        assert_eq!(page.scroll, ScrollModel::Time { span: None, total });
    }

    #[test]
    fn a_page_that_should_begin_at_an_event_that_is_gone_is_an_error() {
        let page = PageQuery {
            query: Query::default(),
            anchor: PageAnchor::Event(EventId::from(7)),
            before: 0,
            after: 0,
            descending: false,
        };
        assert_eq!(page.sought(|_| Ok(None)), Err(StoreError::EventGone(EventId::from(7))));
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
