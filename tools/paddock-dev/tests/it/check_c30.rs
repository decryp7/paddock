//! C30 (Rust tests do not assert on the wall clock), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

const ALLOW: &str = "conformance/c30-allow.json";

fn wrap(body: &str) -> String {
    format!("use std::time::*;\n#[test]\nfn it() {{\n{body}\n}}\n")
}

fn sleepy(body: &str) -> String {
    format!("use std::{{sync::*, thread, time::Duration}};\n#[test]\nfn it() {{\n{body}\n}}\n")
}

fn allow(entries: &str) -> String {
    format!("{{\"allow\":[{entries}]}}")
}

#[test]
fn c30_clean_files_comments_fake_clocks_and_non_test_code_pass() {
    let d = tree_of(&[
        (ALLOW, &allow("")),
        (
            "a/tests/fake.rs",
            &wrap(
                "    let clock = FakeClock::new();\n    clock.advance(Duration::from_secs(5));\n    assert_eq!(clock.monotonic(), Duration::from_secs(5));",
            ),
        ),
        (
            "a/src/helper.rs",
            "fn helper() { let t = Instant::now(); assert!(t.elapsed() < Duration::from_secs(1)); }\n",
        ),
        (
            "a/tests/comment.rs",
            &wrap(
                "    // assert!(t.elapsed() < Duration::from_secs(1));\n    let s = \"assert!(t.elapsed() < Duration::ZERO)\";\n    let t = Instant::now();\n    println!(\"{:?}\", t.elapsed());",
            ),
        ),
        (
            "a/tests/base.rs",
            &wrap(
                "    let t0 = Instant::now();\n    assert!(tracker.terminated(\"main\", t0 + Duration::from_secs(1)));\n    assert_eq!(t.current(t0 + Duration::from_secs(2)), None);",
            ),
        ),
        (
            "a/tests/guard.rs",
            &wrap("    let t = Instant::now();\n    // conformance: hang-guard\n    assert!(t.elapsed() < Duration::from_secs(30));"),
        ),
        (
            "a/tests/nothreads.rs",
            &sleepy("    thread::sleep(Duration::from_millis(5));\n    assert!(true);"),
        ),
        (
            "a/tests/waived.rs",
            &sleepy(
                "    let h = thread::spawn(|| work());\n    // conformance: hang-guard — the OS has no event for this\n    thread::sleep(Duration::from_millis(5));",
            ),
        ),
        (
            "a/tests/close.rs",
            &wrap(
                "    b.close();\n    assert!(!dir.exists());\n    assert!(s.close(id));\n    assert!(!b.close_gracefully(Duration::ZERO));\n    assert!( ! b.close_gracefully(Duration::ZERO), \"forced\");\n    assert!(window.close_all());",
            ),
        ),
        (
            "a/tests/grace_ok.rs",
            &wrap(
                "    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(40)));\n    // conformance: grace-free — it ended already\n    assert!(b.close(), \"a second close\");",
            ),
        ),
        ("a/notes.txt", "assert!(t.elapsed() < Duration::from_secs(1));\n"),
    ]);
    hold("c30-good", "C30", d.path());
}

#[test]
fn c30_wall_clock_assertions_hang_guards_and_the_ci_budget() {
    let d = tree_of(&[
        (ALLOW, &allow("")),
        (
            "a/tests/elapsed.rs",
            &wrap(
                "    let t = Instant::now();\n    work();\n    assert!(t.elapsed() < Duration::from_millis(700));\n    let took = t.elapsed();\n    assert!(took <= Duration::from_secs(1), \"slow\");\n    assert!(SystemTime::now().duration_since(a).unwrap().as_secs() > 3);",
            ),
        ),
        (
            "a/tests/tokio.rs",
            "#[tokio::test]\nasync fn a() { let s = Instant::now(); assert!(s.elapsed() < Duration::from_secs(2)); }\n",
        ),
        (
            "a/tests/multi.rs",
            "#[test]\nfn multi() {\n    assert!(\n        start.elapsed()\n            < Duration::from_secs(2)\n    );\n    assert!(\n        Instant::now() - s\n            < Duration::from_secs(2)\n    );\n}\n",
        ),
        (
            "a/tests/tight.rs",
            &wrap(
                "    let t = Instant::now();\n    assert!(t.elapsed() < Duration::from_secs(2)); // conformance: hang-guard\n    // conformance: hang-guard — a broken fake must fail the test\n    assert!(t.elapsed() < Duration::from_secs(60));\n    // conformance: hang-guard\n    assert!(t.elapsed() < Duration::from_secs(1_0));\n    // conformance: hang-guard\n    assert!(t.elapsed() < Duration::from_secs(7) + Duration::from_millis(90_0));",
            ),
        ),
        (
            "a/tests/long.rs",
            &wrap(
                "    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(120)));\n    // conformance: hang-guard\n    assert!(b.close_gracefully(Duration::from_millis(200)));\n    // conformance: hang-guard\n    assert!(b.close_gracefully(Duration::from_secs(999_999_999_999)));",
            ),
        ),
    ]);
    hold("c30-clock", "C30", d.path());
}

#[test]
fn c30_grace_period_assertions_are_errors_and_sleeps_in_threaded_tests_are_findings() {
    let d = tree_of(&[
        (ALLOW, &allow("")),
        (
            "a/tests/close.rs",
            &wrap(
                "    assert!(b.close(), \"ends by itself\");\n    assert!(b.close_gracefully(Duration::from_secs(5)));\n    // conformance: hang-guard\n    assert!(b.close());\n    // conformance: grace-free\n    assert!(b.close());\n    assert_eq!(store.close(), Ok(()));",
            ),
        ),
        (
            "a/tests/sleep.rs",
            &sleepy(
                "    let h = thread::spawn(|| work());\n    thread::sleep(Duration::from_millis(50));\n    h.join().unwrap();\n    let flag = Arc::new(AtomicBool::new(false));\n    std::thread::sleep(Duration::from_millis(5));\n    // conformance: hang-guard\n    thread::sleep(Duration::from_millis(5));\n    thread::sleep(Duration::from_millis(5)); // conformance: hang-guard - ok",
            ),
        ),
        (
            "a/tests/usesleep.rs",
            "use std::thread::sleep;\n#[test]\nfn t() { let (tx, rx) = std::sync::mpsc::channel(); sleep(d); }\n",
        ),
        ("a/tests/notest.rs", "fn helper() { thread::spawn(|| thread::sleep(d)); }\n"),
        (
            "a/tests/é😀.rs",
            &sleepy(
                "    let h = thread::spawn(|| work()); // é😀 é😀 é😀\n    thread::sleep(Duration::from_millis(5)); // é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀 é😀",
            ),
        ),
    ]);
    hold("c30-grace-sleep", "C30", d.path());
}

#[test]
fn c30_typescript_specs_read_date_and_performance_differences() {
    let spec = |body: &str| format!("import {{ it, expect }} from 'vitest';\nit('x', async () => {{\n{body}\n}});\n");
    let d = tree_of(&[
        (ALLOW, &allow("")),
        (
            "app/src/a.spec.ts",
            &spec("  const t0 = Date.now();\n  await work();\n  expect(Date.now() - t0).toBeLessThan(700);"),
        ),
        (
            "app/src/b.test.ts",
            &spec(
                "  const start = performance.now();\n  await work();\n  const took = performance.now() - start;\n  expect(took).toBeLessThanOrEqual(50);",
            ),
        ),
        (
            "app/e2e/c.ts",
            &spec("  const a = Date.now();\n  const b = Date.now();\n  expect(b - a).toBeGreaterThan(5);"),
        ),
        (
            "app/src/fake.spec.ts",
            &spec("  vi.useFakeTimers();\n  const t0 = Date.now();\n  expect(Date.now() - t0).toBeLessThan(700);"),
        ),
        (
            "app/src/clock.spec.ts",
            &spec("  await page.clock.install();\n  const t0 = Date.now();\n  expect(Date.now() - t0).toBeLessThan(700);"),
        ),
        (
            "app/src/plain.spec.ts",
            &spec("  const id = Date.now();\n  expect(id).toBeGreaterThan(0);\n  expect(items.length - 1).toBeLessThan(3);"),
        ),
        (
            "app/src/comment.spec.ts",
            &spec("  // expect(Date.now() - t0).toBeLessThan(700);\n  const s = \"Date.now() - t0\";"),
        ),
        (
            "app/src/guard.spec.ts",
            &spec(
                "  const t0 = Date.now();\n  // conformance: hang-guard\n  expect(Date.now() - t0).toBeLessThan(60_000);\n  expect(Date.now() - t0).toBeLessThan(2000); // conformance: hang-guard\n  expect(Date.now() - t0).toBeCloseTo(5, 1); // conformance: hang-guard",
            ),
        ),
        (
            "app/src/app.ts",
            &spec("  const t0 = Date.now();\n  expect(Date.now() - t0).toBeLessThan(700);"),
        ),
    ]);
    hold("c30-ts", "C30", d.path());
}

#[test]
fn c30_the_allow_list_admits_listed_sites_and_reports_the_rest() {
    const SITE: &str = "assert!(t.elapsed() < Duration::from_millis(700));";
    let two = wrap(&format!("    let t = Instant::now();\n    {SITE}\n    work();\n    {SITE}"));
    let entry = |path: &str, count: u32| {
        format!("{{\"path\":\"{path}\",\"site\":\"{SITE}\",\"reason\":\"listed in a test fixture\",\"count\":{count}}}")
    };
    // count 1 covers one of two sites; the entry for a file with no site is stale; a close() assertion is never listable.
    let d = tree_of(&[
        (
            ALLOW,
            &allow(
                &[
                    entry("a/tests/bad.rs", 1),
                    entry("a/tests/ok.rs", 2),
                    entry("a/tests/none.rs", 1),
                    entry("a/tests/c.rs", 1),
                ]
                .join(","),
            ),
        ),
        ("a/tests/bad.rs", &two),
        ("a/tests/ok.rs", &two),
        ("a/tests/new.rs", &two),
        ("a/tests/none.rs", &wrap("    assert!(true);")),
        ("a/tests/c.rs", &wrap("    assert!(b.close());")),
    ]);
    hold("c30-allow", "C30", d.path());
    // A broken or missing list is one check-broken finding and nothing else.
    hold("c30-no-list", "C30", tree_of(&[("a/tests/bad.rs", &two)]).path());
    // A list that is not JSON: the JavaScript host words the parser's error its own way (V8's), so only the outcome is held.
    let broken = tree_of(&[(ALLOW, "nope"), ("a/tests/bad.rs", &two)]);
    let got = crate::ported::rust_answer("C30", broken.path(), "fixture");
    assert_eq!(got["findings"].as_array().map(Vec::len), Some(1), "{got}");
    assert_eq!(got["findings"][0]["outcome"], "check-broken", "{got}");
}

#[test]
fn live_c30_tree_run_is_sound() {
    live_tree_sound("C30");
}
