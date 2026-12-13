//! The hold-name parser never panics on any input (conformance C36).

use paddock_tool_store::held::parse_hold;

const SEED: &[u8] = b"paddock-dev-12345-0123456789abcdef.0.7f3a.exe";

#[test]
fn the_hold_name_parser_never_panics() {
    let corpus = paddock_testkit::corpus(SEED);
    let parse = |b: &[u8]| parse_hold(&String::from_utf8_lossy(b)).is_some();
    assert!(paddock_testkit::never_panics(&corpus, parse).is_empty());
}
