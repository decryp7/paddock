//! C51 (report-only, the narrow first step of ADR 0031 section 8: start and spawn waits only, not every `Duration` wait): a start or
//! spawn is judged on run state, not on a fixed wait (ADR 0031). Warns, never fails, about non-test Rust that gives a starting process or
//! service a fixed time to become ready:
//! - a `Duration` constant, static or struct field whose name says START, SPAWN, LAUNCH or READY and also TIMEOUT, LIMIT, DEADLINE, WAIT,
//!   GRACE, BUDGET or WINDOW (`START_LIMIT`, `start_timeout`, `ready_deadline`);
//! - inside a `fn` whose name starts with start, spawn, launch or boot: `Deadline::after(`, `recv_timeout(`, `wait_timeout(` /
//!   `wait_timeout_while(`, or `Instant::now() +`.
//!
//! A site passes with `// cap: <why>`, `// external: <why>`, `// shutdown: <why>`, `// ui: <why>` or `// pace: <why>` (a throttle or
//! poll interval that bounds nothing) on the line or the line above, or when the line uses `Patience` (the shared start judge,
//! `paddock_proc::StartJudge`). Scope: `crates/`, `apps/*/crates`, `apps/*/app/src-tauri` and `tools/`; `tests/`, `benches/`,
//! `examples/`, `fuzz/` and in-file `#[cfg(test)]` modules are skipped. A source that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C51-start-waits.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c51-*.json` and `tests/it/check_c51.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{DOT, UnitIndex, is_js_space, rx};
use super::lex::rust::mask;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"//\s*(?:cap|external|shutdown|ui|pace):\s*\S{DOT}{{2,}}")));
static SCOPE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:crates/|tools/|apps/[^/]+/crates/|apps/[^/]+/app/src-tauri/)"));
static SKIP: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)(?:tests|benches|examples|fuzz)/"));
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?i)\b((?:const|static)\s+)?([A-Za-z0-9_]*(?:START|SPAWN|LAUNCH|READY)[A-Za-z0-9_]*(?:TIMEOUT|LIMIT|DEADLINE|WAIT|GRACE|BUDGET|WINDOW)[A-Za-z0-9_]*)\s*:\s*(?:Option<\s*)?(?:std::time::)?Duration\b",
    )
});
static IN_START_FN: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\b(?:Deadline::after|Instant::now\(\)\s*\+|\.recv_timeout|\.wait_timeout(?:_while)?)\s*\(?"));
static START_FN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+((?:start|spawn|launch|boot)(?:_\w*)?)\b"));
static ANY_FN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+\w+"));
static PATIENCE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bPatience\b"));
static TEST_MOD: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*mod\s+\w+\s*\{"));

/// One fixed start wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartWait {
    /// The 1-based line.
    pub line: usize,
    /// What it is.
    pub what: String,
}

/// `text` with every in-file `#[cfg(test)] mod name { ... }` blanked (newlines kept), up to its closing brace, so code after it still
/// counts. Positions are UTF-16 units, as the masked text counts them.
fn without_tests(text: &str) -> String {
    let masked = mask(text);
    let units: Vec<u16> = masked.encode_utf16().collect();
    let at = UnitIndex::new(&masked);
    let mut out: Vec<u16> = text.encode_utf16().collect();
    for m in TEST_MOD.find_iter(&masked) {
        let start = at.at(m.start());
        let mut depth = 0i64;
        let mut end = units.len();
        let mut i = at.at(m.end()) - 1;
        while i < units.len() {
            if units[i] == u16::from(b'{') {
                depth += 1;
            } else if units[i] == u16::from(b'}') {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
            i += 1;
        }
        for u in out.iter_mut().take(end.min(units.len())).skip(start) {
            if *u != u16::from(b'\n') {
                *u = u16::from(b' ');
            }
        }
    }
    String::from_utf16_lossy(&out)
}

/// The indent of a line: JavaScript's `l.search(/\S/)` (-1 for a blank line).
fn indent(line: &str) -> i64 {
    line.chars()
        .position(|c| !is_js_space(c))
        .map_or(-1, |p| line.chars().take(p).map(char::len_utf16).sum::<usize>() as i64)
}

/// The fixed start waits in one Rust source that carry no waiver, by line.
pub fn start_waits(source: &str) -> Vec<StartWait> {
    let text = without_tests(source);
    let masked = mask(&text);
    let lines: Vec<&str> = text.split('\n').collect();
    let waived = |line: usize| {
        let here = lines.get(line - 1).copied().unwrap_or("");
        let above = if line >= 2 {
            lines.get(line - 2).copied().unwrap_or("")
        } else {
            ""
        };
        WAIVER.is_match(&format!("{here}\n{above}")) || PATIENCE.is_match(here)
    };
    let mut out = Vec::new();
    let ml: Vec<&str> = masked.split('\n').collect();
    for (i, l) in ml.iter().enumerate() {
        if let Some(m) = NAMED.captures(l)
            && !waived(i + 1)
        {
            out.push(StartWait {
                line: i + 1,
                what: format!("`{}` is a fixed time for a start", &m[2]),
            });
        }
    }
    // Calls inside start-like functions: the function runs from its `fn` line to the next `fn` at the same or lower indent.
    let mut current: Option<(String, i64)> = None;
    for (i, l) in ml.iter().enumerate() {
        let f = START_FN.captures(l);
        if let Some(f) = &f {
            current = Some((f[1].to_string(), indent(l)));
        } else if let Some((_, ind)) = &current
            && ANY_FN.is_match(l)
            && indent(l) <= *ind
        {
            current = None;
        }
        if let Some((name, _)) = &current
            && f.is_none()
            && IN_START_FN.is_match(l)
            && !waived(i + 1)
        {
            out.push(StartWait {
                line: i + 1,
                what: format!("a fixed wait inside `{name}`"),
            });
        }
    }
    out.sort_by_key(|s| s.line);
    out
}

/// The check.
pub struct C51;

impl Check for C51 {
    fn id(&self) -> &'static str {
        "C51"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Starts are judged on run state, not on a fixed wait (report-only)"
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("crates/a/src/lib.rs", "pub fn a() {}\npub const START_LIMIT: Duration = D;\n"),
                (
                    "crates/a/src/ok.rs",
                    "// cap: a product rule\npub const START_LIMIT: Duration = D;\n",
                ),
                ("crates/a/tests/t.rs", "pub const START_LIMIT: Duration = D;\n"),
            ],
            expect: vec![("crates/a/src/lib.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.ends_with(".rs") || !SCOPE.is_match(f) || SKIP.is_match(f) {
                continue;
            }
            probes += 1;
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            for s in start_waits(&text) {
                out.push(Finding::warn(
                    "C51",
                    40,
                    f,
                    s.line,
                    format!("{}: a working start must not fail only because time passed (ADR 0031, ER-19)", s.what),
                    "Judge it with `paddock_proc::StartJudge` / `StartWatch`, or mark a real cap with `// cap: <why>` (also `external`, `shutdown`, `ui`, `pace`).",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust sources in scope read"),
            },
        }
        .unless_unread(&unread)
    }
}
