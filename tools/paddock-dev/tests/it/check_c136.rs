//! C136 (a unit test that starts a live mock feed runs it on a clock the test moves), ported from the JavaScript host (decision 371): the
//! Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c136-unit-live-feeds.test.mjs`) and on
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c136::live_starts;

const TICKS: &str = "starts a live mock feed on the page's timers";

fn lines(t: &str) -> Vec<usize> {
    live_starts(t).into_iter().map(|f| f.line).collect()
}

#[test]
fn c136_bad_a_feed_that_ticks_on_the_page_timers_in_one_line_or_many() {
    let text = [
        "it('a', async () => {",
        "  const a = new MockBackend({ latency: false, liveMs: 25 });",
        "});",
        "it('b', async () => {",
        "  const b = new MockBackend({",
        "    latency: false,",
        "    dataset: tinyDataset,",
        "    liveMs: 250,",
        "  });",
        "});",
        "",
    ]
    .join("\n");
    let found = live_starts(&text);
    assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), [2, 8]);
    assert_eq!(found[0].why, format!("{TICKS} (`liveMs: 25`)"));
    assert_eq!(found[1].why, format!("{TICKS} (`liveMs: 250`)"));
    assert_eq!(lines("it('s', () => { const s = synthetic(5000, { liveMs: 25 }); });\n"), [1]);
}

#[test]
fn c136_good_a_feed_too_slow_to_tick_an_options_parser_a_comment() {
    for src in [
        "it('x', () => { new MockBackend({ liveMs: 100_000 }); new MockBackend({ liveMs: 100000 }); });\n",
        "it('x', () => {\n  expect(parse('?mockLiveMs=300')).toEqual({\n    liveMs: 300,\n  });\n});\n",
        "// new MockBackend({ liveMs: 25 })\n",
        "it('x', () => { bridge.onLive('summary', fn); });\n",
    ] {
        assert!(lines(src).is_empty(), "{src}");
    }
}

#[test]
fn c136_judges_each_call_by_itself() {
    assert_eq!(
        lines("import { ManualClock } from '../testing/manual-clock';\nit('a', () => {\n  new MockBackend({ liveMs: 25 });\n});\n"),
        [3]
    );
    assert!(lines("it('a', () => {\n  const c = new ManualClock();\n  new MockBackend({ liveMs: 25, clock: c });\n});\n").is_empty());
    assert!(lines("it('a', () => {\n  const clock = new ManualClock();\n  new MockBackend({ liveMs: 25, clock });\n});\n").is_empty());
    assert!(lines("it('a', () => {\n  new MockBackend({ clock, liveMs: 25 });\n});\n").is_empty());
    // a helper outside every it() with no clock is flagged, whatever the file imports
    assert_eq!(
        lines("import { ManualClock } from 'x';\nasync function live() {\n  const b = synthetic(5000, { liveMs: 25 });\n}\n"),
        [3]
    );
    // a clock in another call or another block covers nothing
    assert_eq!(
        lines("it('a', () => {\n  new MockBackend({ clock });\n});\nit('b', () => {\n  new MockBackend({ liveMs: 25 });\n});\n"),
        [5]
    );
}

#[test]
fn c136_fake_timers_cover_the_it_block_and_an_enclosing_before_each_not_another_describe() {
    assert!(lines("it('a', () => {\n  vi.useFakeTimers();\n  new MockBackend({ liveMs: 25 });\n});\n").is_empty());
    assert!(
        lines("describe('x', () => {\n  beforeEach(() => {\n    vi.useFakeTimers();\n  });\n  it('a', () => {\n    new MockBackend({ liveMs: 25 });\n  });\n});\n")
            .is_empty()
    );
    let other = "describe('x', () => {\n  beforeEach(() => {\n    vi.useFakeTimers();\n  });\n  it('a', () => {});\n});\ndescribe('y', () => {\n  it('b', () => {\n    new MockBackend({ liveMs: 25 });\n  });\n});\n";
    assert_eq!(lines(other), [9]);
    let elsewhere = "describe('x', () => {\n  it('a', () => {\n    vi.useFakeTimers();\n  });\n  it('b', () => {\n    new MockBackend({ liveMs: 25 });\n  });\n});\n";
    assert_eq!(lines(elsewhere), [6]);
}

#[test]
fn c136_a_one_line_before_each_covers_its_own_describe_only_and_system_mock_clock_covers_nothing() {
    let one_line = "describe('x', () => {\n  beforeEach(() => vi.useFakeTimers());\n  it('a', () => {});\n});\ndescribe('y', () => {\n  it('b', () => {\n    new MockBackend({ liveMs: 25 });\n  });\n});\n";
    assert_eq!(lines(one_line), [7]);
    assert!(lines("describe('x', () => {\n  beforeEach(() => vi.useFakeTimers());\n  it('a', () => {\n    new MockBackend({ liveMs: 25 });\n  });\n});\n").is_empty());
    assert_eq!(
        lines("it('a', () => {\n  new MockBackend({ liveMs: 25, clock: systemMockClock });\n});\n"),
        [2]
    );
    assert!(lines("it('a', () => {\n  new MockBackend({ liveMs: 25, clock: manual });\n});\n").is_empty());
}

#[test]
fn c136_reads_literals_only() {
    assert!(lines("const LIVE_MS = 25;\nit('a', () => {\n  new MockBackend({ liveMs: LIVE_MS });\n});\n").is_empty());
}

#[test]
fn c136_through_the_runner_unit_specs_only() {
    let d = tree_of(&[
        ("apps/a/src/a.spec.ts", "it('x', () => {\n  new MockBackend({ liveMs: 20 });\n});\n"),
        (
            "apps/a/src/held.spec.ts",
            "it('x', () => {\n  const clock = new ManualClock();\n  new MockBackend({ liveMs: 20, clock });\n});\n",
        ),
        ("apps/a/e2e/e.spec.ts", "it('x', () => {\n  new MockBackend({ liveMs: 20 });\n});\n"),
        ("apps/a/src/b.ts", "const b = new MockBackend({ liveMs: 20 });\n"),
    ]);
    hold("c136-runner", "C136", d.path());
}

#[test]
fn live_c136_tree_run_is_sound() {
    live_tree_sound("C136");
}

/// ER-33: a spec the check lists but cannot read. The JavaScript check reported an error ("not measured: the file cannot be read") of
/// its own; the port gives the host's typed not-measured outcome.
#[cfg(unix)]
#[test]
fn c136_an_unreadable_spec_is_not_measured() {
    crate::ported::blind(
        "c136-blind-source",
        "C136",
        &[("apps/a/src/a.spec.ts", "it('x', () => {\n  new MockBackend({ liveMs: 20 });\n});\n")],
        "apps/a/src/a.spec.ts",
        "JS: an error finding of its own, not measured: the file cannot be read",
    );
}
