//! C16 (no test or mock hard-codes the current app version), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, options, tree_of};
use paddock_dev::check::{registry, run_checks};

const TAURI: (&str, &str) = ("app/src-tauri/tauri.conf.json", r#"{"productName":"Demo","version":"0.4.2"}"#);

#[test]
fn c16_the_version_read_from_its_source_and_another_thing_with_the_number_pass() {
    let d = tree_of(&[
        TAURI,
        (
            "app/src/app/settings.spec.ts",
            "expect(about.textContent).toMatch(/Version \\d+\\.\\d+\\.\\d+/); const v = APP_VERSION;\n",
        ),
        ("app/src/app/plugins.spec.ts", "const plugin = { id: 'x', version: '0.4.2' };\n"),
        ("app/src/main.ts", "const appVersion = '0.4.2';\n"),
        ("app/src/a.generated.spec.ts", "expect(appVersion).toBe('0.4.2');\n"),
        ("other/b.spec.ts", "expect(appVersion).toBe('0.4.2');\n"),
    ]);
    hold("c16-good", "C16", d.path());
}

#[test]
fn c16_a_spec_asserting_the_literal_and_a_mock_assigning_it_are_errors() {
    // Cut at 90 UTF-16 units between two characters (a cut inside a surrogate pair is written differently by the two hosts' JSON).
    let long = format!("// x\n  expect(appVersion).toBe('0.4.2'); x/* {} */\n", "é😀".repeat(60));
    let d = tree_of(&[
        TAURI,
        (
            "app/src/app/settings.spec.ts",
            "expect(el.textContent).toContain('Version 0.4.2');\n// Version 0.4.2\n * appVersion '0.4.2'\n",
        ),
        (
            "app/src/app/core/mock-backend.ts",
            "reply('appInfo', () => ({ version: '0.4.2', os: 'mac' }));\nconst x = { currentVersion: \"v0.4.2\" };\n",
        ),
        ("app/e2e/about.ts", &long),
        ("app/src-tauri/tests/c.mjs", "const info = {};\nconst s = `0.4.2`; // about\n"),
        (
            "app/src/mocks/d.ts",
            "const status = 'updating';\nconst a = { version: '0.4.2' };\n",
        ),
    ]);
    hold("c16-bad", "C16", d.path());
}

#[test]
fn c16_fails_closed_when_the_version_cannot_be_read() {
    hold("c16-no-version", "C16", tree_of(&[("a.txt", "x")]).path());
    let pkg = tree_of(&[
        ("app/package.json", r#"{"version":"0.0.0"}"#),
        ("CHANGELOG.md", "# Changelog\n\n## [1.5.0] - 2026-01-01\n"),
        ("app/x.spec.ts", "expect(appVersion).toBe('1.5.0');\n"),
    ]);
    hold("c16-changelog-version", "C16", pkg.path());
}

/// The next file with a version may name another one, so it doesn't answer for a broken file.
#[test]
fn c16_a_broken_version_file_is_not_looked_at() {
    let d = tree_of(&[
        ("app/src-tauri/tauri.conf.json", "{ nope"),
        ("app/package.json", r#"{"version":"1.5.0"}"#),
        ("app/x.spec.ts", "expect(appVersion).toBe('1.5.0');\n"),
    ]);
    let r = run_checks(&options("C16", d.path(), "fixture"), &registry()).unwrap();
    let got: Vec<_> = r.findings.iter().map(|f| (f.file.as_str(), f.outcome)).collect();
    assert_eq!(
        got,
        [(
            "app/src-tauri/tauri.conf.json",
            Some(paddock_dev::check::outcome::Outcome::NotMeasured)
        )],
        "{:?}",
        r.findings
    );
}

#[test]
fn live_c16_tree_run_is_sound() {
    live_tree_sound("C16");
}
