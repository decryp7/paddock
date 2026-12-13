//! C115 (a cleanup touches only its own items), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const B: &str = "conformance/baselines/C115.json";

#[test]
fn c115_scoped_cleanups_waivers_and_unscoped_sites() {
    let d = tree_of(&[
        (B, "{\"sites\":[]}"),
        (
            "scripts/a.sh",
            "#!/bin/sh\nrm -rf \"$DIR\"\nrm -rf \"${DIR:?}\"\nrm -rf /tmp/x/\"$NAME\"\nrm -rf \"$(mktemp -d)\"\n",
        ),
        (
            "scripts/b.sh",
            "# conformance: unscoped-cleanup — the folder is a fresh mktemp\nrm -rf \"$TMP\"\nrm -rf \"$OTHER\" # conformance: unscoped-cleanup\n",
        ),
        (
            "scripts/c.sh",
            "rm -rf $HOME\nrm -r \"$A\" \"$B\"\nrm -f \"$FILE\"\nfind \"$D\" -delete\n",
        ),
        (
            "scripts/d.ps1",
            "Remove-Item -Recurse -Force $Dir\nRemove-Item -Recurse -Force \"$Dir\\*\"\n",
        ),
        ("README.md", "rm -rf \"$DIR\"\n"),
    ]);
    hold("c115-sites", "C115", d.path());
}

#[test]
fn c115_the_baseline_known_stale_missing_and_broken() {
    let d = tree_of(&[
        (
            B,
            "{\"sites\":[{\"file\":\"scripts/gone.sh\",\"line\":2,\"hash\":\"0000000000000000\"}]}",
        ),
        ("scripts/a.sh", "rm -rf \"$DIR\"\n"),
    ]);
    hold("c115-stale", "C115", d.path());
    let missing = tree_of(&[("scripts/a.sh", "rm -rf \"$DIR\"\n")]);
    hold("c115-nolist", "C115", missing.path());
}

#[test]
fn c115_a_baseline_that_is_not_json_is_a_check_broken_finding() {
    let d = tree_of(&[(B, "{nope"), ("scripts/a.sh", "rm -rf \"$DIR\"\n")]);
    let got = crate::ported::rust_answer("C115", d.path(), "fixture");
    let broken = got["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["outcome"] == "check-broken")
        .count();
    assert_eq!(broken, 1, "{got}");
}

#[test]
fn live_c115_tree_run_is_sound() {
    live_tree_sound("C115");
}
