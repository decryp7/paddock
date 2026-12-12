//! C36 (parser crates have a fuzz target or a never-panics test), ported from the JavaScript host (decision 371): the Rust check against
//! the JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const PARSER: &str = "pub fn parse(input: &str) -> u8 { 0 }\npub async fn read_all(mut r: impl std::io::Read) {}\n";

#[test]
fn c36_a_parser_crate_with_hardening_or_no_parser_passes() {
    let d = tree_of(&[
        ("a/Cargo.toml", "[package]\nname = \"a-lib\"\n"),
        ("a/src/lib.rs", PARSER),
        (
            "a/tests/never.rs",
            "fn t() { assert!(never_panics(&corpus(1), a_lib::parse).is_empty()); }\n",
        ),
        ("b/Cargo.toml", "[package]\nname = \"b\"\n"),
        ("b/src/lib.rs", "pub fn parse(n: u32) -> u32 { n }\nfn parse_private(a: &str) {}\n"),
        ("c/Cargo.toml", "[package]\nname = \"c\"\n"),
        ("c/src/lib.rs", PARSER),
        ("c/fuzz/Cargo.toml", "[package]\nname = \"c-fuzz\"\n"),
        (
            "c/fuzz/fuzz_targets/p.rs",
            "fuzz_target!(|d: &[u8]| { let _ = c::parse(\"\"); });\n",
        ),
    ]);
    hold("c36-good", "C36", d.path());
}

#[test]
fn c36_an_unhardened_parser_is_a_warning_at_its_first_function_and_a_named_crate_at_its_manifest() {
    let d = tree_of(&[
        ("Cargo.toml", "[package]\nname = \"root-parser\"\n"),
        ("src/lib.rs", "\n\npub fn decode(bytes: &[u8]) {}\n"),
        ("crates/x/Cargo.toml", "[package]\nname = \"x-y\"\n"),
        ("crates/x/src/a.rs", "pub fn from_str(s: String) {}\npub fn read(p: &Path) {}\n"),
        ("crates/x/src/inner/Cargo.toml", "[package]\nname = \"inner\"\n"),
        ("crates/x/src/inner/src/lib.rs", "pub fn parse(input: &str) {}\n"),
        ("crates/named/Cargo.toml", "[package]\nname = \"named\"\n"),
        ("crates/named/src/lib.rs", "pub fn nothing() {}\n"),
        ("crates/skipped/Cargo.toml", "[package]\nname = \"skipped\"\n"),
        ("crates/skipped/src/lib.rs", PARSER),
        ("crates/other/Cargo.toml", "[package]\nname = \"other\"\n"),
        ("crates/other/src/lib.rs", PARSER),
        ("crates/other/src/tests.rs", "pub fn parse(a: &str) {}\n"),
        ("crates/other/tests/t.rs", "use proptest::prelude::*;\nproptest! { fn p() {} }\n"),
        (
            "paddock.conformance.json",
            "{\"app\":\"fixture\",\"parserCrates\":[\"named\"],\"parserSkip\":[\"skipped\"]}",
        ),
    ]);
    hold("c36-bad", "C36", d.path());
}

#[test]
fn live_c36_tree_run_is_sound() {
    live_tree_sound("C36");
}
