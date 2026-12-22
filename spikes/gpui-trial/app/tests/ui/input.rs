//! What a person or a file can put in: odd text never ends the program.

#[path = "../../../../../crates/paddock-testkit/src/hostile.rs"]
mod hostile;

use gpui_trial::events::matches::Filter;

#[test]
fn odd_filter_text_is_looked_for_like_any_other() {
    hostile::assert_never_panics(&[b"ERROR timed out", "Zeitüberschreitung \u{130}".as_bytes()], |bytes| {
        Filter::parse(&String::from_utf8_lossy(bytes)).scan(0..50)
    });
}
