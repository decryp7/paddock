//! What redaction would change in the events of a query (`redact::summary`): counted over a store's `scan`, with
//! samples, a scan budget, and failures reported rather than hidden.

use crate::common;
use debrief_core::query::Times;
use debrief_core::time_span::TimeSpan;

use common::{Ev, Fake};
use debrief_core::ports::{Filter, StoreError, Total};
use debrief_core::redact::view::{summary, summary_within, MAX_SAMPLES};
use debrief_core::redact::RedactionSummaryRequest;
use debrief_core::Profile;

fn cfg(toml: &str) -> debrief_core::redact::RedactCfg {
    Profile::from_toml(&format!("name = 'p'\n[redact]\n{toml}")).unwrap().redact
}

fn store() -> Fake {
    let events: Vec<Ev> = vec![
        (Some(100), 2, 0, "mail ann@example.org about order 1", None),
        (Some(200), 2, 0, "nothing sensitive here", None),
        (Some(300), 2, 0, "ping bob@example.org and cy@example.org", None),
        (Some(400), 2, 0, "all quiet", None),
        (None, 2, 0, "untimed dan@example.org", None),
    ];
    Fake::new(events)
}

fn request(samples: usize, query: Filter) -> RedactionSummaryRequest {
    serde_json::from_value(serde_json::json!({"samples": samples, "query": query})).unwrap()
}

#[test]
fn it_counts_changed_events_hits_and_samples() {
    let s = summary(&store(), &cfg("detectors = ['email']"), &request(2, Filter::default())).unwrap();
    assert!(s.is_complete(), "every event was looked at");
    let s = s.result();
    assert_eq!((s.scanned, s.changed), (5, 3));
    assert_eq!(
        s.hits.result().iter().map(|h| (h.rule.as_str(), h.count)).collect::<Vec<_>>(),
        [("email", 4)]
    );
    let [first, _] = s.samples.result().as_slice() else {
        panic!("no more samples than asked: {s:?}")
    };
    let [cut] = s.samples.cuts() else {
        panic!("{:?}", s.samples.cuts())
    };
    assert_eq!((cut.shown(), cut.total()), (2, Total::Exact { n: 3 }), "the third one is named");
    assert_eq!(first.before, "mail ann@example.org about order 1");
    assert_eq!(first.after, "mail <email> about order 1");
    // Asking for none, or for more than the maximum, is clamped.
    let none = summary(&store(), &cfg("detectors = ['email']"), &request(0, Filter::default())).unwrap();
    assert!(none.result().samples.result().is_empty() && none.result().changed == 3);
    let many = summary(
        &store(),
        &cfg("detectors = ['email']"),
        &request(MAX_SAMPLES + 50, Filter::default()),
    )
    .unwrap();
    assert_eq!(many.result().samples.result().len(), 3);
    assert!(many.result().samples.is_complete());
}

#[test]
fn only_the_events_of_the_query_are_scanned() {
    let query = Filter {
        time: Times::During(TimeSpan::holding(150, 350)),
        ..Filter::default()
    };
    let s = summary(&store(), &cfg("detectors = ['email']"), &request(5, query))
        .unwrap()
        .into_result();
    assert_eq!((s.scanned, s.changed), (2, 1));
}

#[test]
fn a_scan_budget_truncates_and_says_so() {
    let s = summary_within(&store(), &cfg("detectors = ['email']"), &request(5, Filter::default()), 2).unwrap();
    assert_eq!((s.result().scanned, s.result().changed), (2, 1));
    let [cut] = s.cuts() else { panic!("{:?}", s.cuts()) };
    assert_eq!((cut.of().as_str(), cut.shown()), ("events", 2));
    // A budget as large as the data is not a truncation.
    let exact = summary_within(&store(), &cfg("detectors = ['email']"), &request(5, Filter::default()), 5).unwrap();
    assert!(exact.is_complete() && exact.result().scanned == 5);
    // The budget cannot exceed the engine's maximum.
    let big = summary_within(&store(), &cfg("detectors = ['email']"), &request(5, Filter::default()), usize::MAX).unwrap();
    assert_eq!(big.result().scanned, 5);
}

#[test]
fn bad_rules_and_store_failures_are_errors_with_a_message() {
    let bad = summary(
        &store(),
        &cfg("[[redact.rule]]\nname = 'x'\nregex = '('"),
        &request(1, Filter::default()),
    )
    .unwrap_err();
    assert!(matches!(bad, StoreError::Invalid(_)), "{bad:?}");
    let mut failing = store();
    failing.fail_scan = true;
    let err = summary(&failing, &cfg("detectors = ['email']"), &request(1, Filter::default())).unwrap_err();
    assert!(err.to_string().contains("scan failed"), "{err}");
}
