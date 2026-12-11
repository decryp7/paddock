//! C71 (tests do not settle on real time), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees (the three baselines included) and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const CONF: &str = "{\"app\":\"fixture\",\"timingLint\":true}";
const B: &str = "conformance/baselines/C71.json";
const W: &str = "conformance/baselines/C71-waits.json";
const R: &str = "conformance/baselines/C71-races.json";

fn empty() -> String {
    "{\"sites\":[]}".to_string()
}

#[test]
fn c71_the_check_is_opt_in() {
    let d = tree_of(&[
        ("paddock.conformance.json", "{\"app\":\"fixture\"}"),
        ("a/x.spec.ts", "await page.waitForTimeout(5);\n"),
    ]);
    hold("c71-off", "C71", d.path());
}

#[test]
fn c71_typescript_sleeps_waivers_clocks_and_counts() {
    let e = empty();
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (B, &e),
        (W, &e),
        (R, &e),
        (
            "app/e2e/a.spec.ts",
            "await page.waitForTimeout(500);\n// await page.waitForTimeout(500);\nconst s = 'waitForTimeout(1)';\nawait new Promise(r => setTimeout(r, 50));\nawait sleep(10);\nrequestAnimationFrame(() => 1);\n",
        ),
        (
            "app/e2e/b.spec.ts",
            "await page.waitForTimeout(500); // conformance: hang-guard — a 20 s bound\n// conformance: hang-guard — 5 s bound\nawait page.waitForTimeout(500);\n",
        ),
        (
            "app/e2e/c.spec.ts",
            "describe('a', () => {\n  it('x', async () => {\n    useTestClock();\n    await sleep(5);\n  });\n  it('y', async () => {\n    await sleep(5);\n  });\n});\n",
        ),
        (
            "app/e2e/d.spec.ts",
            "const n = await rows.count();\nawait rows.nth(n - 1).click();\nawait rows.nth(0).click();\nfor (let i = 0; i < n; i++) {\n  await rows.nth(i).click();\n}\n",
        ),
        ("app/src/not-a-test.ts", "await page.waitForTimeout(500);\n"),
        ("node_modules/x/y.spec.ts", "await page.waitForTimeout(500);\n"),
    ]);
    hold("c71-ts", "C71", d.path());
}

#[test]
fn c71_rust_sleeps_only_in_test_code() {
    let e = empty();
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (B, &e),
        (W, &e),
        (R, &e),
        (
            "crates/c/tests/s.rs",
            "fn t() {\n    std::thread::sleep(d);\n    tokio::time::sleep(d).await;\n    thread::sleep(FakeClock::new());\n    // thread::sleep(d);\n}\n",
        ),
        (
            "crates/c/src/lib.rs",
            "fn p() { std::thread::sleep(d); }\n#[cfg(test)]\nmod tests {\n    fn t() { std::thread::sleep(d); }\n    // conformance: hang-guard — 30 s bound\n    fn u() { std::thread::sleep(d); }\n}\n",
        ),
        (
            "crates/c/src/bare.rs",
            "use std::thread::sleep;\n#[cfg(test)]\nmod tests {\n    fn t() { sleep(d); x.sleep(d); a::sleep(d); }\n}\n",
        ),
        ("crates/c/src/q_tests.rs", "fn t() { thread::sleep(d); }\n"),
        (
            "crates/paddock-testkit/src/lib.rs",
            "#[cfg(test)]\nmod t { fn a() { thread::sleep(d); } }\n",
        ),
    ]);
    hold("c71-rust", "C71", d.path());
}

#[test]
fn c71_fixed_budgets_and_state_races() {
    let e = empty();
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (B, &e),
        (W, &e),
        (R, &e),
        (
            "crates/c/tests/w.rs",
            "fn t() {\n    wait_until(Duration::from_secs(5), || ready());\n    wait_until(Duration::from_secs(60), || ready());\n    wait_until(Duration::from_millis(900), || a());\n    let cfg = S { connect_timeout: Duration::from_secs(2), ready: 1 };\n    // conformance: expiry-under-test — it examines the window\n    wait_for(Duration::from_secs(1), || x());\n    wait_until(FakeClock::new(), Duration::from_secs(1));\n}\n",
        ),
        (
            "crates/c/tests/r.rs",
            "fn t() {\n    wait_until(T, || h.state().ready);\n    assert_eq!(h.state().port, 1);\n    wait_until(T, || h.state().ready);\n    assert!(h.state().ready);\n    wait_until(T, || h.a());\n    assert!(h.b().is_none());\n    wait_until(T, || h.a());\n    // conformance: ordered — b is written before a\n    assert!(h.state().b);\n}\n",
        ),
        (
            "app/e2e/w.spec.ts",
            "await vi.waitFor(() => x, { timeout: 5000 });\nawait expect.poll(() => y, { timeout: 90000 }).toBe(1);\nawait expect(a).toPass({ timeout: 1_000 });\n// conformance: expiry-under-test — window\nawait waitFor(() => z, { timeout: 100 });\n",
        ),
        (
            "app/e2e/r.spec.ts",
            "await vi.advanceTimersByTimeAsync(10);\nconst next = { ...store.status() };\nawait settle();\nexpect(store.status().a).toBe(1);\nconst again = { ...store.status() };\n",
        ),
    ]);
    hold("c71-waits-races", "C71", d.path());
}

#[test]
fn c71_playwright_retries_need_failonflakytests() {
    let e = empty();
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (B, &e),
        (W, &e),
        (R, &e),
        (
            "a/playwright.config.ts",
            "export default {\n  retries: process.env.CI ? 2 : 0,\n};\n",
        ),
        ("b/playwright.config.ts", "export default { retries: 2, failOnFlakyTests: true };\n"),
        ("c/playwright.config.ts", "export default { retries: 0 };\n"),
        (
            "d/playwright.gallery.config.mjs",
            "export default { retries: 1, failOnFlakyTests: false };\n",
        ),
    ]);
    hold("c71-retries", "C71", d.path());
}

#[test]
fn c71_baselines_known_stale_missing_and_broken() {
    let sites = "app/e2e/a.spec.ts";
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (sites, "await page.waitForTimeout(500);\nawait page.waitForTimeout(600);\n"),
        (
            B,
            "{\"sites\":[{\"file\":\"app/e2e/a.spec.ts\",\"line\":1,\"hash\":\"0000000000000000\"},{\"file\":\"gone.spec.ts\",\"line\":3,\"hash\":\"1111111111111111\"}]}",
        ),
    ]);
    hold("c71-baselines", "C71", d.path());
}

#[test]
fn c71_a_baseline_that_is_not_json_is_a_check_broken_finding_not_a_crash() {
    // The JavaScript check crashed here; the Rust one reports the file and goes on (ER-33).
    let d = tree_of(&[
        ("paddock.conformance.json", CONF),
        (B, &empty()),
        (W, "{not json"),
        (R, &empty()),
        ("app/e2e/a.spec.ts", "await page.waitForTimeout(500);\n"),
    ]);
    let got = crate::ported::rust_answer("C71", d.path(), "fixture");
    let broken: Vec<&serde_json::Value> = got["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["outcome"] == "check-broken")
        .collect();
    assert_eq!(broken.len(), 1, "{got}");
    assert_eq!(broken[0]["file"], W, "{got}");
}

#[test]
fn live_c71_tree_run_is_sound() {
    live_tree_sound("C71");
}
