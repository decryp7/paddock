//! C140 (every per-item opt-out of the bulk-call lint is counted in a list that only shrinks), ported from the JavaScript host
//! (decision 371): the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired
//! `c140-per-item-opt-outs.test.mjs`) and on this working tree. The list's growth against the merge base is the shared allow-list
//! reader's, tested once there (ER-22).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c140::{OptOut, opt_outs};

const ALLOW: &str = "conformance/c140-allow.json";

fn list(paths: &[&str]) -> String {
    let allow: Vec<String> = paths
        .iter()
        .map(|p| {
            format!("{{\"path\": \"{p}\", \"site\": \"per-item\", \"reason\": \"each runner answers on its own pipe\", \"count\": 1}}")
        })
        .collect();
    format!("{{\"allow\": [{}]}}", allow.join(", "))
}

#[test]
fn c140_finds_every_per_item_opt_out_with_its_line_and_reason_and_the_short_ones() {
    let text = "a();\n// per-item: each runner has its own pipe\nfor (const r of rs) await backend.ping(r);\n/* per-item: legacy */\nx();\n// per-items: not the tag\n";
    assert_eq!(
        opt_outs(text),
        [
            OptOut {
                line: 2,
                reason: "each runner has its own pipe".into(),
                short: false
            },
            OptOut {
                line: 4,
                reason: "legacy".into(),
                short: true
            },
        ]
    );
    assert!(opt_outs("const s = 'per-item: in a string';\n").is_empty());
}

#[test]
fn c140_a_crlf_comment_reads_the_same_reason() {
    assert_eq!(
        opt_outs("// per-item: each runner has its own pipe\r\nx();\r\n"),
        [OptOut {
            line: 1,
            reason: "each runner has its own pipe".into(),
            short: false
        }]
    );
}

#[test]
fn c140_listed_opt_outs_pass_unlisted_ones_and_short_reasons_are_errors() {
    let d = tree_of(&[
        (ALLOW, &list(&["apps/a/app/src/listed.store.ts"])),
        (
            "apps/a/app/src/listed.store.ts",
            "// per-item: each runner answers on its own pipe\nfor (const r of rs) await backend.ping(r);\n",
        ),
        (
            "apps/a/app/src/new.store.ts",
            "// per-item: the helper has no bulk form yet\nfor (const c of cs) await backend.wol(c);\n",
        ),
        (
            "apps/a/app/src/short.store.ts",
            "// per-item: legacy\nfor (const c of cs) await backend.wol(c);\n",
        ),
        ("apps/a/app/src/x.spec.ts", "// per-item: a spec plants the shape on purpose\n"),
        ("apps/a/e2e/y.ts", "// per-item: an e2e plants the shape on purpose\n"),
        ("ui/projects/paddock-ui/src/fine.ts", "await backend.all(ids);\n"),
    ]);
    hold("c140-runner", "C140", d.path());
}

#[test]
fn c140_positive_control_with_the_opt_out_taken_away_there_is_nothing_to_count() {
    let without = tree_of(&[
        (ALLOW, &list(&[])),
        ("apps/a/app/src/a.ts", "for (const c of cs) await backend.wol(c);\n"),
    ]);
    hold("c140-control-without", "C140", without.path());
    let with = tree_of(&[
        (ALLOW, &list(&[])),
        (
            "apps/a/app/src/a.ts",
            "// per-item: the helper has no bulk form yet\nfor (const c of cs) await backend.wol(c);\n",
        ),
    ]);
    hold("c140-control-with", "C140", with.path());
}

#[test]
fn c140_a_missing_or_broken_allow_file_is_one_finding_nothing_else() {
    let site = "// per-item: one two three\n";
    let missing = tree_of(&[("apps/a/app/src/x.ts", site)]);
    hold("c140-no-allow-file", "C140", missing.path());
    let broken = tree_of(&[("apps/a/app/src/x.ts", site), (ALLOW, "{}")]);
    hold("c140-broken-allow-file", "C140", broken.path());
}

#[test]
fn live_c140_tree_run_is_sound() {
    live_tree_sound("C140");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check already answered with an error finding at the file; the port
/// types it as "not measured".
#[cfg(unix)]
#[test]
fn c140_an_unreadable_source_is_not_measured() {
    crate::ported::blind_unreadable(
        "c140-blind-source",
        "C140",
        &[(ALLOW, &list(&[])), ("apps/a/app/src/x.ts", "// per-item: one two three\n")],
        "apps/a/app/src/x.ts",
        "JS: an error finding at the file (untyped); the port types it not-measured",
    );
}
