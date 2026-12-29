//! `mask_rust`: Rust source with its comments and the insides of its string, raw-string and char literals blanked (newlines kept; one
//! blank per byte: JavaScript's twin counts UTF-16 units, as its strings do), read off rustc's own lexer (`lex::rust`). C39, C53 and C120 read positions off it. The
//! JavaScript host's `maskRust` (`conformance/src/util/rust-lexer.mjs`) is held to it by the parity tests.

/// `text` with comments and the insides of string, raw-string, byte-string, C-string and char literals blanked (newlines kept). A literal
/// that is not terminated keeps its opener and is blank to the end of the file.
pub fn mask_rust(text: &str) -> String {
    super::lex::rust::mask(text)
}
