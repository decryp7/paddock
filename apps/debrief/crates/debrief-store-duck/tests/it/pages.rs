//! Both stores place a page alike: the same events for the same anchor, with and without a filter, in both orders.

use crate::common;

use common::{test_options, TempDir};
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
fn both_stores_place_every_anchor_alike() {
    let (_dir, duck, ws) = stores("pages");
    assert_eq!(names(&rows(&duck)), ["a1", "a2", "a3", "b1", "b2", "a4", "b3", "a5", "b4"]);
    let (duck_anchors, ws_anchors) = (anchors(&duck), anchors(&ws));
    let mut compared = 0;
    for (filter, query) in filters() {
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
