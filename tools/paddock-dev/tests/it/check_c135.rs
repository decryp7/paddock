//! C135 (the test leak detector is switched off only where listed), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers on fixture trees (the cases of the retired `c135-leak-detector-opt-outs.test.mjs`) and on this
//! working tree. The list's growth against the merge base is the shared allow-list reader's, tested once there (ER-22).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c135::{OptOut, faked_roots, opt_outs};

const ALLOW: &str = "conformance/c135-allow.json";

fn list(entries: &[&str]) -> String {
    let allow: Vec<String> = entries
        .iter()
        .map(|p| format!("{{\"path\": \"{p}\", \"site\": \"mode: 'off'\", \"reason\": \"a suite that leaks on purpose\", \"count\": 1}}"))
        .collect();
    format!("{{\"allow\": [{}]}}", allow.join(", "))
}

#[test]
fn c135_mode_off_and_skip_in_the_call_are_found_with_their_lines_fail_and_report_are_not() {
    let text = "installLeakDetector({ mode: 'fail' });\ninstallLeakDetector({\n  mode: 'off',\n});\ninstallLeakDetector({ skip: ['timer'] });\ninstallLeakDetector();\n";
    assert_eq!(
        opt_outs(text),
        [
            OptOut {
                line: 2,
                site: "mode: 'off'"
            },
            OptOut { line: 5, site: "skip:" }
        ]
    );
    assert!(opt_outs("const x = { mode: 'off' };\n").is_empty());
}

#[test]
fn c135_a_spec_that_fakes_a_testbed_root_with_ng_version_is_flagged() {
    assert_eq!(
        faked_roots("tab.setAttribute('ng-version', 'x');\nconst a = 1;\nhtml = '<div ng-version=\"0\">';\n"),
        [1, 3]
    );
    assert!(faked_roots("el.closest('[ng-version]')\n").is_empty());
}

#[test]
fn c135_listed_opt_outs_pass_others_are_errors_and_a_stale_entry_is_a_warning() {
    let d = tree_of(&[
        (ALLOW, &list(&["apps/a/src/leaky.spec.ts", "apps/a/src/gone.spec.ts"])),
        (
            "apps/a/src/leaky.spec.ts",
            "describe('x', () => {\n  installLeakDetector({ mode: 'off' });\n});\n",
        ),
        (
            "apps/a/src/other.spec.ts",
            "installLeakDetector({ mode: 'off' });\ninstallLeakDetector({ skip: ['timer'] });\n",
        ),
        ("apps/a/src/fine.ts", "installLeakDetector({ mode: 'fail' });\n"),
        ("apps/a/src/gone.spec.ts", "nothing\n"),
        ("apps/a/node_modules/x.ts", "installLeakDetector({ mode: 'off' });\n"),
        ("docs/x.ts", "installLeakDetector({ mode: 'off' });\n"),
    ]);
    hold_without_base_note("c135-runner", d.path());
}

#[test]
fn c135_a_spec_that_fakes_a_root_is_an_error_a_non_spec_is_not() {
    let d = tree_of(&[
        (ALLOW, &list(&[])),
        ("apps/a/src/x.spec.ts", "tab.setAttribute('ng-version', 'leftover');\n"),
        ("apps/a/src/x.ts", "el.setAttribute('ng-version', 'y');\n"),
    ]);
    hold("c135-ng-version", "C135", d.path());
}

#[test]
fn c135_a_missing_or_broken_allow_file_is_one_finding_nothing_else() {
    let site = "installLeakDetector({ mode: 'off' });\n";
    let missing = tree_of(&[("apps/a/src/x.spec.ts", site)]);
    hold("c135-no-allow-file", "C135", missing.path());
    let broken = tree_of(&[("apps/a/src/x.spec.ts", site), (ALLOW, "{}")]);
    hold("c135-broken-allow-file", "C135", broken.path());
}

#[test]
fn live_c135_tree_run_is_sound() {
    live_tree_sound("C135");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check already answered with an error finding at the file; the port
/// types it as "not measured".
#[cfg(unix)]
#[test]
fn c135_an_unreadable_source_is_not_measured() {
    crate::ported::blind_unreadable(
        "c135-blind-source",
        "C135",
        &[
            (ALLOW, &list(&[])),
            ("apps/a/src/x.spec.ts", "installLeakDetector({ mode: 'off' });\n"),
        ],
        "apps/a/src/x.spec.ts",
        "JS: an error finding at the file (untyped); the port types it not-measured",
    );
}

/// [`hold`] for a tree whose allow list is not empty: the JavaScript check also warns that the list's shrink-only rule is not enforced
/// when the tree has no merge base; the shared Rust reader says it only where it compares (a tree outside git is never compared), so
/// that one JavaScript warning is left out of the comparison.
fn hold_without_base_note(case: &str, root: &std::path::Path) {
    use crate::ported::{js_answer, js_module_present, rust_answer};
    let got = crate::recorded::scrub(rust_answer("C135", root, "fixture"));
    if js_module_present("C135") {
        let mut js = crate::recorded::scrub(js_answer("C135", root, "fixture"));
        let kept: Vec<_> = js["findings"]
            .as_array()
            .unwrap()
            .iter()
            // message-filter: the one JavaScript-only note named above, which has no typed field on the JS side
            .filter(|f| {
                !f["message"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with("the list's shrink-only rule is not enforced here")
            })
            .cloned()
            .collect();
        let dropped = js["findings"].as_array().unwrap().len() - kept.len();
        js["findings"] = serde_json::Value::Array(kept);
        js["warnings"] = serde_json::json!(js["warnings"].as_u64().unwrap() - dropped as u64);
        assert_eq!(got, js, "C135 on {case}: the Rust and JavaScript checks differ");
    }
    let want = crate::recorded::expect(case, &got);
    assert_eq!(got, want, "C135 on {case}");
}
