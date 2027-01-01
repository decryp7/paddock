//! Full-text search (ADR 0014): words across punctuation, case-insensitive; the index is a cache that is
//! rebuilt when missing and follows removals.

use crate::common;

use common::TempDir;
use debrief_core::batch::EventId;
use debrief_core::limits::found;
use debrief_core::ports::{Bounded, Ingest, Inspect, Query, Search, SearchRequest, Total};
use debrief_core::{PluginRegistry, Profile};
use debrief_store_duck::DuckStore;
use std::time::Duration;

/// How many events were found; each was counted.
fn counted(hits: &Bounded<Vec<EventId>>) -> u64 {
    match found(hits) {
        Total::Exact { n } => n,
        other => panic!("{other:?}"),
    }
}

fn search(store: &DuckStore, text: &str) -> u64 {
    let hits = store
        .search(&SearchRequest {
            text: text.into(),
            limit: 0,
        })
        .unwrap();
    counted(&hits)
}

#[test]
fn finds_words_across_punctuation_and_follows_the_data() {
    let logs = TempDir::new("search-logs");
    let mut a = String::new();
    for i in 0..500 {
        a.push_str(&format!("2026-10-14 10:00:{:02} INFO request {i} handled\n", i % 60));
        if i % 50 == 0 {
            a.push_str(&format!(
                "2026-10-14 10:01:{:02} ERROR GRAPHIC.BUILDER failed for job {i}\n",
                i % 60
            ));
        }
    }
    std::fs::write(logs.0.join("a.log"), &a).unwrap();
    std::fs::write(
        logs.0.join("b.clef"),
        "{\"@t\":\"2026-10-14T10:02:00Z\",\"@mt\":\"Timeout in {Service}\",\"Service\":\"Graphic-Builder\"}\n",
    )
    .unwrap();
    let dir = TempDir::new("search-store");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let status = store.wait_for_index(Duration::from_secs(60)).unwrap();
    assert!(status.ready, "{status:?}");
    assert_eq!(status.indexed, status.total);
    assert_eq!(search(&store, "graphic builder"), 11, "10 text events and the JSON one");
    assert_eq!(search(&store, "GRAPHIC.BUILDER failed"), 10);
    assert_eq!(search(&store, "\"builder failed\""), 10, "a phrase");
    assert_eq!(
        search(&store, "\"graphic builder\""),
        11,
        "a phrase ignores separators: GRAPHIC.BUILDER, Graphic-Builder"
    );
    assert_eq!(search(&store, "failed builder"), 10, "words in any order");
    assert_eq!(search(&store, "\"failed builder\""), 0, "a phrase is checked on the rows");
    assert_eq!(search(&store, "handled"), 500);
    assert_eq!(search(&store, "nothing-like-this"), 0);
    assert!(
        search(&store, "unbalanced \"quote AND (") <= status.total,
        "lenient syntax never fails"
    );
    // Hits come in time order, bounded by the limit.
    let r = store
        .search(&SearchRequest {
            text: "handled".into(),
            limit: 3,
        })
        .unwrap();
    assert_eq!((counted(&r), r.result().len()), (500, 3));
    // A removed source leaves the index.
    let b = store.summary().unwrap().sources.into_iter().find(|s| s.name == "b.clef").unwrap();
    store.remove_source(debrief_core::batch::SourceId(b.id)).unwrap();
    assert_eq!(search(&store, "graphic builder"), 10);
    drop(store);
    // Reopened: the index is current and kept.
    let store = DuckStore::open(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    assert_eq!(search(&store, "graphic builder"), 10);
    drop(store);
    // Deleted (a shared project has no index): rebuilt in the background.
    std::fs::remove_dir_all(dir.0.join("index")).unwrap();
    let store = DuckStore::open(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    assert!(store.wait_for_index(Duration::from_secs(60)).unwrap().ready);
    assert_eq!(search(&store, "graphic builder"), 10);
    assert_eq!(search(&store, "handled"), 500);
    store.clear().unwrap();
    assert_eq!(search(&store, "handled"), 0);
}

#[test]
fn smart_search_filters_by_words_and_counts_partial_matches() {
    use debrief_core::ports::{Filter, ReadQuery};
    use debrief_core::query::TextMode;
    let logs = TempDir::new("smart-logs");
    std::fs::write(
        logs.0.join("a.log"),
        [
            "2026-10-14 10:00:00 INFO time out waiting",
            "2026-10-14 10:00:01 ERROR runtime error in Graphic.Builder",
            "2026-10-14 10:00:02 ERROR System.TimeoutException at Foo",
            "2026-10-14 10:00:03 INFO timeouts are counted",
        ]
        .join("\n"),
    )
    .unwrap();
    let dir = TempDir::new("smart-store");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    assert!(store.wait_for_index(Duration::from_secs(60)).unwrap().ready);
    let filter = |text: &str, text_mode| Filter {
        text: text.into(),
        text_mode,
        ..Filter::default()
    };
    let page = |f: Filter| store.read(&ReadQuery::first(f, 500)).unwrap();
    let messages = |f: Filter| page(f).rows.into_iter().map(|r| r.message).collect::<Vec<_>>();
    // The last word is a prefix; whole words only, so "runtime" is not "time".
    assert_eq!(
        messages(filter("time", TextMode::Words)),
        ["time out waiting", "System.TimeoutException at Foo", "timeouts are counted"]
    );
    assert_eq!(
        messages(filter("timeout exception", TextMode::Words)),
        ["System.TimeoutException at Foo"]
    );
    assert_eq!(
        messages(filter("graphic builder", TextMode::Words)),
        ["runtime error in Graphic.Builder"]
    );
    // Partial matches: "untime" is only a substring.
    assert!(page(filter("untime", TextMode::Words)).rows.is_empty());
    let partial = store.partial_matches(&filter("untime", TextMode::Words)).unwrap();
    assert_eq!(partial.added, Total::Exact { n: 1 });
    let rows = page(filter("time", TextMode::WordsOrSubstring)).rows;
    let kinds: Vec<_> = rows.iter().map(|r| r.search_match).collect();
    use debrief_core::ports::SearchMatch::{Partial, Words};
    assert_eq!(
        kinds,
        [Some(Words), Some(Partial), Some(Words), Some(Words)],
        "the runtime line is a partial match"
    );
    assert_eq!(
        store.partial_matches(&filter("time", TextMode::Words)).unwrap().added,
        Total::Exact { n: 1 }
    );
    assert_eq!(
        store.partial_matches(&filter("", TextMode::Words)).unwrap().added,
        Total::Exact { n: 0 }
    );
    // A plain substring search is unmarked.
    assert!(page(filter("time", TextMode::Substring))
        .rows
        .iter()
        .all(|r| r.search_match.is_none()));
    // Cancelled: stops with a typed error.
    let control = debrief_core::ql::QueryControl::new();
    control.cancel();
    let cancelled = control.scope(|| store.partial_matches(&filter("time", TextMode::Words)));
    assert!(
        matches!(cancelled, Err(debrief_core::ports::StoreError::Cancelled)),
        "{cancelled:?}"
    );
}

/// The index doesn't know which words stand side by side: that is read in the first thousand events that hold them all.
#[test]
fn a_phrase_that_was_not_looked_for_in_every_event_says_so() {
    let logs = TempDir::new("phrase-logs");
    let event = |i: u32| {
        let text = if i.is_multiple_of(2) { "disk full" } else { "full disk" };
        format!("2026-10-14 10:{:02}:{:02} INFO {text} {i}\n", i / 60, i % 60)
    };
    std::fs::write(logs.0.join("a.log"), (0..1_200).map(event).collect::<String>()).unwrap();
    let dir = TempDir::new("phrase-store");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    assert!(store.wait_for_index(Duration::from_secs(60)).unwrap().ready);
    let hits = |text: &str, limit| {
        let text = text.into();
        store.search(&SearchRequest { text, limit }).unwrap()
    };
    assert_eq!(counted(&hits("disk full", 100)), 1_200);
    let phrase = hits("\"disk full\"", 5_000);
    assert_eq!((phrase.result().len(), found(&phrase)), (500, Total::Unknown));
}

/// Many segments are indexed in batches through the read / build / add pipeline: every event is found, and an index
/// built again from scratch holds exactly the same documents (the order of adding does not depend on the pool).
#[test]
fn indexing_many_segments_in_batches_is_complete_and_repeatable() {
    let logs = TempDir::new("search-many-logs");
    let files = 11;
    let per_file = 400;
    let letter = |f: usize| (b'a' + f as u8) as char;
    for f in 0..files {
        let mut text = String::new();
        for i in 0..per_file {
            text.push_str(&format!(
                "2026-10-14 10:{:02}:{:02} INFO shard{c} request {i} handled\n",
                f,
                i % 60,
                c = letter(f)
            ));
            if i % 100 == 0 {
                text.push_str(&format!(
                    "2026-10-14 10:{:02}:{:02} ERROR needle{c} failed\n",
                    f,
                    i % 60,
                    c = letter(f)
                ));
            }
        }
        std::fs::write(logs.0.join(format!("f{f:02}.log")), text).unwrap();
    }
    let dir = TempDir::new("search-many-store");
    let ids = |store: &DuckStore, text: &str| {
        let r = store
            .search(&SearchRequest {
                text: text.into(),
                limit: 10_000,
            })
            .unwrap();
        // Equal timestamps may come in either order: compare the sets.
        let total = counted(&r);
        let mut ids = r.into_result();
        ids.sort();
        (total, ids)
    };
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let status = store.wait_for_index(Duration::from_secs(120)).unwrap();
    assert!(status.ready && status.indexed == status.total && status.total >= 1, "{status:?}");
    let first: Vec<_> = ["handled", "needled failed", "sharde", "failed"]
        .iter()
        .map(|t| ids(&store, t))
        .collect();
    assert_eq!(first[0].0, (files * per_file) as u64);
    assert_eq!(first[1].0, 4);
    assert_eq!(first[2].0, per_file as u64);
    assert_eq!(first[3].0, (files * 4) as u64);
    drop(store);
    std::fs::remove_dir_all(dir.0.join("index")).unwrap();
    let store = DuckStore::open(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    assert!(store.wait_for_index(Duration::from_secs(120)).unwrap().ready);
    let again: Vec<_> = ["handled", "needled failed", "sharde", "failed"]
        .iter()
        .map(|t| ids(&store, t))
        .collect();
    assert_eq!(first, again, "the rebuilt index holds the same documents");
}

/// At the app's own thread counts (`StoreOptions::default()`, not the tests' lean budgets), an index built over many
/// commits is merged into fewer segments, and every document is still found after the merges ended (the store was closed,
/// which waits for them) and the index was opened again.
#[test]
fn the_index_at_the_apps_thread_counts_merges_its_segments_and_keeps_every_document() {
    let logs = TempDir::new("search-merge-logs");
    let commits = 12;
    for f in 0..commits {
        let text: String = (0..200)
            .map(|i| format!("2026-10-14 10:{f:02}:{:02} INFO merge{f} request {i} handled\n", i % 60))
            .collect();
        std::fs::write(logs.0.join(format!("f{f:02}.log")), text).unwrap();
    }
    let dir = TempDir::new("search-merge-store");
    let opts = debrief_store_duck::StoreOptions::default();
    let threads = opts.index.threads;
    {
        let store = DuckStore::create_with(&dir.0, Profile::default_profile(), PluginRegistry::new(), opts.clone()).unwrap();
        for f in 0..commits {
            store.open(&[logs.0.join(format!("f{f:02}.log"))]).unwrap().wait().unwrap();
            // One import, one commit of the index.
            assert!(store.wait_for_index(Duration::from_secs(60)).unwrap().ready);
        }
        let i = store.store_index().unwrap();
        assert_eq!(i.writer_threads as usize, threads, "{i:?}");
    }
    let store = DuckStore::open_with(&dir.0, Profile::default_profile(), PluginRegistry::new(), opts).unwrap();
    let status = store.wait_for_index(Duration::from_secs(60)).unwrap();
    assert!(status.ready, "{status:?}");
    let i = store.store_index().unwrap();
    assert!(
        i.index_segments < commits as u64,
        "{commits} commits left {} segments: no merge ran",
        i.index_segments
    );
    assert_eq!((i.docs, i.events), ((commits * 200) as u64, (commits * 200) as u64), "{i:?}");
    let r = store
        .search(&SearchRequest {
            text: "handled".into(),
            limit: 10_000,
        })
        .unwrap();
    assert_eq!(counted(&r), (commits * 200) as u64);
}

/// No store can search the values of fields yet. Each question with such a filter is refused, so an empty answer never
/// stands for "looked in the fields and found nothing".
#[test]
fn a_search_in_the_fields_is_refused_by_every_question() {
    use debrief_core::api::{FacetRequest, QueryRequest};
    use debrief_core::ports::page::ScreenPages;
    use debrief_core::ports::timeline::{BarsOf, BarsRequest, LaneOrder, LanesRequest, Step};
    use debrief_core::ports::{Analysis, Filter, ReadQuery, StoreError};
    use debrief_core::query::TextIn;
    use debrief_core::time_span::TimeSpan;
    let logs = TempDir::new("fields-logs");
    std::fs::write(
        logs.0.join("a.clef"),
        "{\"@t\":\"2026-10-14T10:02:00Z\",\"@m\":\"done\",\"CorrelationId\":\"c3\"}\n",
    )
    .unwrap();
    let dir = TempDir::new("fields-store");
    let store = DuckStore::create(&dir.0, Profile::default_profile(), PluginRegistry::new()).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let filter = Filter {
        text: "c3".into(),
        text_in: TextIn::TextAndFields,
        ..Filter::default()
    };
    let refused = |question: &str, answer: Result<(), StoreError>| {
        assert_eq!(
            answer,
            Err(StoreError::Invalid("fields can't be searched yet".into())),
            "{question}"
        );
    };
    let page = ReadQuery::first(filter.clone(), 500);
    refused("page", store.page(&page.page).map(drop));
    refused("read", store.read(&page).map(drop));
    let lanes = LanesRequest::first(filter.clone(), LaneOrder::Name, 1).unwrap();
    refused("lanes", store.timeline_lanes(&lanes).map(drop));
    let bars = BarsRequest {
        query: filter.clone(),
        of: BarsOf::Together,
        rule: 0,
        step: Step::ALL[0],
        span: TimeSpan::holding(0, 1),
        since: None,
        always_show_lifecycle: false,
    };
    refused("bars", store.timeline_bars(&bars).map(drop));
    let facet = FacetRequest {
        query: filter.clone(),
        field: "CorrelationId".into(),
        limit: 10,
        search: String::new(),
    };
    refused("facet", store.facet(&facet).map(drop));
    refused("partial matches", store.partial_matches(&filter).map(drop));
    refused("patterns", store.patterns(&QueryRequest { query: filter }).map(drop));
}
