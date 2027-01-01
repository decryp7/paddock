//! The leak guard over real stores: what it can't look up is never "not in your logs". Each text would leave the
//! computer on a site that the user has allowed, where only the guard asks. All logs here are invented.

use crate::delegate::Delegating;
use crate::duck_store;
use crate::scratch::scratch_dir;
use debrief_ai::browser::leak::check_store;
use debrief_ai::browser::policy::{judge, AgentAction, AskKind, Grants, Leaks, Verdict};
use debrief_ai::browser::query::search_for_event;
use debrief_ai::browser::{check_store_query, LeakKind, LeakReport, WebUrl};
use debrief_ai::web::{names_in, strip_terms};
use debrief_core::ports::{Store, StoreActivity, StoreError};
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{Profile, Workspace};
use serde_json::{json, Value};

/// One event as a Serilog-compact line: its message and its other fields.
fn event(message: &str, fields: Value) -> String {
    let mut e = json!({"@t": "2026-10-14T08:00:00Z", "@l": "Error", "@m": message});
    e.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    format!("{e}\n")
}

/// The store in memory, holding these events.
fn memory(events: &[String]) -> WorkspaceStore {
    let file = scratch_dir("leak-guard").join("app.clef");
    std::fs::write(&file, events.concat()).unwrap();
    let mut ws = Workspace::new(Profile::default_profile()).unwrap();
    ws.open(&[file]).unwrap();
    WorkspaceStore::new(ws)
}

fn ready(ws: &WorkspaceStore) -> Delegating<'_, WorkspaceStore> {
    Delegating::doing(ws, StoreActivity::Ready)
}

/// The guard's report, and whether the user is asked before an address with `text` opens on an allowed site.
fn guard(store: &dyn Store, text: &str) -> (LeakReport, bool) {
    let site = WebUrl::parse("https://example.org/").unwrap();
    let mut grants = Grants::default();
    grants.allow(site.site());
    let url = check_store(store.into(), text);
    let leaks = Leaks {
        url: url.clone(),
        ..Leaks::default()
    };
    match judge(&AgentAction::Navigate(site), None, &grants, &leaks) {
        Verdict::Proceed => (url, false),
        Verdict::Ask(a) if a.kind == AskKind::LeavingData => (url, true),
        other => panic!("{other:?}"),
    }
}

fn marked(r: &LeakReport) -> Vec<(&str, LeakKind)> {
    r.segments.iter().filter_map(|s| s.leak.map(|k| (s.text.as_str(), k))).collect()
}

#[test]
fn harmless_short_text_goes_out_without_a_question() {
    let users: Vec<String> = (0..=1000)
        .map(|i| event("GET /", json!({"userid": format!("user{i:04}")})))
        .collect();
    let ws = memory(&users);
    let duck = duck_store::open(&[("iis.clef", users.concat())]);
    for store in [&ready(&ws) as &dyn Store, duck.store()] {
        assert_eq!(
            names_in(store, "HRESULT 0x80070005 IIS"),
            Default::default(),
            "1,001 users, none of them here"
        );
        let (r, asked) = guard(store, "0x80070005 IIS");
        assert!(!asked && !r.any(), "{r:?}");
        // The control: the last of these names is found, in other letters too.
        let (r, asked) = guard(store, "why USER1000 fails");
        assert!(asked);
        assert_eq!(marked(&r), [("USER1000", LeakKind::LogValue)]);
        // More names hold "user" than a field may answer with.
        let (r, asked) = guard(store, "user errors");
        assert!(asked);
        assert_eq!(
            r.not_checked.as_deref(),
            Some("more than 1000 names in \"userid\" look like a word in it")
        );
    }
}

#[test]
fn a_store_that_fails_is_no_proof_that_a_text_is_not_in_the_logs() {
    let ws = memory(&[event("started", json!({"host": "WEB02"}))]);
    let broken = || Some(StoreError::Io("the disk is gone".into()));
    let pages = Delegating {
        page_fails_from: Some(0),
        ..ready(&ws)
    };
    let (r, asked) = guard(&pages, "the gateway call took too long");
    assert!(asked);
    assert!(r.not_checked.unwrap().starts_with("the search in the logs failed: "));
    let summary = Delegating {
        summary_error: broken(),
        ..ready(&ws)
    };
    let (r, asked) = guard(&summary, "why web02");
    assert!(asked && marked(&r).is_empty());
    assert!(r.not_checked.unwrap().starts_with("the names in your logs can't be read: "));
    let facet = Delegating {
        facet_error: broken(),
        ..ready(&ws)
    };
    let (r, asked) = guard(&facet, "why web02");
    assert!(asked && r.not_checked.unwrap().starts_with("the names in \"host\" can't be read: "));
    // The empty store that stands in for one that didn't start can't say what the logs hold.
    let empty = WorkspaceStore::new(Workspace::new(Profile::default_profile()).unwrap());
    let (r, asked) = guard(&empty, "why web02");
    assert!(
        asked
            && r.not_checked
                .unwrap()
                .starts_with("the store doesn't say whether logs are still being read in: ")
    );
}

#[test]
fn what_the_store_finds_is_a_hit_wherever_it_stands() {
    let ws = memory(&[event(
        "Request failed",
        json!({"@x": "GatewayException: ledger of the blue team is closed\n   at Pay()", "OrderId": "the red order of 4711"}),
    )]);
    let store = ready(&ws);
    let (r, asked) = guard(&store, "ledger of the blue team");
    assert!(asked);
    assert_eq!(
        marked(&r),
        [("ledger of the blue team", LeakKind::LogText)],
        "only in the exception"
    );
    let (r, asked) = guard(&store, "the red order of 4711");
    assert!(asked && marked(&r).is_empty(), "only in a field, which can't be searched");
    assert_eq!(r.not_checked.as_deref(), Some("the values of fields can't be searched yet"));
}

#[test]
fn every_name_of_the_logs_is_known_whatever_its_place_and_its_letters() {
    // Fifty hosts that are more common than the last one.
    let mut events: Vec<String> = (0..100)
        .map(|i| event("up", json!({"host": format!("NODE{:02}", i % 50)})))
        .collect();
    events.push(event("up", json!({"host": "ZETA51", "user": "Anna Berg", "instance": "x-1"})));
    let ws = memory(&events);
    let duck = duck_store::open(&[("app.clef", events.concat())]);
    for store in [&ready(&ws) as &dyn Store, duck.store()] {
        for (text, name) in [
            ("why zeta51", "zeta51"),
            ("İ ZETA51", "ZETA51"),
            ("ask anna berg", "anna berg"),
            ("is x-1 up", "x-1"),
        ] {
            let (r, asked) = guard(store, text);
            assert!(asked);
            assert_eq!(marked(&r), [(name, LeakKind::LogValue)], "{text}: {r:?}");
        }
        let names = names_in(store, "İ zeta51 is down");
        assert_eq!(strip_terms("İ zeta51 is down", &names.names), ("İ is down".to_string(), 1));
    }
}

#[test]
fn while_logs_are_read_in_nothing_is_called_absent() {
    let ws = memory(&[event("started", json!({"host": "WEB01"}))]);
    let importing = Delegating::doing(&ws, StoreActivity::Importing);
    let (r, asked) = guard(&importing, "why web02");
    assert!(asked && marked(&r).is_empty());
    assert_eq!(r.not_checked.as_deref(), Some("logs are still being read in"));
    let checked = check_store_query((&importing as &dyn Store).into(), "why web02").unwrap();
    assert!(checked.needs_confirm);
    assert_eq!(checked.not_checked.as_deref(), Some("logs are still being read in"));
    // An index that catches up hides nothing.
    let (r, asked) = guard(&Delegating::doing(&ws, StoreActivity::Indexing), "why web02");
    assert!(!asked && r.not_checked.is_none(), "{r:?}");
}

#[test]
fn a_search_text_says_when_names_could_not_be_taken_out_and_keeps_them() {
    let ws = memory(&[event("Login failed on WEB02", json!({"host": "WEB02"}))]);
    let q = search_for_event(&ready(&ws), 0).unwrap();
    assert_eq!((q.query.as_str(), q.not_checked), ("Login failed on", None));
    let broken = Delegating {
        facet_error: Some(StoreError::Io("the disk is gone".into())),
        ..ready(&ws)
    };
    let q = search_for_event(&broken, 0).unwrap();
    assert_eq!(q.query, "Login failed on WEB02");
    assert!(!q.removed.iter().any(|r| r.contains("your logs")), "{q:?}");
    assert!(q.not_checked.unwrap().starts_with("the names in \"host\" can't be read: "));
}
