//! What a report holds as JSON. A value that can't be written as JSON leaves its cause in its place, never an empty file.

use serde::Serialize;
use serde_json::{Value, json};

/// `what` as a JSON value.
pub(crate) fn value(what: &impl Serialize) -> Value {
    serde_json::to_value(what).unwrap_or_else(not_written)
}

/// `what` as JSON text for a person.
pub(crate) fn pretty(what: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec_pretty(what).unwrap_or_else(|why| not_written(why).to_string().into_bytes())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the shape of `unwrap_or_else`"
)]
fn not_written(why: serde_json::Error) -> Value {
    json!({ "notWritten": why.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn what_cannot_be_written_leaves_its_cause() {
        assert_eq!(value(&[1, 2]), json!([1, 2]));
        assert_eq!(pretty(&1), b"1");
        // JSON has no keys that are lists.
        let odd = BTreeMap::from([(vec![1], 1)]);
        assert!(value(&odd)["notWritten"].is_string());
        let text = String::from_utf8(pretty(&odd)).unwrap();
        assert!(text.contains("notWritten"), "{text}");
    }
}
