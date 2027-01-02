//! Both stores place a page alike: the same events for the same anchor, with and without a filter, in both orders.

use crate::common;

use common::{test_options, TempDir};
use debrief_core::model::Level;
use debrief_core::ports::page::{Anchored, Count, PageAnchor, ScreenPages, ScrollModel};
use debrief_core::ports::{EventView, Filter, Ingest, PageKey, PageQuery, Query, ReadQuery, ScreenStore, StoreError, Total, MAX_PAGE_ROWS};
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{PluginRegistry, Profile, Workspace};
use debrief_store_duck::DuckStore;

/// Nine events: two at one time, one of them in the other log, and lines without a time.
fn stores(tag: &str) -> (TempDir, DuckStore, WorkspaceStore) {
    let dir = TempDir::new(tag);
    let logs = dir.0.join("logs");
    std::fs::create_dir(&logs).unwrap();
    let at = |s: u32, level: &str, message: &str| format!("2026-10-14 10:00:{s:02}.000 +00:00 [{level}] {message}\n");
    let a = [
        at(1, "INF", "a1"),
        at(2, "ERR", "a2"),
        at(2, "INF", "a3"),
        at(5, "ERR", "a4"),
        at(7, "INF", "a5"),
    ]
    .concat();
    let b = [at(2, "ERR", "b1"), at(3, "INF", "b2"), at(5, "INF", "b3"), at(9, "ERR", "b4")].concat();
    std::fs::write(logs.join("a-20261014.log"), a).unwrap();
    std::fs::write(logs.join("b-20261014.log"), b).unwrap();
    let profile = Profile::default_profile();
    let duck = DuckStore::create_with(&dir.0.join("store"), profile.clone(), PluginRegistry::new(), test_options()).unwrap();
    duck.open(std::slice::from_ref(&logs)).unwrap().wait().unwrap();
    let ws = WorkspaceStore::new(Workspace::new(profile).unwrap());
    ws.open(&[logs]).unwrap().wait().unwrap();
    (dir, duck, ws)
}

fn filters() -> Vec<(&'static str, Filter)> {
    let ql = |ql: &str| Filter {
        ql: ql.into(),
        ..Filter::default()
    };
    vec![
        ("all", Filter::default()),
        ("errors", ql("@level = Error")),
        ("nothing", ql("@message = \"nowhere\"")),
    ]
}

fn rows(store: &dyn ScreenStore) -> Vec<EventView> {
    store.read(&ReadQuery::first(Filter::default(), 100)).unwrap().rows
}

fn names(rows: &[EventView]) -> Vec<&str> {
    rows.iter().map(|r| r.message.as_str()).collect()
}

/// The anchors at each event, by its name, and some that no event stands at.
fn anchors(store: &dyn ScreenStore) -> Vec<(String, PageAnchor)> {
    let mut out = vec![
        ("start".to_string(), PageAnchor::Start),
        ("end".to_string(), PageAnchor::End),
        ("past the end".to_string(), PageAnchor::Position(99)),
    ];
    for (n, e) in rows(store).iter().enumerate() {
        let ts = e.ts.unwrap();
        out.push((format!("place {n}"), PageAnchor::Position(n as u64)));
        out.push((format!("event {}", e.message), PageAnchor::Event(e.id)));
        out.push((format!("key {}", e.message), PageAnchor::Key(e.key())));
        // The key of an event that is gone keeps its place.
        let gone = PageKey {
            ordinal: u64::MAX,
            ..e.key()
        };
        out.push((format!("gone after {}", e.message), PageAnchor::Key(gone)));
        for (what, t) in [("before", ts - 1), ("at", ts), ("after", ts + 1)] {
            out.push((format!("time {what} {}", e.message), PageAnchor::Time(t)));
        }
    }
    out
}

#[test]
fn planted_event_twice() {
    both_stores_place_every_anchor_alike();
}

#[test]
fn both_stores_place_every_anchor_alike() {
    let (_dir, duck, ws) = stores("pages");
    assert_eq!(names(&rows(&duck)), ["a1", "a2", "a3", "b1", "b2", "a4", "b3", "a5", "b4"]);
    let (duck_anchors, ws_anchors) = (anchors(&duck), anchors(&ws));
    let mut compared = 0;
    for (filter, query) in filters() {
        until_counted(&duck, &query);
        let all = ws.read_all(&query);
        for ((what, d), (same, w)) in duck_anchors.iter().zip(&ws_anchors) {
            assert_eq!(what, same);
            for (before, after) in [(0, 0), (0, 3), (2, 1), (20, 20)] {
                for descending in [false, true] {
                    let ask = |anchor: PageAnchor| PageQuery {
                        query: query.clone(),
                        anchor,
                        before,
                        after,
                        descending,
                    };
                    let case = format!("{filter}, {what}, {before} before, {after} after, newest first: {descending}");
                    let count = Count::All;
                    let dr = duck.read_page(ask(*d), count);
                    let wr = ws.read_page(ask(*w), count);
                    assert_eq!(
                        (names(&dr.rows), dr.anchor, dr.matches),
                        (names(&wr.rows), wr.anchor, wr.matches),
                        "{case}"
                    );
                    assert_eq!(dr.matches, Total::Exact { n: all.len() as u64 }, "{case}");
                    if let Some(Anchored::Found(n)) = dr.anchor {
                        assert!((n as usize) < dr.rows.len(), "{case}");
                    }
                    // Without a count the rows are the same ones.
                    let few = duck.read_page(ask(*d), Count::RowsOnly);
                    assert_eq!((names(&few.rows), few.anchor), (names(&dr.rows), dr.anchor), "{case}, rows only");
                    if let Total::Exact { n } = few.matches {
                        assert_eq!(n, all.len() as u64, "{case}, rows only");
                    }
                    // The list on screen shows the same rows, and where they stand.
                    let (ds, ws_) = (duck.page(&ask(*d)).unwrap(), ws.page(&ask(*w)).unwrap());
                    assert!(ds.finished());
                    assert_eq!(
                        (names(&ds.rows), ds.anchor, ds.first),
                        (names(&ws_.rows), ws_.anchor, ws_.first),
                        "{case}, screen"
                    );
                    assert_eq!(ds.scroll, ScrollModel::Position { total: all.len() as u64 });
                    if let (Some(first), PageAnchor::Event(_) | PageAnchor::Position(_)) = (ds.first, d) {
                        let mut order = all.clone();
                        if descending {
                            order.reverse();
                        }
                        assert_eq!(ds.rows[0].message, order[first as usize], "{case}, screen");
                    }
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 3 * duck_anchors.len() * 4 * 2);
}

trait Ask {
    fn read_page(&self, page: PageQuery, count: Count) -> debrief_core::ports::ReadReply;
    fn read_all(&self, query: &Filter) -> Vec<String>;
}

impl<S: Query> Ask for S {
    fn read_page(&self, page: PageQuery, count: Count) -> debrief_core::ports::ReadReply {
        Query::read(self, &ReadQuery { page, count }).unwrap()
    }
    fn read_all(&self, query: &Filter) -> Vec<String> {
        let all = Query::read(self, &ReadQuery::first(query.clone(), 100)).unwrap();
        all.rows.into_iter().map(|r| r.message).collect()
    }
}

/// A reader that goes on with the last key gets each event once, and knows when he has enough.
#[test]
fn a_reader_goes_through_all_pages_and_gets_each_event_once() {
    let (_dir, duck, _ws) = stores("pages-on");
    for (filter, query) in filters() {
        for newest_first in [false, true] {
            let mut next = ReadQuery::first(query.clone(), 2).rows_only();
            let mut expected = duck.read_all(&query);
            if newest_first {
                next = next.newest_first();
                expected.reverse();
            }
            let mut got = Vec::new();
            loop {
                let page = duck.read(&next).unwrap();
                got.extend(page.rows.iter().map(|r| r.message.clone()));
                match page.rows.last() {
                    Some(last) if page.rows.len() == 2 => next = next.after(last.key()),
                    _ => break,
                }
            }
            assert_eq!(got, expected, "{filter}, newest first: {newest_first}");
        }
    }
}

#[test]
fn a_page_at_a_lost_event_and_a_page_that_is_too_big_are_refused_by_both_stores() {
    let (_dir, duck, ws) = stores("pages-refused");
    let gone = debrief_core::batch::EventId::new(1 << 40).unwrap();
    for store in [&duck as &dyn ScreenStore, &ws] {
        let mut ask = ReadQuery::first(Filter::default(), 1);
        ask.page.anchor = PageAnchor::Event(gone);
        assert_eq!(store.read(&ask).unwrap_err(), StoreError::EventGone(gone));
        assert_eq!(store.page(&ask.page).unwrap_err(), StoreError::EventGone(gone));
        let big = ReadQuery::first(Filter::default(), MAX_PAGE_ROWS + 2);
        assert!(matches!(store.read(&big), Err(StoreError::Invalid(_))));
    }
}

/// One event a second in two logs, one after the other; `word` says which ones have the word.
fn long_logs(tag: &str, events: u32, word: impl Fn(u32) -> bool) -> (TempDir, DuckStore) {
    let dir = TempDir::new(tag);
    let logs = dir.0.join("logs");
    std::fs::create_dir(&logs).unwrap();
    let line = |n: u32| {
        let (day, second) = (1 + n / 86_400, n % 86_400);
        let (hour, minute) = (second / 3_600, second / 60 % 60);
        let text = if word(n) { "needle" } else { "hay" };
        format!(
            "2026-10-{day:02} {hour:02}:{minute:02}:{:02}.000 +00:00 [INF] {text} {n}\n",
            second % 60
        )
    };
    for (name, from, to) in [("a", 0, events / 2), ("b", events / 2, events)] {
        std::fs::write(logs.join(format!("{name}-20261001.log")), (from..to).map(line).collect::<String>()).unwrap();
    }
    let store = DuckStore::create_with(
        &dir.0.join("store"),
        Profile::default_profile(),
        PluginRegistry::new(),
        test_options(),
    )
    .unwrap();
    for log in ["a-20261001.log", "b-20261001.log"] {
        store.open(&[logs.join(log)]).unwrap().wait().unwrap();
    }
    (dir, store)
}

fn needle() -> Filter {
    Filter {
        text: "needle".into(),
        ..Filter::default()
    }
}

/// Asks until the list knows its places. Each answer gets further.
fn until_counted(store: &DuckStore, query: &Filter) {
    let ask = PageQuery {
        query: query.clone(),
        ..screen(PageAnchor::Start, 0, 0)
    };
    let mut looked_before = None;
    loop {
        match store.page(&ask).unwrap().scroll {
            ScrollModel::Position { .. } => return,
            ScrollModel::Counting { looked, of, .. } => {
                assert!(Some(looked) > looked_before && looked < of, "{looked} of {of}");
                looked_before = Some(looked);
            }
            other => panic!("{other:?}"),
        }
    }
}

fn screen(anchor: PageAnchor, before: u32, after: u32) -> PageQuery {
    PageQuery {
        query: needle(),
        anchor,
        before,
        after,
        descending: false,
    }
}

#[test]
fn once_counted_the_last_page_reads_no_more_than_the_first() {
    let (_dir, store) = long_logs("pages-last", 4_000, |n| n % 2 == 0);
    until_counted(&store, &needle());
    let looked = |anchor, before, after| {
        let so_far = store.events_looked_at();
        let page = store.page(&screen(anchor, before, after)).unwrap();
        (names(&page.rows).join(", "), page.first, store.events_looked_at() - so_far)
    };
    assert_eq!(looked(PageAnchor::Start, 0, 2), ("needle 0, needle 2, needle 4".into(), Some(0), 3));
    assert_eq!(
        looked(PageAnchor::Position(1_000), 1, 1),
        ("needle 1998, needle 2000, needle 2002".into(), Some(999), 3)
    );
    assert_eq!(
        looked(PageAnchor::End, 2, 0),
        ("needle 3994, needle 3996, needle 3998".into(), Some(1_997), 3)
    );
}

/// How much one answer counts depends on the machine. What it says doesn't: the places are right, or they aren't known yet.
#[test]
fn a_count_that_is_held_after_each_segment_ends_with_the_same_places() {
    let (_dir, store) = long_logs("pages-held", 4_000, |n| n % 2 == 0);
    let all = store.read_all(&needle());
    assert_eq!(all.len(), 100, "a page of what looks at every event");
    store.set_time_to_count(std::time::Duration::ZERO);
    let at = |place: usize| store.page(&screen(PageAnchor::Position(place as u64), 0, 0));
    assert_eq!(at(50).unwrap_err(), StoreError::PlaceNotKnown, "one of two logs is counted");
    until_counted(&store, &needle());
    for (place, expected) in all.iter().enumerate() {
        let page = at(place).unwrap();
        assert_eq!((page.first, names(&page.rows)), (Some(place as u64), vec![expected.as_str()]));
    }
}

#[test]
fn a_list_that_is_not_counted_yet_says_where_it_stopped_and_goes_on_there() {
    let hits = [70_000, 130_001, 169_999];
    let (_dir, store) = long_logs("pages-stopped", 170_000, |n| hits.contains(&n));
    store.set_time_to_count(std::time::Duration::ZERO);
    let (mut found, mut anchor, mut stops) = (Vec::new(), PageAnchor::Start, 0);
    for answer in 0.. {
        assert!(answer < 20, "each answer gets further");
        let page = store.page(&screen(anchor, 0, 9)).unwrap();
        found.extend(page.rows.iter().map(|row| row.message.clone()));
        let Some(stopped) = page.stopped.below else { break };
        assert!(!page.finished(), "it never says that this is everything");
        stops += 1;
        anchor = PageAnchor::Key(stopped);
    }
    assert!(stops > 0, "the first answer came before everything was read");
    assert_eq!(found, hits.map(|n| format!("needle {n}")));
    // Whoever waits gets them at once.
    for count in [Count::RowsOnly, Count::All] {
        let page = store.read_page(screen(PageAnchor::Start, 0, 9), count);
        assert_eq!((names(&page.rows).len(), page.matches), (3, Total::Exact { n: 3 }));
    }
}

#[test]
fn planted_untimed_searched() {
    events_without_a_time_stand_at_the_end_on_every_way_to_a_page();
}

#[test]
fn planted_untimed_lost() {
    events_without_a_time_stand_at_the_end_on_every_way_to_a_page();
}

#[test]
fn planted_untimed_any_level() {
    events_without_a_time_stand_at_the_end_on_every_way_to_a_page();
}

#[test]
fn events_without_a_time_stand_at_the_end_on_every_way_to_a_page() {
    let dir = TempDir::new("pages-untimed");
    let logs = dir.0.join("logs");
    std::fs::create_dir(&logs).unwrap();
    for (name, second) in [("a", 1), ("b", 2)] {
        // Text before the first event of a file is an event of its own, and nobody knows its time.
        let text = format!(
            "needle before {name}\n2026-10-14 10:00:0{second}.000 +00:00 [INF] needle {name}1\n\
             2026-10-14 10:00:05.000 +00:00 [INF] needle {name}2\n2026-10-14 10:00:06.000 +00:00 [INF] hay\n"
        );
        std::fs::write(logs.join(format!("{name}-20261014.log")), text).unwrap();
    }
    let store = DuckStore::create_with(
        &dir.0.join("store"),
        Profile::default_profile(),
        PluginRegistry::new(),
        test_options(),
    )
    .unwrap();
    store.open(&[logs]).unwrap().wait().unwrap();
    let mut all = ReadQuery::first(needle(), 100);
    all.count = Count::All;
    let all = store.read(&all).unwrap().rows;
    assert_eq!(all.len(), 6);
    assert_eq!(
        all.iter().map(|row| row.ts.is_none()).collect::<Vec<_>>(),
        [false, false, false, false, true, true]
    );
    until_counted(&store, &needle());
    // They are counted with the others, and not looked for again for each page (finding 2637).
    let so_far = store.events_looked_at();
    let first = store.page(&screen(PageAnchor::Start, 0, 1)).unwrap();
    assert_eq!(first.scroll, ScrollModel::Position { total: 6 });
    assert_eq!(store.events_looked_at() - so_far, 2);
    // The counts of the store itself know their level (that of information).
    let mut totals = Vec::new();
    for levels in [vec![], vec![Level::Information], vec![Level::Error]] {
        let query = Filter {
            levels: levels.clone(),
            ..Filter::default()
        };
        let mut read = ReadQuery::first(query, 100);
        read.count = Count::All;
        let Total::Exact { n } = store.read(&read).unwrap().matches else {
            panic!()
        };
        assert_eq!(
            store.page(&read.page).unwrap().scroll,
            ScrollModel::Position { total: n },
            "{levels:?}"
        );
        totals.push(n);
    }
    assert_eq!(totals, [8, 8, 0]);
    let mut asked = vec![PageAnchor::Start, PageAnchor::End];
    asked.extend(all.iter().flat_map(|row| [PageAnchor::Key(row.key()), PageAnchor::Event(row.id)]));
    for anchor in asked {
        for (before, after) in [(0, 2), (2, 1), (9, 9)] {
            for descending in [false, true] {
                let ask = PageQuery {
                    descending,
                    ..screen(anchor, before, after)
                };
                let case = format!("{anchor:?}, {before} before, {after} after, newest first: {descending}");
                let ids = |rows: &[EventView]| rows.iter().map(|row| row.id).collect::<Vec<_>>();
                let (looked, walked) = (
                    store.read_page(ask.clone(), Count::All),
                    store.read_page(ask.clone(), Count::RowsOnly),
                );
                let placed = store.page(&ask).unwrap();
                assert_eq!(
                    (ids(&walked.rows), walked.anchor),
                    (ids(&looked.rows), looked.anchor),
                    "{case}, read on"
                );
                assert_eq!(
                    (ids(&placed.rows), placed.anchor),
                    (ids(&looked.rows), looked.anchor),
                    "{case}, by place"
                );
            }
        }
    }
}
