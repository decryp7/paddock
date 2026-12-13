//! C15 (no installed Chrome in tests; the pinned test browser is required in CI), ported from the JavaScript host (decision 371): the
//! Rust check against the JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const W: &str = ".gitea/workflows/build.yml";

fn wf(run: &str, env: &str) -> String {
    format!("jobs:\n  t:\n    steps:\n      - name: Tests\n{env}        run: {run}\n")
}

#[test]
fn c15_the_pinned_browser_passes_and_the_installed_chrome_in_specs_and_scripts_is_an_error() {
    let good = tree_of(&[
        ("app/e2e/a.spec.ts", "const p = process.env.DEMO_TEST_BROWSER;\n"),
        ("app/src/p.spec.ts", "expect(name).toBe('chrome.exe');\n"),
    ]);
    hold("c15-good", "C15", good.path());
    let long = format!(
        "const c = \"C:\\\\Program Files\\\\Google\\\\Chrome\\\\Application\\\\chrome.exe\"; // {}\n",
        "é😀".repeat(70)
    );
    let bad = tree_of(&[
        ("app/e2e/a.spec.ts", "launch({ channel: 'chrome' });\n// channel: 'chrome'\n"),
        (
            "scripts/run.sh",
            "open \"/Applications/Google Chrome.app\"\n# google-chrome\n/usr/bin/google-chrome-stable --x\n",
        ),
        ("app/src/product.ts", "const c = '/Applications/Google Chrome.app';\n"),
        ("tests/x.ps1", &long),
        ("conformance/test/a.test.mjs", "channel: 'chrome'\n"),
        ("docs/tests/b.ts", "channel: 'chrome'\n"),
        (
            ".gitea/workflows/c.yml",
            "      - run: chrome --channel=\"chrome\"\n        with: { x: channel=\"chrome\" }\n",
        ),
    ]);
    hold("c15-bad", "C15", bad.path());
}

#[test]
fn c15_warns_when_playwright_runs_without_require_test_browser() {
    let plain = wf("npx playwright test", "");
    hold(
        "c15-no-require",
        "C15",
        tree_of(&[("app/playwright.config.ts", "export default {}"), (W, &plain)]).path(),
    );
    let env = wf("npx playwright test", "        env:\n          DEMO_REQUIRE_TEST_BROWSER: \"1\"\n");
    hold(
        "c15-require",
        "C15",
        tree_of(&[("app/playwright.config.ts", "export default {}"), (W, &env)]).path(),
    );
    // The shared install-test-browser action sets the require variable itself.
    let action = "jobs:\n  b:\n    steps:\n      - uses: decryp7/paddock/.gitea/actions/install-test-browser@v0.3.0\n";
    hold(
        "c15-action",
        "C15",
        tree_of(&[("app/playwright.config.ts", "export default {};\n"), (W, action)]).path(),
    );
}

#[test]
fn live_c15_tree_run_is_sound() {
    live_tree_sound("C15");
}
