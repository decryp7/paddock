//! Error outliers (ADR 0045) through the `Query` port of the in-memory workspace: the planted cause is found,
//! requests are validated with a message, and empty sets are not errors. (The DuckDB store's own tests check that it
//! gives the same answer.)

use crate::common;
use debrief_core::analysis::outliers::{error_outliers, OutlierReport, OutlierRequest, DEFAULT_SUBSET};

use common::delegate::Delegating;
use debrief_core::limits::{FieldPath, Selection, KEPT_FIELDS};
use debrief_core::ports::{Cut, Query, ReadQuery, StoreError, Total};
use debrief_core::query::Query as Filter;
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{Profile, Workspace};

/// 600 events on two hosts and two builds; every error comes from host B on build 3.1 while host A and B otherwise
/// behave alike.
fn store() -> (WorkspaceStore, std::path::PathBuf) {
    let mut text = String::new();
    for i in 0..600 {
        let (host, build) = if i % 2 == 0 { ("A", "3.0") } else { ("B", "3.1") };
        let failing = host == "B" && i % 10 == 1;
        let level = if failing { "ERR" } else { "INF" };
        let message = if failing { "Request failed" } else { "Request served" };
        let (m, s) = (i / 60, i % 60);
        text.push_str(&format!(
            "2026-10-14 09:{m:02}:{s:02}.000 +00:00 [{level}] {message} {{\"Host\": \"{host}\", \"Build\": \"{build}\", \"Region\": \"r{}\"}}\n",
            i % 3
        ));
    }
    store_of(&text)
}

/// A store over one log file with this text.
fn store_of(text: &str) -> (WorkspaceStore, std::path::PathBuf) {
    let dir = crate::scratch::scratch_dir("core-outliers");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("svc.log");
    std::fs::write(&path, text).unwrap();
    let mut ws = Workspace::new(Profile::default_profile()).unwrap();
    ws.open(std::slice::from_ref(&path)).unwrap();
    (WorkspaceStore::new(ws), dir)
}

/// What the report left out: of which list, how many are there, and of how many.
fn said(report: &OutlierReport) -> Vec<(String, u64, Total)> {
    let cuts = report.outliers.cuts().iter();
    cuts.map(|c| (c.of().as_str().to_owned(), c.shown(), c.total())).collect()
}

#[test]
fn the_planted_cause_is_found_with_its_evidence() {
    let (store, dir) = store();
    let report = error_outliers(&store, &OutlierRequest::default()).unwrap();
    let r = &report;
    assert_eq!(r.subset, DEFAULT_SUBSET);
    assert_eq!((r.subset_total, r.rest_total), (60, 540));
    let top: Vec<(&str, &str)> = r.outliers.parts().0.iter().map(|o| (o.field.as_str(), o.value.as_str())).collect();
    assert!(top.contains(&("Host", "B")) && top.contains(&("Build", "3.1")), "{top:?}");
    assert!(
        !top.iter().any(|(f, _)| *f == "Region"),
        "an unrelated field is not an outlier: {top:?}"
    );
    let host = r.outliers.parts().0.iter().find(|o| o.field == "Host").unwrap();
    assert_eq!((host.subset_count, host.rest_count), (60, 240));
    assert!(host.lift > 1.5 && host.p_value < 0.001);
    assert_eq!(host.sample_ids.len(), 5);
    assert!(host.query.contains("Host = \"B\""));
    // The evidence query selects exactly the subset events with the value.
    let views = Query::read(
        &store,
        &ReadQuery::first(
            Filter {
                ql: host.query.clone(),
                ..Filter::default()
            },
            100,
        ),
    )
    .unwrap();
    assert_eq!(views.counted(), Ok(60));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_chosen_subset_fields_and_limit_are_honoured() {
    let (store, dir) = store();
    let req = OutlierRequest {
        subset: "Host = \"B\"".into(),
        fields: vec!["Build".into(), "Region".into(), "@level".into()],
        limit: 5,
        ..OutlierRequest::default()
    };
    let report = error_outliers(&store, &req).unwrap();
    let found: Vec<_> = report
        .outliers
        .parts()
        .0
        .iter()
        .map(|o| (o.field.as_str(), o.value.as_str()))
        .collect();
    assert!(found.contains(&("Build", "3.1")), "{found:?}");
    assert_eq!(report.fields_checked, 3);
    assert!(report.outliers.parts().0.len() <= 5);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bad_requests_fail_with_a_message_and_empty_sets_are_not_an_error() {
    let (ws, dir) = store();
    {
        let store: &dyn Query = &ws;
        let e = error_outliers(
            store,
            &OutlierRequest {
                subset: "level = = 1".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(&e, StoreError::Invalid(m) if m.contains("subset")), "{e:?}");
        let e = error_outliers(
            store,
            &OutlierRequest {
                subset: "a | stats count() as n".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(e, StoreError::Invalid(_)));
        let e = error_outliers(
            store,
            &OutlierRequest {
                query: Filter {
                    ql: "x | stats count() as n".into(),
                    ..Filter::default()
                },
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(e, StoreError::Invalid(_)));
        let e = error_outliers(
            store,
            &OutlierRequest {
                fields: vec!["bad field".into()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(e, StoreError::Invalid(_)));
        // No events in the subset: an empty report, not an error.
        let none = error_outliers(
            store,
            &OutlierRequest {
                subset: "@level = fatal".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(none.outliers.parts().0.is_empty() && none.subset_total == 0);
        // Everything is in the subset: nothing to compare with.
        let all = error_outliers(
            store,
            &OutlierRequest {
                subset: "@level >= verbose".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(all.outliers.parts().0.is_empty() && all.rest_total == 0);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cancelled_run_stops() {
    let (store, dir) = store();
    let control = debrief_core::ql::QueryControl::new();
    control.cancel();
    let e = control.scope(|| error_outliers(&store, &OutlierRequest::default())).unwrap_err();
    assert_eq!(e, StoreError::Cancelled);
    let _ = std::fs::remove_dir_all(dir);
}

/// One log line at event number `i` (ten events a second would collide, so each gets its own second).
fn line(i: usize, level: &str, fields: &str) -> String {
    let secs = i % 86_400;
    format!(
        "2026-10-14 {:02}:{:02}:{:02}.000 +00:00 [{level}] event {i} {{{fields}}}\n",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// 150 errors among 5050 other events, with fields that exercise every limit of the comparison.
fn limits_store() -> (WorkspaceStore, std::path::PathBuf) {
    let mut text = String::new();
    for i in 0..5200 {
        let error = i < 150;
        let level = if error { "ERR" } else { "INF" };
        // Every event has its own `Uniq` (too many values to be a category), errors their own `Rare` value and the
        // others share 1100 values twice or more (so the window's top values leave the errors' out), `Mild` is
        // slightly more common in errors, `Cause` and `Host` mark the errors.
        let rare = if error { format!("z{i}") } else { format!("i{}", i % 1100) };
        // Errors carry one of 100 values once or twice: in the window's top values but too few to prove anything.
        let few = if error { format!("f{}", i % 100) } else { "none".to_string() };
        let mild = if (error && i < 4) || (!error && i < 200) { "x" } else { "y" };
        let host = if error || i % 2 == 0 { "B" } else { "A" };
        let cause = if error { "bad" } else { "ok" };
        text.push_str(&line(
            i,
            level,
            &format!(
                "\"Uniq\":\"u{i}\",\"Rare\":\"{rare}\",\"Few\":\"{few}\",\"Mild\":\"{mild}\",\"Host\":\"{host}\",\"Cause\":\"{cause}\""
            ),
        ));
    }
    store_of(&text)
}

#[test]
fn values_that_cannot_be_judged_or_are_too_weak_are_skipped_and_the_limits_are_reported() {
    let (store, dir) = limits_store();
    let req = OutlierRequest {
        fields: vec![
            "Uniq".into(),
            "Rare".into(),
            "Few".into(),
            "Mild".into(),
            "Cause".into(),
            "Host".into(),
            "Missing".into(),
        ],
        ..OutlierRequest::default()
    };
    let report = error_outliers(&store, &req).unwrap();
    let found: Vec<(&str, &str)> = report
        .outliers
        .parts()
        .0
        .iter()
        .map(|o| (o.field.as_str(), o.value.as_str()))
        .collect();
    assert_eq!(report.fields_checked, 7);
    assert!(found.contains(&("Cause", "bad")) && found.contains(&("Host", "B")), "{found:?}");
    // An identifier-like field (5200 values), a field absent from the subset, values too rare to prove anything or
    // beyond the window's top values, and an association that is not significant are all left out.
    for skipped in ["Uniq", "Rare", "Few", "Mild", "Missing"] {
        assert!(!found.iter().any(|(f, _)| *f == skipped), "{skipped}: {found:?}");
    }
    // `Uniq` isn't examined at all, so it isn't among them.
    let cuts = said(&report);
    assert!(cuts.contains(&("values".into(), 100, Total::Exact { n: 150 })), "{cuts:?}");
    assert_eq!(report.partly_examined, ["Rare"]);
    // Only the strongest are shown when the request caps them.
    let one = error_outliers(&store, &OutlierRequest { limit: 1, ..req }).unwrap();
    assert_eq!(one.outliers.parts().0.len(), 1);
    let all = Total::Exact { n: found.len() as u64 };
    assert!(said(&one).contains(&("outliers".into(), 1, all)), "{:?}", said(&one));
    let _ = std::fs::remove_dir_all(dir);
}

/// 2364: two fields in one report, and the cut of the second took the place of the first.
#[test]
fn every_field_with_too_many_values_is_named() {
    let mut text = String::new();
    for i in 0..400 {
        let (level, n) = if i < 130 { ("ERR", i) } else { ("INF", i % 130) };
        text.push_str(&line(i, level, &format!("\"Order\":\"o{n}\",\"user\":\"u{}\"", n % 120)));
    }
    let (store, dir) = store_of(&text);
    let req = OutlierRequest {
        fields: vec!["Order".into(), "user".into()],
        ..OutlierRequest::default()
    };
    let report = error_outliers(&store, &req).unwrap();
    assert_eq!(report.partly_examined, ["Order", "user"]);
    let cuts = said(&report);
    assert!(cuts.contains(&("values".into(), 200, Total::Exact { n: 250 })), "{cuts:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_window_is_a_filter_the_subset_narrows_and_the_candidate_fields_are_capped() {
    // 70 fields with two values each, and the source, errors on every fifth event.
    let mut text = String::new();
    for i in 0..60 {
        let fields: Vec<String> = (0..70)
            .map(|f| format!("\"F{f:02}\":\"{}\"", if (i % 5 == 0) == (f % 2 == 0) { "a" } else { "b" }))
            .collect();
        text.push_str(&line(i, if i % 5 == 0 { "ERR" } else { "INF" }, &fields.join(",")));
    }
    let (store, dir) = store_of(&text);
    let req = OutlierRequest {
        query: Filter {
            ql: "@level >= verbose".into(),
            ..Filter::default()
        },
        ..OutlierRequest::default()
    };
    let report = error_outliers(&store, &req).unwrap();
    assert_eq!((report.subset_total, report.rest_total), (12, 48));
    assert_eq!(report.fields_checked, debrief_core::analysis::outliers::MAX_FIELDS);
    let cuts = said(&report);
    assert!(cuts.contains(&("fields".into(), 60, Total::Exact { n: 71 })), "{cuts:?}");
    assert!(!report.outliers.parts().0.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// 2394: a field that the store doesn't list was not examined, and the report says so.
#[test]
fn planted_outliers_2394() {
    fields_that_the_store_does_not_list_are_a_cut_of_the_report();
}

#[test]
fn fields_that_the_store_does_not_list_are_a_cut_of_the_report() {
    paddock_testkit::only_on_ci!("removes the folder with its logs");
    let (store, dir) = store();
    let mut wrapped = Delegating::new(&store);
    let first = Selection::First { from: 0 };
    wrapped.fields_cut = Some(Cut::maybe(&KEPT_FIELDS, FieldPath::lit("fields"), 2, first));
    let report = error_outliers(&wrapped, &OutlierRequest::default()).unwrap();
    assert!(said(&report).contains(&("fields".into(), 2, Total::Unknown)), "{:?}", said(&report));
    let _ = paddock_env::remove_tree(dir);
}

#[test]
fn an_outlier_whose_evidence_cannot_be_listed_is_still_reported() {
    paddock_testkit::only_on_ci!("removes the folder with its logs");
    let (store, dir) = store();
    // The two counts of the window and the subset are answered; the pages that list the evidence fail.
    let wrapped = Delegating::failing_pages_from(&store, 2);
    let report = error_outliers(&wrapped, &OutlierRequest::default()).unwrap();
    assert!(!report.outliers.parts().0.is_empty());
    assert!(report.outliers.parts().0.iter().all(|o| {
        let why = o.samples_unread.as_deref();
        o.sample_ids.is_empty() && why.is_some_and(|w| w.starts_with("examples could not be read: "))
    }));
    let _ = paddock_env::remove_tree(dir);
}
