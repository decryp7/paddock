//! C156 (an axe scan in an e2e spec runs with the page held still), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers on fixture trees (the cases of the retired `c156-axe-scan-held-still.test.mjs`) and on this
//! working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c156::scans_not_held_still;

const BARE: &str =
    "import AxeBuilder from '@axe-core/playwright';\nconst r = await new AxeBuilder({ page }).withTags(['wcag2a']).analyze();\n";

#[test]
fn c156_bad_a_scan_outside_with_page_still_is_flagged_on_its_line() {
    assert_eq!(scans_not_held_still(BARE), [2]);
    assert_eq!(
        scans_not_held_still("const b = new AxeBuilder({ page });\nawait b\n  .include(x)\n  .analyze();\n"),
        [4]
    );
    // A finished withPageStill call earlier in the file does not cover a later scan.
    assert_eq!(
        scans_not_held_still("await withPageStill(page, () => a.analyze());\nawait b.analyze();\n"),
        [2]
    );
}

#[test]
fn c156_good_scans_inside_with_page_still_comments_strings_and_a_waiver() {
    for src in [
        "const r = await withPageStill(page, () => new AxeBuilder({ page }).withTags(t).analyze());\n",
        "await withPageStill(page, () =>\n  (inc ? b.include(inc) : b)\n    .analyze(),\n);\n",
        "// new AxeBuilder({ page }).analyze() is what withPageStill wraps\n",
        "const doc = 'call .analyze() through withPageStill';\n",
        "// conformance: axe-still — the test measures the scan of a moving page\nawait b.analyze();\n",
    ] {
        assert!(scans_not_held_still(src).is_empty(), "{src}");
    }
}

#[test]
fn c156_a_waiver_without_a_reason_does_not_count() {
    assert_eq!(scans_not_held_still("// conformance: axe-still\nawait b.analyze();\n").len(), 1);
}

#[test]
fn c156_run_reads_e2e_specs_ui_specs_and_the_kit_naming_axe_builder() {
    let d = tree_of(&[
        ("apps/debrief/app/e2e/a11y.e2e.ts", BARE),
        ("ui/e2e/gallery.spec.ts", BARE),
        ("ui/projects/paddock-e2e/src/other.ts", BARE),
        ("apps/debrief/app/e2e/no-axe.e2e.ts", "await thing.analyze();\n"),
        ("apps/debrief/app/src/app/x.ts", BARE),
        ("docs/x.md", BARE),
    ]);
    hold("c156-runner", "C156", d.path());
}

#[test]
fn live_c156_tree_run_is_sound() {
    live_tree_sound("C156");
}

/// ER-33: a file the check lists but cannot read. The JavaScript check skipped it (`!text`) and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c156_an_unreadable_spec_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind(
        "c156-blind-source",
        "C156",
        &[("ui/e2e/a.spec.ts", BARE)],
        "ui/e2e/a.spec.ts",
        "JS: ctx.read is null, the file is skipped, clean",
    );
}
