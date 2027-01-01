//! What the web helpers know about the loaded workspace: names the logs mark as private.

use crate::common;
use common::*;
use debrief_ai::browser::{leak::check_store, Exit};
use debrief_ai::web::{compose_query, names_in, QueryIntent};

#[test]
fn names_known_from_the_logs_come_from_host_and_user_fields_and_file_names() {
    // Plain words of a path are not private; identifier-like ones are.
    let text = "connection refused on web01, see samples orders-20261014.clef and orders-20261014";
    let names = names_in(store(), text);
    assert_eq!(names.names, ["Orders", "WEB01", "orders-20261014", "orders-20261014.clef", "web01"]);
    assert_eq!(names.not_checked, None);
    let q = compose_query(
        &QueryIntent {
            free_text: Some("connection refused on WEB01".into()),
            ..Default::default()
        },
        &|_| None,
        &|text| check_store(store().into(), text, Exit::Text),
    )
    .unwrap();
    assert!(!q.query.contains("WEB01"), "{q:?}");
    assert!(q.removed.iter().any(|r| r.contains("names from your logs")), "{q:?}");
}
