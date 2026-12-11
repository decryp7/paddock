//! C128: a test turns a pid it read from a file or a child's output into an identity with `ProcessId::of` (rule 53, ADR 0033; the ER-21
//! class "a test reads a pid from a file or stdout, then observes or acts on it after the code under test may have ended it": Spotter's
//! helper test in CI run 8118, f224dd0b4, and its review). By the time the test looks, the writer may have ended: `ProcessId::of` then
//! gives `None`, which a poll reads as "not yet" (a false timeout, Spotter's 10 s) or an `unwrap` turns into a panic; and when the pid
//! was handed on it gives the identity of whoever holds it now, which a failure path then ends (ER-14). Use
//! `paddock_testkit_start::recorded`: `read_pid_file` / `look_pid_file` (the file's modification time bounds the holder's start) and
//! `printed` (a stamp taken before the spawn), which answer `Recorded::Ended`, never "not yet" and never the next holder.
//!
//! Flagged, in Rust test code only (test files, and a file's test-only items: `#[cfg(test)]`, `cfg(all(unix, test))`, by item), with
//! comments and string insides masked: `ProcessId::of(` (or `ProcessId::of` passed as a function) whose statement parses text
//! (`.parse`), or whose argument is a name bound earlier in the same function by a `let` whose statement parses text. A pid from a
//! `Child` the test holds (`child.id()`) is not flagged: it cannot be handed on before the test reaps it.
//! Known gaps (not found): a pid parsed in another function and passed in (a `-> u32` helper), a pid parsed with something other than
//! `.parse`, a pid read from a deserialized field (`row.pid`, `v["pid"].as_u64()`) and one bound by a `for` over `ps` text.
//! A site that is fine carries `// conformance: recorded-pid — <why>` on its line or the line above.
//! Blocking (errors, mode gate) since its first green run on the real tree, ci.yml run 9065 (11cd82593, 2026-11-25; ER-41).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C128-recorded-pid.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c128-*.json` and `tests/it/check_c128.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{LineIndex, has_reason, rx};
use super::lex::rust::{mask, without_test_items};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*recorded-pid\s*([—–-]+)"));
static SKIP_PATH: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"(?:^|/)(?:target|vendor)/|(?:^|/)fixtures?/|^crates/paddock-testkit-start/src/recorded\.rs$|^crates/paddock-proc/src/identity\.rs$")
});
static RUST_TEST_FILE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?:^|/)(?:tests|benches)/.+\.rs$|(?:^|/)tests\.rs$|_tests?\.rs$"));
static SITE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bProcessId::of\b"));
static ARG: LazyLock<Regex> = LazyLock::new(|| rx(r"^ProcessId::of\s*\(\s*[*&]?\s*([A-Za-z_]\w*)\s*\)"));
const FIX: &str = "Read it with `paddock_testkit_start::recorded::read_pid_file` / `look_pid_file` (a pid file) or `printed` (a pid a child printed, with a `Stamp` taken before the spawn): they answer `Recorded::Ended` when the writer is gone, never \"not yet\" and never the process that got the pid next. A site that is fine carries `// conformance: recorded-pid — <why>`.";

/// The statement around `at`: from just past the last `;`, `{` or `}` before it to the next `;` (or the end).
fn statement(masked: &str, at: usize) -> &str {
    let before = &masked[..at];
    let start = [before.rfind(';'), before.rfind('{'), before.rfind('}')]
        .into_iter()
        .flatten()
        .max()
        .map_or(0, |i| i + 1);
    let end = masked[at..].find(';').map_or(masked.len(), |i| at + i);
    &masked[start..end]
}

/// `masked` with everything but the test-only items blanked (newlines and offsets kept): what an audit of test code reads.
fn only_test_items(masked: &str) -> String {
    let production = without_test_items(masked);
    masked
        .chars()
        .zip(production.chars())
        .map(|(m, p)| if m != '\n' && m == p { ' ' } else { m })
        .collect()
}

/// Whether the `let` that binds `name` last, before `upto` and after `fn_start`, has a statement that parses text.
fn bound_by_parse(masked: &str, fn_start: usize, upto: usize, name: &str) -> Option<bool> {
    let pattern = format!(r"\blet\s+(?:mut\s+)?(?:[^=;]*[(,\s])?{}\b[^=;]*=", regex::escape(name));
    let re = rx(&pattern);
    let scope = &masked[fn_start..upto];
    let last = re.find_iter(scope).last()?;
    Some(has_word_parse(statement(masked, fn_start + last.end())))
}

/// `/\.parse\b/` on a statement.
fn has_word_parse(s: &str) -> bool {
    static PARSES: LazyLock<Regex> = LazyLock::new(|| rx(r"\.parse\b"));
    PARSES.is_match(s)
}

/// The 1-based lines of the sites of one file. Empty for a file that is not Rust test code.
pub fn recorded_pid_sites(text: &str, file: &str) -> Vec<usize> {
    if !file.ends_with(".rs") || SKIP_PATH.is_match(file) {
        return Vec::new();
    }
    // The test code of the file: every test-only item of a production file, nothing hidden and nothing else read; the whole file for
    // a test file.
    let whole = mask(text);
    let masked = if RUST_TEST_FILE.is_match(file) { whole } else { only_test_items(&whole) };
    let lines = LineIndex::new(&masked);
    let text_lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<usize> = Vec::new();
    for m in SITE.find_iter(&masked) {
        let mut parsed = has_word_parse(statement(&masked, m.start()));
        if !parsed {
            if let Some(name) = ARG.captures(&masked[m.start()..]).map(|c| c[1].to_string()) {
                let fn_start = masked[..m.start()].rfind("fn ").unwrap_or(0);
                if let Some(p) = bound_by_parse(&masked, fn_start, m.start(), &name) {
                    parsed = p;
                }
            }
        }
        if !parsed {
            continue;
        }
        let line = lines.line(m.start());
        let waived = |n: Option<usize>| n.and_then(|n| text_lines.get(n)).is_some_and(|l| has_reason(l, &WAIVER));
        if waived(line.checked_sub(1)) || waived(line.checked_sub(2)) {
            continue;
        }
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// The check.
pub struct C128;

impl Check for C128 {
    fn id(&self) -> &'static str {
        "C128"
    }

    fn rule(&self) -> u32 {
        53
    }

    fn title(&self) -> &'static str {
        "Tests take a recorded pid's identity through the kit, never ProcessId::of"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/x/tests/a.rs",
                    "fn t() {\n    let pid: u32 = text.trim().parse().unwrap();\n    let id = ProcessId::of(pid);\n}\n",
                ),
                (
                    "crates/x/tests/b.rs",
                    "fn t() {\n    let id = ProcessId::of(child.id());\n}\n",
                ),
                (
                    "crates/x/src/lib.rs",
                    "fn p() { let pid: u32 = s.parse().unwrap(); ProcessId::of(pid); }\n",
                ),
            ],
            expect: vec![("crates/x/tests/a.rs", 3)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.ends_with(".rs") {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            probes += 1;
            if !text.contains("ProcessId::of") {
                continue;
            }
            for line in recorded_pid_sites(&text, f) {
                out.push(Finding::error(
                    "C128",
                    53,
                    f,
                    line,
                    "takes the identity of a pid read from a file or a child's output with `ProcessId::of`: a writer the code under test already ended reads as \"not yet\", and a handed-on pid as its new holder (rule 53, ER-14)",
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
                detail: format!("{probes} Rust sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
