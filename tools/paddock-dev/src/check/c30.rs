//! C30: Rust tests do not assert on the wall clock (rule 40; lesson "Tests that measure the wall clock fail under load").
//! Inside a `#[test]` fn, an `assert!`/`assert_eq!`/`assert_ne!` that compares (`<`, `<=`, `>`, `>=`) a duration measured with
//! `elapsed()`, `Instant::now() - x` or `duration_since` (or a variable assigned from one) is flagged: under load the limit fails. Use a
//! `FakeClock` (`paddock_jobs::time`, re-exported by `paddock-testkit`) or count items instead. A hang guard (a generous limit that
//! only stops a hung test) is allowed with `// conformance: hang-guard` on the assertion's line or the line above and a limit of at
//! least 10 s. Also flagged: a `thread::sleep` in a Rust test that also starts or joins threads, uses channels, atomics or locks, a
//! non-negated `assert!` over `.close()` / `.close_gracefully(..)` (an error, not a warning: it failed CI again as a warning, ER-21),
//! and, in TypeScript specs, `Date.now()` / `performance.now()` differences asserted with `expect` (unless the spec uses fake timers).
//! Today's sites are the allow list `conformance/c30-allow.json`, read by the shared allow list ([`super::allow_list`]): a listed site
//! passes, an unlisted one is a finding, an entry that matches nothing is stale (a warning), and an entry the list at the merge base
//! lacks is growth that needs the user's approval. Warnings until the list is on main, then blocking ([`BLOCKING`]).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C30-wall-clock.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c30-*.json` and `tests/it/check_c30.rs` holds this check to them.

use super::allow_list::{self, Admit};
use super::finding::Finding;
use super::jsre::{has_reason, head_units, rx, slice_units, trim};
use super::mask::mask_rust;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

/// Whether an unlisted site and the allow list's growth are errors (the user's decision of 2026-11-18, after the list is on main).
pub const BLOCKING: bool = false;
/// The allow list of today's sites.
pub const ALLOW: &str = "conformance/c30-allow.json";

static SPEC: allow_list::Spec = allow_list::Spec {
    id: "C30",
    rule: 40,
    file: ALLOW,
    unseen: "a wall-clock assertion",
    restore: "Restore conformance/c30-allow.json: {\"allow\": [{\"path\": \"...\", \"site\": \"the text of the flagged line\", \"reason\": \"...\", \"count\": 1}]}.",
    growth_blocks: BLOCKING,
};

const MIN_GUARD_MS: f64 = 10_000.0;
/// CI's budget for one test: nextest's ci profile reports it slow after 30 s and kills it after 2 periods (60 s). A hang guard at or
/// above it never reports: the test is killed first, without its diagnostics.
const CI_TEST_BUDGET_MS: f64 = 60_000.0;
const OVER_BUDGET_FIX: &str =
    "Lower the guard below 60 s (40 s is over three times the slowest browser exit measured under load, 11.7 s, docs/benchmarks.md).";

fn over_budget(ms: f64, text: &str) -> String {
    format!(
        "a hang guard of {} s is at or above CI's 60 s test budget (nextest kills the test first, without its message): {text}",
        ms / 1000.0
    )
}

static HANG_GUARD: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*hang-guard"));
static SLEEP_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*hang-guard\s*([—–-]+)"));
static GRACE_FREE: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*grace-free\s*([—–-]+)"));
static CLOCK_READ: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\.elapsed\s*\(\)|\.duration_since\s*\(|\b(?:Instant|SystemTime)::now\s*\(\)\s*-"));
static TEST_ATTR: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[(?:\w+::)*test(?:\([^)]*\))?\]"));
static FN_OPEN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+\w+[^{;]*\{"));
static LET: LazyLock<Regex> = LazyLock::new(|| rx(r"\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=([^;]*);"));
static ASSERT: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:debug_)?assert(?:_eq|_ne)?!\s*\("));
static NOISE: LazyLock<Regex> = LazyLock::new(|| rx(r"->|=>|::<[^>]*>"));
static FROM_LIMIT: LazyLock<Regex> = LazyLock::new(|| rx(r"from_(secs|millis)\s*\(\s*([\d_]+)\s*\)"));
static GRACE_CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\.close\s*\(\s*\)|\.close_gracefully\s*\("));
static NEGATED: LazyLock<Regex> = LazyLock::new(|| rx(r"^\(\s*!"));
static THREADED: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"\bthread::(?:spawn|scope)\b|\.spawn\s*\(|\.join\s*\(\)|\bmpsc\b|\bchannel\s*\(|\.recv(?:_timeout)?\s*\(|\bAtomic\w+|\bArc::|\bMutex\b|\bCondvar\b",
    )
});
static SLEEP: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:thread::)?sleep\s*\("));
static SLEEP_THREAD: LazyLock<Regex> = LazyLock::new(|| rx(r"thread::sleep|std::thread"));
static USE_SLEEP: LazyLock<Regex> = LazyLock::new(|| rx(r"\buse\s+std::thread::sleep\b"));
static FAKE_TIMERS: LazyLock<Regex> = LazyLock::new(|| rx(r"\buseFakeTimers\b|\bsetSystemTime\b|\bpage\.clock\b|\bjasmine\.clock\b"));
const NOW: &str = r"\b(?:Date|performance)\.now\s*\(\)";
static NOW_RE: LazyLock<Regex> = LazyLock::new(|| rx(NOW));
static READING: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:const|let|var)\s+(\w+)\s*=\s*(?:Date|performance)\.now\s*\(\)\s*;"));
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:const|let|var)\s+(\w+)\s*=\s*([^;]*);"));
static EXPECT: LazyLock<Regex> = LazyLock::new(|| rx(r"\bexpect\s*\("));
static TO_BE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:not\.)?toBe(?:Less|Greater)Than(?:OrEqual)?\s*\(|\.toBeCloseTo\s*\("));
static TO_BE_LIMIT: LazyLock<Regex> = LazyLock::new(|| rx(r"toBe(?:Less|Greater)Than(?:OrEqual)?\s*\(\s*([\d_]+)"));
static SPEC_FILE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\.(?:spec|test|e2e|shot)\.[mc]?[jt]sx?$|(?:^|/)(?:e2e|tests?)/[^/]*\.[mc]?[jt]sx?$"));
static ANY_TEST: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[(?:\w+::)*test"));

/// Whether C30 reads file `f` at all.
pub fn reads_file(f: &str) -> bool {
    f.ends_with(".rs") || SPEC_FILE.is_match(f)
}

fn line_of(masked: &str, byte: usize) -> usize {
    masked.as_bytes()[..byte].iter().filter(|b| **b == b'\n').count() + 1
}

/// Index of the bracket closing the one at `open` (in masked text).
fn closing(text: &str, open: usize) -> Option<usize> {
    let b = text.as_bytes();
    let (o, c) = if b[open] == b'{' { (b'{', b'}') } else { (b'(', b')') };
    let mut depth = 0i64;
    for (i, &x) in b.iter().enumerate().skip(open) {
        if x == o {
            depth += 1;
        } else if x == c {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// The smallest hang-guard limit written as `Duration::from_secs(N)` / `from_millis(N)` in `args`, in ms.
fn literal_limit_ms(args: &str) -> Option<f64> {
    FROM_LIMIT
        .captures_iter(args)
        .map(|c| {
            let n: f64 = c[2].replace('_', "").parse().unwrap_or(0.0);
            n * if &c[1] == "secs" { 1000.0 } else { 1.0 }
        })
        .reduce(f64::min)
}

fn mentions(args: &str, tainted: &[String]) -> bool {
    tainted.iter().any(|v| rx(&format!(r"\b{v}\b")).is_match(args))
}

/// The line `n` (1-based) of the raw source, empty when there is none (JavaScript's `raw[n - 1] ?? ''`).
fn raw_line<'a>(raw: &[&'a str], n: isize) -> &'a str {
    usize::try_from(n - 1).ok().and_then(|i| raw.get(i)).copied().unwrap_or("")
}

fn near(raw: &[&str], line: usize) -> [String; 2] {
    [
        raw_line(raw, line as isize).to_string(),
        raw_line(raw, line as isize - 1).to_string(),
    ]
}

fn site_text(raw: &[&str], line: usize) -> String {
    head_units(trim(raw_line(raw, line as isize)), 100)
}

/// The body ranges of the `#[test]` fns of masked source: `(open, end)` byte offsets of the braces.
fn test_bodies(masked: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for t in TEST_ATTR.find_iter(masked) {
        let Some(f) = FN_OPEN.find(&masked[t.start()..]) else { continue };
        let open = t.start() + f.end() - 1;
        let Some(end) = closing(masked, open) else { continue };
        out.push((open, end));
    }
    out
}

/// One wall-clock assertion.
#[derive(Clone, Debug, PartialEq)]
pub struct WallClock {
    /// The 1-based line.
    pub line: usize,
    /// The flagged line's text.
    pub text: String,
    /// `None`, or the limit in ms of a waived hang guard.
    pub guard: Option<f64>,
}

/// Wall-clock assertions in one Rust file.
pub fn wall_clock_asserts(source: &str) -> Vec<WallClock> {
    let masked = mask_rust(source);
    let raw: Vec<&str> = source.split('\n').collect();
    let mut out = Vec::new();
    for (open, end) in test_bodies(&masked) {
        let body = &masked[open..end];
        let mut tainted: Vec<String> = Vec::new();
        for m in LET.captures_iter(body) {
            if CLOCK_READ.is_match(&m[2]) || mentions(&m[2], &tainted) {
                tainted.push(m[1].to_string());
            }
        }
        for a in ASSERT.find_iter(body) {
            let start = open + a.end() - 1;
            let Some(stop) = closing(&masked, start) else { continue };
            let args = &masked[start..stop];
            let reads = CLOCK_READ.is_match(args) || mentions(args, &tainted);
            let limited = NOISE.replace_all(args, "").contains(['<', '>']);
            if !reads || !limited {
                continue;
            }
            let line = line_of(&masked, start);
            let guarded = near(&raw, line).iter().any(|l| HANG_GUARD.is_match(l));
            out.push(WallClock {
                line,
                text: site_text(&raw, line),
                guard: guarded.then(|| literal_limit_ms(args).unwrap_or(MIN_GUARD_MS)),
            });
        }
    }
    out
}

/// One assert over a call that waits out a grace period.
#[derive(Clone, Debug, PartialEq)]
pub struct Grace {
    /// The 1-based line.
    pub line: usize,
    /// The flagged line's text.
    pub text: String,
    /// `grace-free` (with a reason), `hang-guard` (only for `close_gracefully`) or none.
    pub waiver: Option<&'static str>,
    /// The limit of a `close_gracefully` literal `Duration`, in ms.
    pub limit_ms: Option<f64>,
}

/// Asserts over a call that waits out a grace period, in `#[test]` fns of a Rust file. Negated asserts are not reported.
pub fn grace_asserts(source: &str) -> Vec<Grace> {
    let masked = mask_rust(source);
    let raw: Vec<&str> = source.split('\n').collect();
    let mut out = Vec::new();
    for (open, end) in test_bodies(&masked) {
        let body = &masked[open..end];
        for a in ASSERT.find_iter(body) {
            let start = open + a.end() - 1;
            let Some(stop) = closing(&masked, start) else { continue };
            let args = &masked[start..stop];
            let Some(call) = GRACE_CALL.find(args) else { continue };
            if NEGATED.is_match(args) {
                continue;
            }
            let line = line_of(&masked, start);
            let nearby = near(&raw, line);
            let gracious = call.as_str().contains("close_gracefully");
            let waiver = if nearby.iter().any(|l| has_reason(l, &GRACE_FREE)) {
                Some("grace-free")
            } else if gracious && nearby.iter().any(|l| HANG_GUARD.is_match(l)) {
                Some("hang-guard")
            } else {
                None
            };
            out.push(Grace {
                line,
                text: site_text(&raw, line),
                waiver,
                limit_ms: if gracious { literal_limit_ms(args) } else { None },
            });
        }
    }
    out
}

/// One `thread::sleep` in a threaded test.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadSleep {
    /// The 1-based line.
    pub line: usize,
    /// The flagged line's text.
    pub text: String,
    /// `None`, `reason`, or `no-reason` when the comment gives none.
    pub waived: Option<&'static str>,
}

/// `thread::sleep` calls in threaded `#[test]` fns of a Rust file.
pub fn thread_sleeps(source: &str) -> Vec<ThreadSleep> {
    let masked = mask_rust(source);
    let raw: Vec<&str> = source.split('\n').collect();
    let mut out = Vec::new();
    for (open, end) in test_bodies(&masked) {
        let body = &masked[open..end];
        if !THREADED.is_match(body) {
            continue;
        }
        for m in SLEEP.find_iter(body) {
            if !SLEEP_THREAD.is_match(m.as_str()) && !USE_SLEEP.is_match(&masked) {
                continue;
            }
            let line = line_of(&masked, open + m.start());
            let nearby = near(&raw, line);
            let waived = if nearby.iter().any(|l| has_reason(l, &SLEEP_WAIVER)) {
                Some("reason")
            } else if nearby.iter().any(|l| HANG_GUARD.is_match(l)) {
                Some("no-reason")
            } else {
                None
            };
            out.push(ThreadSleep {
                line,
                text: site_text(&raw, line),
                waived,
            });
        }
    }
    out
}

/// `names` as a regular expression matching a use of any of them, built the way the JavaScript builds it.
fn diff_regex(readings: &[String]) -> Regex {
    let names: Vec<String> = readings.iter().map(|n| format!(r"\b{n}\b")).collect();
    let operand = format!(
        "(?:{})",
        [NOW.to_string(), names.join("|"), "[0-9A-Za-z_.]+".to_string()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("|")
    );
    let head = if names.is_empty() {
        NOW.to_string()
    } else {
        format!("{NOW}|{}", names.join("|"))
    };
    rx(&format!(r"(?:{head})\s*-\s*{operand}|{operand}\s*-\s*(?:{head})"))
}

/// Wall-clock differences asserted in a TypeScript spec.
pub fn ts_wall_clock_asserts(source: &str) -> Vec<WallClock> {
    if FAKE_TIMERS.is_match(source) {
        return Vec::new();
    }
    let clean = mask_rust(source);
    let raw: Vec<&str> = source.split('\n').collect();
    let readings: Vec<String> = READING.captures_iter(&clean).map(|m| m[1].to_string()).collect();
    let diff = diff_regex(&readings);
    let mut measured: Vec<String> = Vec::new();
    for m in ASSIGN.captures_iter(&clean) {
        if diff.is_match(&m[2]) {
            measured.push(m[1].to_string());
        }
    }
    let mut out = Vec::new();
    for a in EXPECT.find_iter(&clean) {
        let start = a.end() - 1;
        let Some(stop) = closing(&clean, start) else { continue };
        let arg = &clean[start..stop];
        let rest = slice_units(&clean, stop, 160).split(';').next().unwrap_or("");
        let reads = diff.is_match(arg) || mentions(arg, &measured);
        if !reads || !TO_BE.is_match(rest) {
            continue;
        }
        let line = line_of(&clean, start);
        let guarded = near(&raw, line).iter().any(|l| HANG_GUARD.is_match(l));
        let limit = TO_BE_LIMIT
            .captures(rest)
            .map(|c| c[1].replace('_', "").parse::<f64>().unwrap_or(0.0));
        out.push(WallClock {
            line,
            text: site_text(&raw, line),
            guard: guarded.then(|| limit.unwrap_or(MIN_GUARD_MS)),
        });
    }
    out
}

/// A finding of one file with the flagged line's text (what an allow entry names) and whether the allow list can cover it.
pub struct Site {
    /// The finding.
    pub finding: Finding,
    /// The flagged line's text.
    pub site: String,
    /// False for the grace-period errors, which no list covers.
    pub listable: bool,
}

/// The findings of one file `f` with text `text`.
pub fn findings_in(f: &str, text: &str) -> Vec<Site> {
    let mut out = Vec::new();
    let mut add = |finding: Finding, site: &str, listable: bool| {
        out.push(Site {
            finding,
            site: site.to_string(),
            listable,
        })
    };
    let fix = "Use a FakeClock (paddock-testkit re-exports paddock_jobs::time::FakeClock) or count items; a hang guard of at least 10 s may carry `// conformance: hang-guard`.";
    let report = |file: &str, line: usize, message: String, fix: &str| {
        if BLOCKING {
            Finding::error("C30", 40, file, line, message, fix)
        } else {
            Finding::warn("C30", 40, file, line, message, fix)
        }
    };
    if f.ends_with(".rs") {
        if !ANY_TEST.is_match(text) {
            return out;
        }
        for a in wall_clock_asserts(text) {
            match a.guard {
                None => add(
                    report(f, a.line, format!("asserts on the wall clock: {}", a.text), fix),
                    &a.text,
                    true,
                ),
                Some(g) if g < MIN_GUARD_MS => add(
                    report(
                        f,
                        a.line,
                        format!("a hang guard of {g} ms is too tight to be one: {}", a.text),
                        "Raise the limit to at least 10 s, or replace it with a FakeClock.",
                    ),
                    &a.text,
                    true,
                ),
                Some(g) if g >= CI_TEST_BUDGET_MS => add(report(f, a.line, over_budget(g, &a.text), OVER_BUDGET_FIX), &a.text, true),
                Some(_) => {}
            }
        }
        for a in grace_asserts(text) {
            match (a.waiver, a.limit_ms) {
                (Some("grace-free"), _) => continue,
                (Some(_), Some(l)) if l < MIN_GUARD_MS => add(
                    report(
                        f,
                        a.line,
                        format!("a hang guard of {l} ms is too tight to be one: {}", a.text),
                        "Raise the grace to at least 10 s (the exit is waited for on the condition, so a long guard costs nothing), or assert the mechanism instead.",
                    ),
                    &a.text,
                    true,
                ),
                (Some(_), Some(l)) if l >= CI_TEST_BUDGET_MS => {
                    add(report(f, a.line, over_budget(l, &a.text), OVER_BUDGET_FIX), &a.text, true)
                }
                (Some(_), _) => continue,
                (None, _) => add(
                    // An error, not a warning (ER-21): this kind failed CI again while it was only a warning (fix/flaky-browser-close). No list covers it.
                    Finding::error(
                        "C30",
                        40,
                        f,
                        a.line,
                        format!("asserts that a call outlasted by load finished within its grace: {}", a.text),
                        "Wait for the exit on the condition with a hang guard (`close_gracefully(Duration::from_secs(40))` with `// conformance: hang-guard`: over three times the slowest exit measured under load, 11.7 s, and under CI's 60 s test kill), assert the mechanism, not the budget, or, when the thing has ended already, say so with `// conformance: grace-free — <why>` (lesson \"Chromium tests compared a loaded machine with a product timeout\").",
                    ),
                    &a.text,
                    false,
                ),
            }
        }
        for t in thread_sleeps(text) {
            match t.waived {
                Some("no-reason") => add(
                    report(
                        f,
                        t.line,
                        format!("the sleep's waiver gives no reason: {}", t.text),
                        "Write `// conformance: hang-guard — <why this sleep is needed>`.",
                    ),
                    &t.text,
                    true,
                ),
                None => add(
                    report(
                        f,
                        t.line,
                        format!("sleeps in a test that uses threads: {}", t.text),
                        "Wait for the event (a channel, a gate, `FakeClock::wait_for_waiters`) instead of a sleep; a deliberate sleep carries `// conformance: hang-guard — <why>`.",
                    ),
                    &t.text,
                    true,
                ),
                Some(_) => {}
            }
        }
    } else if SPEC_FILE.is_match(f) {
        if !NOW_RE.is_match(text) {
            return out;
        }
        for a in ts_wall_clock_asserts(text) {
            match a.guard {
                None => add(
                    report(
                        f,
                        a.line,
                        format!("asserts on the wall clock: {}", a.text),
                        "Use fake timers (vi.useFakeTimers, page.clock) or assert on events; a hang guard of at least 10 s may carry `// conformance: hang-guard`.",
                    ),
                    &a.text,
                    true,
                ),
                Some(g) if g < MIN_GUARD_MS => add(
                    report(
                        f,
                        a.line,
                        format!("a hang guard of {g} ms is too tight to be one: {}", a.text),
                        "Raise the limit to at least 10 s, or use fake timers.",
                    ),
                    &a.text,
                    true,
                ),
                Some(_) => {}
            }
        }
    }
    out
}

/// The check.
pub struct C30;

impl Check for C30 {
    fn id(&self) -> &'static str {
        "C30"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Rust tests do not assert on the wall clock"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn allow_list(&self) -> Option<&'static allow_list::Spec> {
        Some(&SPEC)
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    ALLOW,
                    "{\"allow\":[{\"path\":\"x/listed.rs\",\"site\":\"assert!(t.elapsed() < Duration::from_secs(1));\",\"reason\":\"a listed site\"}]}",
                ),
                (
                    "x/slow.rs",
                    "#[test]\nfn a() {\n    let t = Instant::now();\n    assert!(t.elapsed() < Duration::from_secs(1));\n}\n",
                ),
                (
                    "x/listed.rs",
                    "#[test]\nfn a() {\n    assert!(t.elapsed() < Duration::from_secs(1));\n}\n",
                ),
                ("x/plain.rs", "#[test]\nfn a() {\n    assert_eq!(1, 1);\n}\n"),
                ("x/not_read.txt", "assert!(t.elapsed() < Duration::from_secs(1));\n"),
            ],
            expect: vec![("x/slow.rs", 4)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (mut allow, ()) = match allow_list::read(ctx, &SPEC, allow_list::entries_only(ALLOW)) {
            Ok(read) => read,
            Err(broken) => return *broken,
        };
        let mut out = Vec::new();
        for f in ctx.files().iter() {
            if !reads_file(f) {
                continue;
            }
            let text = match allow.read(ctx, f) {
                Ok(text) => text,
                Err(unread) => {
                    out.push(*unread);
                    continue;
                }
            };
            for s in findings_in(f, &text) {
                if s.listable && allow.admit(f, |entry| entry == s.site) == Admit::Allowed {
                    continue;
                }
                out.push(s.finding);
            }
        }
        allow.output(ctx, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_read_compared_with_a_limit_is_flagged_and_a_guard_is_read_off_its_literal() {
        let src = "#[test]\nfn a() {\n    let t = Instant::now();\n    let d = t.elapsed();\n    assert!(d < Duration::from_secs(1));\n    // conformance: hang-guard\n    assert!(t.elapsed() < Duration::from_secs(40));\n}\n";
        let got: Vec<_> = wall_clock_asserts(src).into_iter().map(|w| (w.line, w.guard)).collect();
        assert_eq!(got, [(5, None), (7, Some(40_000.0))]);
    }
}
