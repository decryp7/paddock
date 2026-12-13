//! C136: a unit test that starts a live mock feed runs it on a clock the test moves (ER-21 class "a test asserts a value while a live
//! mock feed keeps changing it"; instance: Debrief's events-grid live tail, run 8191; related, in e2e, the Dyno row menu under live
//! updates, which the e2e kit's `pauseLive` / `withLivePaused` cover). Common practice for a feed on timers is a clock the test advances
//! (Debrief's `ManualClock` in apps/debrief/app/src/testing/manual-clock.ts, which every `MockBackend` takes as `clock`) or Vitest's fake
//! timers, never the page's real ones.
//!
//! Flagged: a `MockBackend(` or `synthetic(` call in a unit spec (`*.spec.ts` under `apps/` or `ui/`, not an e2e folder) whose options
//! (any number of lines) have `liveMs: <literal>` below one second, a feed that ticks on the page's own timers (a long `liveMs` never
//! ticks and is not flagged; only literals are judged, a `liveMs` held in a constant is not read). Each call is judged by itself: it is
//! covered when its own options have `clock:` or the shorthand `clock`, or when its `it(` / `test(` block, or a `beforeEach` that
//! encloses it, calls `useFakeTimers`. A mention of `ManualClock` elsewhere in the file (an import) covers nothing, and neither does
//! `clock: systemMockClock` (the page's real timers). Findings are errors: blocking (mode gate) since its first green run on the real
//! tree, ci.yml run 9065 (11cd82593, 2026-11-25; ER-41). A spec that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C136-unit-live-feeds.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c136-*.json` and `tests/it/check_c136.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{is_js_space, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static SPEC: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:apps|ui)/.*\.spec\.ts$"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)(?:node_modules|dist|e2e)/"));
static FAKES: LazyLock<Regex> = LazyLock::new(|| rx(r"\buseFakeTimers\s*\("));
static CLOCK_OPTION: LazyLock<Regex> = LazyLock::new(|| rx(r"\bclock\b\s*[:,}]"));
static SYSTEM_CLOCK: LazyLock<Regex> = LazyLock::new(|| rx(r"\bclock\s*:\s*systemMockClock\b"));
static BEFORE_EACH: LazyLock<Regex> = LazyLock::new(|| rx(r"^(\s*)beforeEach\s*\("));
static BLOCK: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:it|test)(?:\.\w+)*\s*\("));
static CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:\bMockBackend\b\s*\(|\bsynthetic\s*\()"));
// JavaScript's `(?![_\d])` after `\b` is implied: a `\b` after a digit already means no word character follows.
static LIVE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bliveMs\s*:\s*(\d{1,3})\b"));
static CLOSES: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*\}"));
static COMMENT_LINE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?://|\*)"));
const FIX: &str = "Run the feed on a clock the test moves: `new MockBackend({ liveMs, clock })` with a `ManualClock` and `await clock.advance(ms)` per tick (apps/debrief/app/src/testing/manual-clock.ts), or `vi.useFakeTimers()`.";

/// One ticking live-feed start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveStart {
    /// The 1-based line of its `liveMs`.
    pub line: usize,
    /// Why it is flagged.
    pub why: String,
}

fn line_of(text: &str, byte: usize) -> usize {
    text[..byte].matches('\n').count() + 1
}

/// The byte just past the parenthesis that closes the call whose opening parenthesis ends at `from` (JavaScript's `span`, whose slice
/// ends there).
fn span_end(text: &str, from: usize) -> usize {
    let b = text.as_bytes();
    let mut depth = 1i64;
    let mut i = from;
    while i < b.len() && depth > 0 {
        if b[i] == b'(' {
            depth += 1;
        } else if b[i] == b')' {
            depth -= 1;
        }
        i += 1;
    }
    i
}

/// The leading white space of a line in UTF-16 units (JavaScript's `l.length - l.trimStart().length`).
fn lead(l: &str) -> usize {
    l.chars().take_while(|c| is_js_space(*c)).map(char::len_utf16).sum()
}

/// The 0-based line ranges `[from, to)` in which a `beforeEach` that calls `useFakeTimers` is in force (its end to the end of its scope).
fn faked_scopes(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut scopes = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(m) = BEFORE_EACH.captures(l) else { continue };
        let indent: usize = m[1].chars().map(char::len_utf16).sum();
        let closes = |j: usize| CLOSES.is_match(lines[j]) && lead(lines[j]) <= indent;
        // A hook whose parentheses balance on its own line (`beforeEach(() => vi.useFakeTimers());`) is one line long.
        let at = l.find("beforeEach").unwrap_or(0);
        let open = l[at..].find('(').map_or(0, |p| at + p + 1);
        let inner = &l[open..span_end(l, open)];
        let one_line = inner.matches('(').count() + 1 == inner.matches(')').count();
        let mut end = i;
        while !one_line && end + 1 < lines.len() && !(end > i && closes(end)) {
            end += 1;
        }
        if !FAKES.is_match(&lines[i..=end].join("\n")) {
            continue;
        }
        let mut scope = end + 1;
        while scope < lines.len() && !(closes(scope) && lead(lines[scope]) < indent) {
            scope += 1;
        }
        scopes.push((end + 1, scope));
    }
    scopes
}

/// Every ticking live-feed start in `text` that no clock the test moves covers (each call judged by itself), by line.
pub fn live_starts(text: &str) -> Vec<LiveStart> {
    let lines: Vec<&str> = text.split('\n').collect();
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| BLOCK.is_match(l))
        .map(|(i, _)| i)
        .collect();
    // Blocks run from one it( to the next (the last to the end).
    let blocks: Vec<(usize, usize)> = starts
        .iter()
        .enumerate()
        .map(|(k, s)| (*s, starts.get(k + 1).copied().unwrap_or(lines.len())))
        .collect();
    let scopes = faked_scopes(&lines);
    let mut found = Vec::new();
    for m in CALL.find_iter(text) {
        let call_line = line_of(text, m.start());
        if COMMENT_LINE.is_match(lines.get(call_line - 1).copied().unwrap_or("")) {
            continue;
        }
        let opts = &text[m.end()..span_end(text, m.end())];
        let Some(live) = LIVE.captures(opts) else { continue };
        // `clock: systemMockClock` runs on the page's real timers: it covers nothing.
        if CLOCK_OPTION.is_match(opts) && !SYSTEM_CLOCK.is_match(opts) {
            continue;
        }
        let i = call_line - 1;
        if let Some((from, to)) = blocks.iter().find(|(from, to)| i >= *from && i < *to)
            && FAKES.is_match(&lines[*from..*to].join("\n"))
        {
            continue;
        }
        if scopes.iter().any(|(from, to)| i >= *from && i < *to) {
            continue;
        }
        let at = live.get(0).map_or(0, |g| g.start());
        found.push(LiveStart {
            line: line_of(text, m.end() + at),
            why: format!("starts a live mock feed on the page's timers (`liveMs: {}`)", &live[1]),
        });
    }
    found.sort_by_key(|f| f.line);
    found
}

/// The check.
pub struct C136;

impl Check for C136 {
    fn id(&self) -> &'static str {
        "C136"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "A unit test that starts a live mock feed runs it on a clock the test moves"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("apps/a/src/a.spec.ts", "it('x', () => {\n  new MockBackend({ liveMs: 20 });\n});\n"),
                (
                    "apps/a/src/b.spec.ts",
                    "it('x', () => {\n  new MockBackend({ liveMs: 20, clock });\n});\n",
                ),
                ("apps/a/e2e/c.spec.ts", "it('x', () => {\n  new MockBackend({ liveMs: 20 });\n});\n"),
            ],
            expect: vec![("apps/a/src/a.spec.ts", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !SPEC.is_match(f) || SKIP.is_match(f) {
                continue;
            }
            probes += 1;
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            for s in live_starts(&text) {
                out.push(Finding::error(
                    "C136",
                    21,
                    f,
                    s.line,
                    format!("{} and its call has no clock option and no useFakeTimers covers it", s.why),
                    FIX,
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} unit specs read"),
            },
        }
        .unless_unread(&unread)
    }
}
