//! The parsers of this crate never panic on any input (conformance C36).

use paddock_tool::{Config, contract::Contract};
use std::path::Path;

const SEED: &[u8] = b"contract = \"1.0\"\n[commands]\nx = { bin = \"b\", contract = \"1.0\", class = \"wrapper\" }\n[packs]\nrules = [\"a/*/b.toml\"]\n";

#[test]
fn the_config_and_contract_parsers_never_panic() {
    let corpus = paddock_testkit::corpus(SEED);
    let config =
        |b: &[u8]| Config::parse(Path::new("/p/devkit.toml"), &String::from_utf8_lossy(b)).is_ok();
    assert!(paddock_testkit::never_panics(&corpus, config).is_empty());
    let version = |b: &[u8]| Contract::parse(&String::from_utf8_lossy(b)).is_ok();
    assert!(paddock_testkit::never_panics(&corpus, version).is_empty());
}
