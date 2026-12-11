//! C71: tests do not wait on real time as a settle (ER-12, rule 5, rule 49, ADR 0041 §4). Opt-in with `"timingLint": true` in
//! paddock.conformance.json (the Paddock repo turns it on and scans every app below it). Flags, in test code only:
//!
//! - TypeScript specs, tests and e2e files: `waitForTimeout(`; a `setTimeout` used as a wait (`await new Promise(r => setTimeout(r, n))`,
//!   `await sleep(n)` / `delay(n)`); a wait on `requestAnimationFrame` turns; and a locator count read once and used later to index
//!   (`const n = await rows.count()` ... `rows.nth(n - 1)`): the count can change between the two calls;
//! - Rust test code (`tests/`, `benches/`, `tests.rs`, `*_tests.rs`, and the `#[cfg(test)]` items): `thread::sleep` and
//!   `tokio::time::sleep` (a settle: wait on the event, a channel or the FakeClock).
//!
//! Exemptions are per call (ADR 0041 §4): `// conformance: hang-guard — <why>` on the line or the line above, the reason naming a bound
//! of at least 10 s; a TypeScript call under `useTestClock()` / `frozenClock(` (installed in an enclosing scope before the call); a Rust
//! call that takes a `FakeClock`, `ManualPace` or `TestSeams` as an argument. Existing sites sit in `conformance/baselines/C71.json`
//! ([`super::site_baseline`]; shrink-only, no expiry: ADR 0041 WP-6 is open-ended).
//!
//! Fixed budgets (ADR 0071 section 4; baseline `C71-waits.json`): in Rust test code a `Duration` literal under 40 s given to a wait
//! helper or assigned to a start setting; in TypeScript specs `{ timeout: n }` under 40 000 ms on `vi.waitFor`, `waitFor`, `waitUntil`,
//! `expect.poll` or `.toPass`. Exempt: a fake seam, or `// conformance: expiry-under-test — <why>`.
//!
//! State races (ER-21; baseline `C71-races.json`): an `assert*!` right after `wait_until(..)`/`wait_for(..)` that reads a field the
//! wait's condition did not read (an assertion that the field is still `None` is an ordering check), and in TypeScript a copy of the
//! current status right after an awaited timer or settle call. Exempt: `// conformance: ordered — <why>`.
//!
//! Also (ER-12): a Playwright config whose `retries` can be above 0 sets `failOnFlakyTests` (not `false`), so a retry never turns a red
//! run green.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C71-test-timing.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c71-*.json` and `tests/it/check_c71.rs` holds this check to them. The three lists of sites are read and
//! shrunk by `./dev check baseline` ([`super::baseline_tool`]), which replaced `conformance/bin/paddock-timing-baseline.mjs`.

use super::finding::Finding;
use super::jsre::{head_units, is_js_space, reason_after, rx, slice_units, trim, units};
use super::mask::mask_rust;
use super::record::Precondition;
use super::site_baseline::{self, Site, Spec};
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::LazyLock;

/// The baseline of the sleeps.
pub const BASELINE_PATH: &str = "conformance/baselines/C71.json";
/// The baseline of the fixed budgets.
pub const WAITS_BASELINE_PATH: &str = "conformance/baselines/C71-waits.json";
/// The baseline of the state races.
pub const RACES_BASELINE_PATH: &str = "conformance/baselines/C71-races.json";

/// A hang guard's reason names a bound of at least this many seconds.
const MIN_BOUND_SECONDS: f64 = 10.0;
/// A literal this small is a settle, not a hang guard.
const GUARD_SECONDS: f64 = 40.0;

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*hang-guard\s*([—–-]+)"));
static BOUND: LazyLock<Regex> = LazyLock::new(|| rx(r"(\d+(?:\.\d+)?)\s*(ms|milliseconds?|min|mins|minutes?|s|secs?|seconds?)\b"));
static FAKE_SEAM: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:FakeClock|ManualPace|TestSeams)\b"));
static TS_CLOCK: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:useTestClock|frozenClock)\s*\("));
static TS_TEST: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"(?:\.(?:spec|test)\.(?:ts|mts|cts|js|mjs|cjs)$|(?:^|/)(?:e2e|selftest)/{}+\.(?:ts|mjs|js)$)",
        super::jsre::DOT
    ))
});
static SKIP_PATH: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"^conformance/test/|(?:^|/)(?:node_modules|dist|target|fixtures)/|^apps/[^/]+/vendor/|(?:^|/)crates/paddock-testkit(?:-start)?/")
});
static RUST_TEST_FILE: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"(?:^|/)(?:tests|benches)/{}+\.rs$|(?:^|/)tests\.rs$|_tests?\.rs$",
        super::jsre::DOT
    ))
});
static SLEEP_FN: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:std::)?thread::sleep\s*\(|\b(?:tokio::)?time::sleep\s*\("));
static BARE_SLEEP_USE: LazyLock<Regex> = LazyLock::new(|| rx(r"\buse\s+(?:std::thread|tokio::time)::(?:\{[^}]*\bsleep\b[^}]*\}|sleep)\b"));
static BARE_SLEEP: LazyLock<Regex> = LazyLock::new(|| rx(r"sleep\s*\("));
static WAIT_FOR_TIMEOUT: LazyLock<Regex> = LazyLock::new(|| rx(r"\bwaitForTimeout\s*\("));
static SET_TIMEOUT: LazyLock<Regex> = LazyLock::new(|| rx(r"\bsetTimeout\s*\("));
static AWAITING: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:await|Promise|resolve)\b"));
static AWAIT_SLEEP: LazyLock<Regex> = LazyLock::new(|| rx(r"\bawait\s+(?:sleep|delay|wait)\s*\(\s*\d"));
static RAF: LazyLock<Regex> = LazyLock::new(|| rx(r"\brequestAnimationFrame\s*\("));
static COUNT_READ: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:const|let|var)\s+(\w+)\s*=\s*await\s+[^;]*\.count\(\)"));
static NTH: LazyLock<Regex> = LazyLock::new(|| rx(r"\.nth\(([^)]*)\)"));
static ONE_WORD: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*\w+\s*$"));
static CFG_TEST: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[cfg\(test\)\]"));
static ATTR_START: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*#\["));
static WAIT_HELPER: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\b(?:wait_until|wait_for|poll_for|wait_ready_or_exit|wait_exit|recv_timeout|wait_timeout)\s*\("));
static START_SETTING: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"\b(?:\w*(?:connect|hello|start|ready|spawn|launch|load)\w*_(?:window|timeout|deadline|limit|budget)|ready|start)\s*[:=]")
});
static DURATION_LITERAL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bDuration::from_(secs|millis|micros|nanos|secs_f32|secs_f64)\s*\(\s*([\d_]+(?:\.\d+)?)\s*\)"));
static EXPIRY_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*expiry-under-test\s*([—–-]+)"));
static RACE_WAIT: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:wait_until|wait_for|poll_for)\s*\("));
static FIELD: LazyLock<Regex> = LazyLock::new(|| rx(r"\.([A-Za-z_]\w*)\b"));
static CALL_OR_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:\s*\(|::)"));
static CALL_GROUP: LazyLock<Regex> = LazyLock::new(|| rx(r"\([^()]*\)"));
static ORDERED_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*ordered\s*([—–-]+)"));
static ASSERT_STMT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*assert(?:_eq|_ne)?!\s*\("));
static NONE_READ: LazyLock<Regex> = LazyLock::new(|| rx(r"\bNone\b|\bis_none\s*\("));
static LET_BOUND: LazyLock<Regex> = LazyLock::new(|| rx(r"\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=]+)?="));
static TS_SPREAD: LazyLock<Regex> = LazyLock::new(|| rx(r"\.\.\.\s*([\w.$!?]+)\.(?:status|snapshot|state|current)\s*\(\s*\)"));
static TS_TIMER_WAIT: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bawait\s+(?:vi\.advanceTimers\w*|vi\.runAllTimers\w*|vi\.runOnlyPendingTimers\w*|settle|flush\w*|tick)\s*\("));
static STATEMENT_END: LazyLock<Regex> = LazyLock::new(|| rx(r"[;{]\s*$"));
static TS_WAIT: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:vi\.waitFor|waitFor|waitUntil|expect\.poll|toPass)\s*\("));
static TS_TIMEOUT: LazyLock<Regex> = LazyLock::new(|| rx(r"\btimeout\s*:\s*([\d_]+)\b"));
static PW_CONFIG: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)playwright[^/]*\.config\.(?:ts|mts|cts|js|mjs|cjs)$"));
static RETRIES: LazyLock<Regex> = LazyLock::new(|| rx(r"\bretries\s*:"));
static RETRIES_ZERO: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*0\s*(?:[,}\n]|$)"));
static FAIL_ON_FLAKY: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfailOnFlakyTests\s*:\s*"));
static FALSE_WORD: LazyLock<Regex> = LazyLock::new(|| rx(r"^false\b"));

/// The longest bound a waiver reason names, in seconds (0 when it names none): "a 20 s bound", "90000 ms", "2 min".
pub fn bound_seconds(reason: &str) -> f64 {
    let mut best = 0.0f64;
    for m in BOUND.captures_iter(reason) {
        let n: f64 = m[1].parse().unwrap_or(0.0);
        let unit = &m[2];
        let scale = if unit.starts_with('m') {
            if unit.starts_with("mi") { 60.0 } else { 0.001 }
        } else {
            1.0
        };
        best = best.max(n * scale);
    }
    best
}

fn waiver_ok(line: &str) -> bool {
    reason_after(line, &WAIVER).is_some_and(|r| bound_seconds(&r) >= MIN_BOUND_SECONDS)
}

/// `lines[i]` and `lines[i - 1]` carry a hang-guard waiver naming a bound.
fn waived(lines: &[&str], i: usize) -> bool {
    waiver_ok(lines.get(i).copied().unwrap_or("")) || i.checked_sub(1).is_some_and(|p| waiver_ok(lines.get(p).copied().unwrap_or("")))
}

fn expiry_waived(lines: &[&str], i: usize) -> bool {
    let has = |l: &str| reason_after(l, &EXPIRY_WAIVER).is_some();
    has(lines.get(i).copied().unwrap_or("")) || i.checked_sub(1).is_some_and(|p| has(lines.get(p).copied().unwrap_or("")))
}

/// What the TypeScript masker is scanning: the characters, the output and where it is.
struct Masker {
    t: Vec<char>,
    out: Vec<char>,
    i: usize,
}

impl Masker {
    fn blank(&mut self, a: usize, b: usize) {
        for k in a..b.min(self.out.len()) {
            if self.out[k] != '\n' {
                self.out[k] = ' ';
            }
        }
    }

    fn at(&self, i: usize) -> Option<char> {
        self.t.get(i).copied()
    }

    fn template(&mut self) {
        let mut start = self.i;
        while self.i < self.t.len() {
            let c = self.t[self.i];
            if c == '\\' {
                self.i += 2;
            } else if c == '`' {
                self.blank(start, self.i);
                self.i += 1;
                return;
            } else if c == '$' && self.at(self.i + 1) == Some('{') {
                self.blank(start, self.i);
                self.i += 2;
                self.code(true);
                start = self.i;
            } else {
                self.i += 1;
            }
        }
        self.blank(start, self.t.len());
    }

    fn find(&self, from: usize, pat: &[char]) -> Option<usize> {
        (from..self.t.len()).find(|&k| self.t[k..].starts_with(pat))
    }

    fn code(&mut self, in_substitution: bool) {
        let mut depth = 0i64;
        let mut prev: Option<char> = None;
        while self.i < self.t.len() {
            let c = self.t[self.i];
            let n = self.at(self.i + 1);
            if c == '/' && n == Some('/') {
                let end = self.find(self.i, &['\n']).unwrap_or(self.t.len());
                self.blank(self.i, end);
                self.i = end;
                continue;
            }
            if c == '/' && n == Some('*') {
                let end = self.find(self.i + 2, &['*', '/']).map_or(self.t.len(), |e| e + 2);
                self.blank(self.i, end);
                self.i = end;
                continue;
            }
            if c == '"' || c == '\'' {
                let mut j = self.i + 1;
                while j < self.t.len() && self.t[j] != c && self.t[j] != '\n' {
                    j += if self.t[j] == '\\' { 2 } else { 1 };
                }
                self.blank(self.i + 1, j);
                self.i = j + 1;
                prev = Some(c);
                continue;
            }
            if c == '`' {
                self.i += 1;
                self.template();
                prev = Some('`');
                continue;
            }
            if c == '/' && prev.is_none_or(|p| "(,=:[!&|?{};".contains(p)) {
                let mut j = self.i + 1;
                let mut in_class = false;
                while j < self.t.len() && self.t[j] != '\n' {
                    let ch = self.t[j];
                    if ch == '\\' {
                        j += 2;
                    } else if ch == '[' {
                        in_class = true;
                    } else if ch == ']' {
                        in_class = false;
                    } else if ch == '/' && !in_class {
                        break;
                    }
                    // JavaScript tests the character at the NEW position here (after a `j += 2`), as the original does.
                    if self.at(j) != Some('\\') {
                        j += 1;
                    }
                }
                self.blank(self.i + 1, j);
                self.i = j + 1;
                prev = Some('/');
                continue;
            }
            if c == '{' {
                depth += 1;
            } else if c == '}' {
                if in_substitution && depth == 0 {
                    self.i += 1;
                    return;
                }
                depth -= 1;
            }
            if !is_js_space(c) {
                prev = Some(c);
            }
            self.i += 1;
        }
    }
}

/// `text` with comments and the contents of strings, template text and regular expressions blanked (newlines kept), so commented-out
/// code, a string that holds code and a `//` inside a string are not read as code. Code inside a template `${...}` stays.
pub fn mask_ts(text: &str) -> String {
    let t: Vec<char> = text.chars().collect();
    let mut m = Masker { out: t.clone(), t, i: 0 };
    m.code(false);
    m.out.into_iter().collect()
}

/// Whether a fake clock is installed by a statement of a scope that encloses `offset` (a byte offset), before it. Each open scope
/// contributes its own text only: a clock installed in a block that already closed (a sibling test) does not count.
fn clock_installed(code: &str, offset: usize) -> bool {
    let mut scopes: Vec<Vec<&str>> = vec![Vec::new()];
    let mut from = 0;
    for (k, b) in code.as_bytes()[..offset].iter().enumerate() {
        if *b != b'{' && *b != b'}' {
            continue;
        }
        scopes.last_mut().map(|s| s.push(&code[from..k]));
        from = k + 1;
        if *b == b'{' {
            scopes.push(Vec::new());
        } else if scopes.len() > 1 {
            scopes.pop();
        }
    }
    scopes.last_mut().map(|s| s.push(&code[from..offset]));
    scopes.iter().any(|parts| TS_CLOCK.is_match(&parts.join(" ")))
}

/// A site without its file: the line and what is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub what: String,
}

fn found(line: usize, what: &str) -> Found {
    Found {
        line,
        what: what.to_string(),
    }
}

/// The byte offset of the start of each line of `text` (split on `\n`).
fn line_starts(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0;
    for l in text.split('\n') {
        out.push(at);
        at += l.len() + 1;
    }
    out
}

/// The timing sites of one TypeScript test file, without waivers... with them applied: a waived or fake-clocked site is left out.
pub fn ts_timing_sites(source: &str) -> Vec<Found> {
    let lines: Vec<&str> = source.split('\n').collect();
    let masked = mask_ts(source);
    let code: Vec<&str> = masked.split('\n').collect();
    let starts = line_starts(&masked);
    let mut out = Vec::new();
    let mut counts: Vec<(String, usize)> = Vec::new();
    for (i, l) in code.iter().enumerate() {
        let mut add = |what: &str| {
            if !waived(&lines, i) && !clock_installed(&masked, starts[i]) {
                out.push(found(i + 1, what));
            }
        };
        if WAIT_FOR_TIMEOUT.is_match(l) {
            add("`waitForTimeout` is a fixed wait");
        } else if SET_TIMEOUT.is_match(l) && AWAITING.is_match(l) {
            add("`setTimeout` used as a wait");
        } else if AWAIT_SLEEP.is_match(l) {
            add("a fixed `sleep`/`delay` wait");
        } else if RAF.is_match(l) {
            add("waiting on `requestAnimationFrame` turns");
        }
        if let Some(c) = COUNT_READ.captures(l) {
            counts.push((c[1].to_string(), i));
        }
        if let Some(nth) = NTH.captures(l) {
            let arg = &nth[1];
            for (name, at) in &counts {
                if i <= *at || i - *at > 60 {
                    continue;
                }
                let word = rx(&format!(r"\b{name}\b"));
                let uses = word.is_match(arg);
                let via_loop = ONE_WORD.is_match(arg) && {
                    let looped = rx(&format!(r"\bfor\b[^;]*;[^;]*[<]=?\s*{name}\b"));
                    code[*at..i].iter().any(|x| looped.is_match(x))
                };
                if uses || via_loop {
                    let what = format!(
                        "`.nth()` indexed with the count read at line {}: the count can change in between (use `.last()`, `.first()` or assert the count)",
                        at + 1
                    );
                    if !waived(&lines, i) && !clock_installed(&masked, starts[i]) {
                        out.push(Found { line: i + 1, what });
                    }
                    break;
                }
            }
        }
    }
    out
}

/// Byte ranges `[start, end)` of the `#[cfg(test)]` items of masked Rust source: from the attribute to the item's closing brace.
pub fn rust_test_ranges(masked: &str) -> Vec<(usize, usize)> {
    let b = masked.as_bytes();
    let mut ranges = Vec::new();
    for m in CFG_TEST.find_iter(masked) {
        let mut k = m.end();
        loop {
            let Some(rest) = ATTR_START.find(slice_units(masked, k, 40)) else {
                break;
            };
            let Some(close) = masked[k + rest.end()..].find(']') else { break };
            k = k + rest.end() + close + 1;
        }
        while k < b.len() && b[k] != b'{' && b[k] != b';' {
            k += 1;
        }
        if b.get(k) != Some(&b'{') {
            continue; // `#[cfg(test)] use ...;` or `mod tests;` is no region
        }
        let mut depth = 0i64;
        let mut e = k;
        while e < b.len() {
            if b[e] == b'{' {
                depth += 1;
            } else if b[e] == b'}' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            e += 1;
        }
        ranges.push((m.start(), e + 1));
    }
    ranges
}

/// The text of the parenthesised argument list that opens at byte `open` (masked source), or "" when it does not close.
fn call_args(masked: &str, open: usize) -> &str {
    let b = masked.as_bytes();
    let mut depth = 0i64;
    for (k, &x) in b.iter().enumerate().skip(open) {
        if x == b'(' {
            depth += 1;
        } else if x == b')' {
            depth -= 1;
            if depth == 0 {
                return &masked[open + 1..k];
            }
        }
    }
    ""
}

/// The test regions of a Rust file as byte ranges, or none when the file has none.
fn regions(masked: &str, whole_file_is_test: bool) -> Vec<(usize, usize)> {
    if whole_file_is_test {
        vec![(0, masked.len())]
    } else {
        rust_test_ranges(masked)
    }
}

/// The sleeps in the test code of one Rust file.
pub fn rust_timing_sites(source: &str, whole_file_is_test: bool) -> Vec<Found> {
    let lines: Vec<&str> = source.split('\n').collect();
    let masked = mask_rust(source);
    let ranges = regions(&masked, whole_file_is_test);
    if ranges.is_empty() {
        return Vec::new();
    }
    let bare = BARE_SLEEP_USE.is_match(&masked);
    let mut out = Vec::new();
    for (i, (line, at)) in masked.split('\n').zip(line_starts(&masked)).enumerate() {
        if !ranges.iter().any(|&(a, b)| at >= a && at < b) {
            continue;
        }
        let hit = SLEEP_FN.find(line).map(|m| (m.start(), m.end())).or_else(|| {
            if !bare {
                return None;
            }
            // `(?<![:\w.])sleep\s*\(`: not the tail of a path, a name or a method call.
            BARE_SLEEP.find_iter(line).find_map(|m| {
                let before = line[..m.start()].chars().next_back();
                (!before.is_some_and(|c| c == ':' || c == '.' || c.is_ascii_alphanumeric() || c == '_')).then(|| (m.start(), m.end()))
            })
        });
        let Some((s, e)) = hit else { continue };
        if waived(&lines, i) || FAKE_SEAM.is_match(call_args(&masked, at + e - 1)) {
            continue;
        }
        let _ = s;
        out.push(found(
            i + 1,
            "a sleep in a test is a settle: wait on the event, a channel or the FakeClock",
        ));
    }
    out
}

/// Seconds of the smallest `Duration` literal in `text` (infinity when there is none).
fn smallest_literal(text: &str) -> f64 {
    let mut best = f64::INFINITY;
    for m in DURATION_LITERAL.captures_iter(text) {
        let n: f64 = m[2].replace('_', "").parse().unwrap_or(0.0);
        let scale = match &m[1] {
            "secs" | "secs_f32" | "secs_f64" => 1.0,
            "millis" => 1e-3,
            "micros" => 1e-6,
            _ => 1e-9,
        };
        best = best.min(n * scale);
    }
    best
}

/// Whether `START_SETTING` matches `line` somewhere its `=` is not the start of `==` (the JavaScript's `[:=](?!=)`).
fn start_setting(line: &str) -> bool {
    let mut pos = 0;
    while let Some(m) = START_SETTING.find_at(line, pos) {
        if !line[m.end()..].starts_with('=') {
            return true;
        }
        pos = m.start() + line[m.start()..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// The fixed budgets in the test code of one Rust file.
pub fn rust_wait_sites(source: &str, whole_file_is_test: bool) -> Vec<Found> {
    let lines: Vec<&str> = source.split('\n').collect();
    let masked = mask_rust(source);
    let ranges = regions(&masked, whole_file_is_test);
    if ranges.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, (line, at)) in masked.split('\n').zip(line_starts(&masked)).enumerate() {
        if !ranges.iter().any(|&(a, b)| at >= a && at < b) {
            continue;
        }
        let region: &str = if let Some(call) = WAIT_HELPER.find(line) {
            call_args(&masked, at + call.end() - 1)
        } else if start_setting(line) {
            line
        } else {
            ""
        };
        if region.is_empty() || smallest_literal(region) >= GUARD_SECONDS {
            continue;
        }
        if FAKE_SEAM.is_match(region) || expiry_waived(&lines, i) {
            continue;
        }
        out.push(found(
            i + 1,
            "a fixed Duration under 40 s given to a wait or a start setting: the host sets how long the thing needs",
        ));
    }
    out
}

/// The field names read in `text`, optionally leaving out what sits inside call arguments (`info(h.id)` reads no `id` of the subject).
fn fields_of(text: &str, outside_calls: bool) -> HashSet<String> {
    let mut t = text.to_string();
    if outside_calls {
        loop {
            let mut next = String::with_capacity(t.len());
            let mut last = 0;
            for m in CALL_GROUP.find_iter(&t) {
                // `(?<=\w)\([^()]*\)`: only the arguments of a call (a `(` right after a word character).
                let after_word = t[..m.start()]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                if after_word {
                    next.push_str(&t[last..m.start()]);
                    next.push_str("()");
                    last = m.end();
                }
            }
            next.push_str(&t[last..]);
            if next == t {
                break;
            }
            t = next;
        }
    }
    FIELD
        .captures_iter(&t)
        .filter(|c| !CALL_OR_PATH.is_match(&t[c.get(0).map_or(0, |m| m.end())..]))
        .map(|c| c[1].to_string())
        .collect()
}

fn raw_line<'a>(lines: &[&'a str], n: isize) -> &'a str {
    usize::try_from(n - 1).ok().and_then(|i| lines.get(i)).copied().unwrap_or("")
}

/// The statement races in the test code of one Rust file.
pub fn rust_race_sites(source: &str, whole_file_is_test: bool) -> Vec<Found> {
    let lines: Vec<&str> = source.split('\n').collect();
    let masked = mask_rust(source);
    let ranges = regions(&masked, whole_file_is_test);
    if ranges.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let line_of = |k: usize| masked.as_bytes()[..k].iter().filter(|b| **b == b'\n').count() + 1;
    for m in RACE_WAIT.find_iter(&masked) {
        if !ranges.iter().any(|&(a, b)| m.start() >= a && m.start() < b) {
            continue;
        }
        let open = m.end() - 1;
        let args = call_args(&masked, open);
        let Some(end) = masked[(open + args.len() + 1).min(masked.len())..]
            .find(';')
            .map(|p| p + open + args.len() + 1)
        else {
            continue;
        };
        let Some(stmt_end) = masked[end + 1..].find(';').map(|p| p + end + 1) else {
            continue;
        };
        let stmt = &masked[end + 1..stmt_end];
        if !ASSERT_STMT.is_match(stmt) || NONE_READ.is_match(stmt) {
            continue;
        }
        // The wait's own statement: what it is called on and the name it is bound to: an assertion on that name reads what the wait
        // returned, not state a thread may still write.
        let stmt_start = [b';', b'{', b'}']
            .iter()
            .filter_map(|c| masked.as_bytes()[..=m.start()].iter().rposition(|b| b == c))
            .max()
            .map_or(0, |p| p + 1);
        let head = &masked[stmt_start..m.start()];
        let mut read = fields_of(args, false);
        read.extend(fields_of(head, false));
        if let Some(bound) = LET_BOUND.captures(head).map(|c| c[1].to_string())
            && rx(&format!(r"\b{bound}\b")).is_match(stmt)
        {
            continue;
        }
        if !fields_of(stmt, true).iter().any(|f| !read.contains(f)) {
            continue;
        }
        let first = stmt.char_indices().find(|(_, c)| !is_js_space(*c)).map_or(0, |(i, _)| i);
        let at = line_of(end + 1 + first);
        let wait_line = line_of(m.start());
        let ordered = [wait_line as isize - 1, wait_line as isize, at as isize - 1]
            .iter()
            .any(|&n| reason_after(raw_line(&lines, n), &ORDERED_WAIVER).is_some())
            || reason_after(raw_line(&lines, at as isize - 1), &ORDERED_WAIVER).is_some();
        if ordered {
            continue;
        }
        out.push(found(
            at,
            "an assertion on a field the wait before it did not read: the writer may not have written it yet",
        ));
    }
    out
}

/// The current-status copies after a timer or settle wait in one TypeScript test file.
pub fn ts_race_sites(source: &str) -> Vec<Found> {
    let masked = mask_ts(source);
    let lines: Vec<&str> = masked.split('\n').collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(sp) = TS_SPREAD.captures(line) else { continue };
        // The previous statement: the nearest earlier non-blank line that ends a statement (`;` or `});`), read back to its start.
        let mut j = i as isize - 1;
        while j >= 0 && trim(lines[j as usize]).is_empty() {
            j -= 1;
        }
        if j < 0 {
            continue;
        }
        let j = j as usize;
        let mut k = j;
        while k > 0 && !STATEMENT_END.is_match(lines[k - 1].trim_end_matches(is_js_space)) {
            k -= 1;
        }
        let prev = lines[k..=j].join("\n");
        if !TS_TIMER_WAIT.is_match(&prev) || prev.contains(&format!("{}.", &sp[1])) {
            continue;
        }
        out.push(found(
            i + 1,
            "a copy of the current status right after a timer or settle wait: it is whichever state the race left",
        ));
    }
    out
}

/// The fixed budgets in one TypeScript test file: `{ timeout: n }` of less than 40 000 ms on a wait.
pub fn ts_wait_sites(source: &str) -> Vec<Found> {
    let lines: Vec<&str> = source.split('\n').collect();
    let masked = mask_ts(source);
    let mut out = Vec::new();
    for (i, (line, at)) in masked.split('\n').zip(line_starts(&masked)).enumerate() {
        let Some(call) = TS_WAIT.find(line) else { continue };
        let args = call_args(&masked, at + call.end() - 1);
        let Some(t) = TS_TIMEOUT.captures(args) else { continue };
        let ms: f64 = t[1].replace('_', "").parse().unwrap_or(0.0);
        if ms >= GUARD_SECONDS * 1000.0 {
            continue;
        }
        if expiry_waived(&lines, i) || clock_installed(&masked, at) {
            continue;
        }
        out.push(found(
            i + 1,
            "a fixed `timeout` under 40 s given to a wait: the host sets how long the thing needs",
        ));
    }
    out
}

/// The sites of a file tree: `finders` read TypeScript and Rust.
type TsFinder = fn(&str) -> Vec<Found>;
type RustFinder = fn(&str, bool) -> Vec<Found>;

fn sites_with(files: &[String], read: &dyn Fn(&str) -> Option<Rc<String>>, ts: TsFinder, rust: RustFinder) -> Vec<Site> {
    let mut out = Vec::new();
    for file in files {
        if SKIP_PATH.is_match(file) {
            continue;
        }
        let is_ts = TS_TEST.is_match(file);
        if !is_ts && !file.ends_with(".rs") {
            continue;
        }
        let Some(text) = read(file).filter(|t| !t.is_empty()) else {
            continue;
        };
        let found = if is_ts {
            ts(&text)
        } else {
            rust(&text, RUST_TEST_FILE.is_match(file))
        };
        let lines: Vec<&str> = text.split('\n').collect();
        for s in found {
            out.push(Site::new(file, s.line, &s.what, lines.get(s.line - 1).copied().unwrap_or("")));
        }
    }
    out
}

/// Every sleep in a file tree.
pub fn timing_sites(files: &[String], read: &dyn Fn(&str) -> Option<Rc<String>>) -> Vec<Site> {
    sites_with(files, read, ts_timing_sites, rust_timing_sites)
}

/// Every fixed budget in a file tree.
pub fn wait_sites(files: &[String], read: &dyn Fn(&str) -> Option<Rc<String>>) -> Vec<Site> {
    sites_with(files, read, ts_wait_sites, rust_wait_sites)
}

/// Every state race in a file tree.
pub fn race_sites(files: &[String], read: &dyn Fn(&str) -> Option<Rc<String>>) -> Vec<Site> {
    sites_with(files, read, ts_race_sites, rust_race_sites)
}

/// The 1-based line of a `retries` setting that can exceed 0 without `failOnFlakyTests` (ER-12), or 0 when the config is fine.
pub fn retries_without_flaky_failure(text: &str) -> usize {
    let code = mask_ts(text);
    // `\bretries\s*:(?!\s*0\s*(?:[,}\n]|$))`: a `retries` that is not plainly 0.
    let Some(m) = RETRIES.find_iter(&code).find(|m| !RETRIES_ZERO.is_match(&code[m.end()..])) else {
        return 0;
    };
    // `\bfailOnFlakyTests\s*:\s*(?!false\b)\S`: set, and to something that is not `false`.
    let flaky_set = FAIL_ON_FLAKY.find_iter(&code).any(|f| {
        let rest = &code[f.end()..];
        rest.chars().next().is_some_and(|c| !is_js_space(c)) && !FALSE_WORD.is_match(rest)
    });
    if flaky_set {
        return 0;
    }
    code.as_bytes()[..m.start()].iter().filter(|b| **b == b'\n').count() + 1
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn spec_for(path: &'static str) -> Spec<'static> {
    let stale_fix = match path {
        BASELINE_PATH => "Remove the entry (`./dev check baseline c71 --shrink` rewrites the file without it).",
        WAITS_BASELINE_PATH => "Remove the entry (`./dev check baseline c71-waits --shrink` rewrites the file without it).",
        _ => "Remove the entry (`./dev check baseline c71-races --shrink` rewrites the file without it).",
    };
    let grow_fix = "Remove the entries and fix the sites (wait on the condition, a fake clock, or a waiver with its reason).";
    Spec {
        id: "C71",
        rule: 49,
        path,
        stale_fix,
        grow_fix,
        list_added: true,
        shrink_ref: " (ADR 0041 §4)",
    }
}

fn fix_for(path: &str) -> &'static str {
    match path {
        BASELINE_PATH => {
            "Wait on the condition (an event, `expect.poll`, a locator assertion, `useTestClock`/`frozenClock`, the FakeClock), or for a real bound add `// conformance: hang-guard — <why>, <bound of at least 10 s>` on the line."
        }
        RACES_BASELINE_PATH => {
            "Wait for the field the assertion reads (a second `wait_until` on it), or force the order the test needs; build a pushed status from scratch instead of copying the current one (lessons: \"A test that copies the current status inherits whichever state the race left\")."
        }
        _ => {
            "Wait for the condition, ready or exit (ADR 0071: `wait_ready_or_exit`, `wait_until`), or pass the kit's `HANG_GUARD`/`UNTIL_CONNECTED`; a fixed budget under 40 s is a verdict the host speed decides. If the test examines that window, add `// conformance: expiry-under-test — <why>`."
        }
    }
}

/// The check.
pub struct C71;

impl Check for C71 {
    fn id(&self) -> &'static str {
        "C71"
    }

    fn rule(&self) -> u32 {
        49
    }

    fn title(&self) -> &'static str {
        "Tests do not settle on real time"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "app/e2e/a.spec.ts",
                    "await page.waitForTimeout(500);\n// await page.waitForTimeout(500);\n",
                ),
                (
                    "app/e2e/b.spec.ts",
                    "await page.waitForTimeout(500); // conformance: hang-guard — a 20 s bound\nawait page.locator('x').click();\n",
                ),
                ("crates/c/tests/s.rs", "fn t() {\n    std::thread::sleep(d);\n}\n"),
                ("crates/c/src/lib.rs", "fn p() { std::thread::sleep(d); }\n"),
            ],
            expect: vec![("app/e2e/a.spec.ts", 1), ("crates/c/tests/s.rs", 2)],
        }
    }

    fn control_config(&self) -> Vec<(&'static str, Value)> {
        vec![("timingLint", Value::Bool(true))]
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        if !truthy(ctx.config().get("timingLint")) {
            return CheckOutput::not_applicable("timingLint is off (the check is opt-in)");
        }
        let files = ctx.files();
        let mut out: Vec<Finding> = Vec::new();
        let mut probes = 0;
        for f in files.iter().filter(|f| PW_CONFIG.is_match(f) && !SKIP_PATH.is_match(f)) {
            probes += 1;
            let line = retries_without_flaky_failure(&ctx.read(f).map(|t| t.to_string()).unwrap_or_default());
            if line > 0 {
                out.push(Finding::error(
                    "C71",
                    49,
                    f,
                    line,
                    "`retries` can be above 0 without `failOnFlakyTests` (ER-12): a flaky test would pass its job unseen",
                    "Add `failOnFlakyTests: true` next to `retries` (Playwright 1.50+), so a test that needed its retry fails the run.",
                ));
            }
        }
        let read = |f: &str| ctx.read(f);
        let (mut baseline_probe, mut stale_unmeasured) = (false, false);
        let mut readable = 0;
        for (path, sites) in [
            (BASELINE_PATH, timing_sites(&files, &read)),
            (WAITS_BASELINE_PATH, wait_sites(&files, &read)),
            (RACES_BASELINE_PATH, race_sites(&files, &read)),
        ] {
            let spec = spec_for(path);
            let entries = match site_baseline::read(ctx, &spec) {
                Ok(e) => e,
                Err(broken) => {
                    out.push(*broken);
                    continue;
                }
            };
            readable += 1;
            let fresh = |s: &Site| {
                Finding::error(
                    "C71",
                    49,
                    &s.file,
                    s.line,
                    format!("{} (ER-12, rule 49): {}", s.what, head_units(trim(&s.text), 100)),
                    fix_for(path),
                )
            };
            let j = site_baseline::judge(ctx, &spec, &entries, &sites, &fresh);
            baseline_probe |= j.baseline_probe;
            stale_unmeasured |= j.stale_unmeasured;
            out.extend(j.moved);
            out.extend(j.fresh);
            out.extend(j.stale);
            out.extend(j.growth);
        }
        let (met, detail) = if stale_unmeasured {
            (
                false,
                "a C71 baseline is in a scoped run, which cannot tell which of its entries are stale: run the whole tree (no --files)"
                    .to_string(),
            )
        } else {
            (true, format!("{} Playwright configs and {readable} baselines read", probes))
        };
        let _ = units;
        let _ = slice_units;
        CheckOutput {
            findings: out,
            probes: (probes + readable + usize::from(baseline_probe)).max(1),
            completed: true,
            precondition: Precondition { met, detail },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bound_is_the_longest_number_with_a_unit() {
        assert_eq!(bound_seconds("a 20 s bound"), 20.0);
        assert_eq!(bound_seconds("90000 ms and 2 min"), 120.0);
        assert_eq!(bound_seconds("no number"), 0.0);
    }

    #[test]
    fn the_mask_blanks_comments_strings_and_templates_but_keeps_substitutions() {
        let m = mask_ts("a // x\n'b{' /* c\n d */ `t${ f(1) }u` /re/g.test(y)");
        assert_eq!(m.matches('\n').count(), 2);
        assert!(
            !m.contains('x') && !m.contains("t$") && !m.contains("u`") && m.contains("f(1)"),
            "{m}"
        );
    }

    #[test]
    fn a_site_is_a_sleep_a_wait_or_a_race_in_test_code_only() {
        assert_eq!(rust_timing_sites("fn p() { thread::sleep(d); }\n", false), []);
        assert_eq!(
            rust_timing_sites("#[cfg(test)]\nmod t {\n    fn a() { thread::sleep(d); }\n}\n", false).len(),
            1
        );
        assert_eq!(
            rust_wait_sites("fn a() { wait_until(Duration::from_secs(5), || x); }\n", true).len(),
            1
        );
        assert_eq!(
            rust_wait_sites("fn a() { wait_until(Duration::from_secs(60), || x); }\n", true).len(),
            0
        );
    }

    #[test]
    fn retries_need_failonflakytests_unless_zero() {
        assert_eq!(retries_without_flaky_failure("export default { retries: 0 };"), 0);
        assert_eq!(retries_without_flaky_failure("export default {\n  retries: 2,\n};"), 2);
        assert_eq!(
            retries_without_flaky_failure("export default { retries: 2, failOnFlakyTests: true };"),
            0
        );
        assert_eq!(
            retries_without_flaky_failure("export default { retries: 2, failOnFlakyTests: false };"),
            1
        );
    }
}
