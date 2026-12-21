//! C201: no real clock decides a Rust test's verdict or a process start (decisions 693, 711, 852, 857; ER-12, ER-21, ER-62). One generic
//! check for a class seen again and again: **a wall clock decides whether a test passes or a start succeeds**, so a busy machine turns
//! it red (the sccache probe's 300 ms, the network stall guard, the browser watch, the ipc launch). Older partial checks each read one
//! name list; this one reads the shape. It is meant to replace C30, C71's Rust half and C193's test half.
//!
//! **Blocks from day one** (`Mode::Gate`, ER-41): no report-only entry and no baseline. `areas` lists only areas that are at zero.
//!
//! Read: the Rust test code of the files in scope (a file under a `tests` folder or named `tests.rs` or `*_tests.rs`, and the
//! `#[cfg(test)]` items of any other file), comments and string insides masked. The unit is the **function**: a function is read
//! line by line only when it touches the real world (a word of the built-in list: threads, sockets, processes, `Instant::now`,
//! `SystemClock`, real sleeps; plus `real_world_also` of the config; or a call to a function of the same file that does) and does not
//! run on a clock port (a word of `fake_clock`, matched as a whole word so `SystemClock` is not `Clock`, and no real clock call in it).
//! A pure judge that takes a `Duration` as data and no clock has no real-world word and needs no marker. One finding per line:
//! - **R1** a `Duration` built from a literal (`Duration::from_millis(300)`) or from a name bound to one in the same file on a line
//!   that is not a binding or an assertion: a time limit of the test's own that reaches a call, a field or a builder.
//! - **R2** a duration string (`"60s"`, `"--timeout=5s"`) given to a program on such a line.
//! - **R3** `.elapsed()`, `duration_since` or `Instant::now() -` on a line that does not print: elapsed time in a verdict.
//! - **R4** `thread::sleep(`: a real sleep.
//! - **R5** `let _ =` over `wait_timeout`, `recv_timeout` or `*_within(`: a wait result thrown away.
//! - **R6** (program code, whole tree) a start judged by hand: `HangWatch::new(` in a file that speaks of starting (`start_`, `Start`)
//!   and not of `StartJudge`, or `accept_while(` / `.start_timeout =` given a `Duration` literal. A start is judged only by
//!   `paddock_proc::StartJudge` (a child that is paused waits, a spinning one is told from an idle one); `HangWatch` is for a command
//!   that already runs.
//!
//! Blind spots (a finding is a place to read; a miss is a function with none of the words): a limit passed through a helper in another
//! file, a value computed at run time (`limit * 2`), a Duration inside a macro other than the assert forms, a real-world start the word
//! lists do not name.
//!
//! **Exempt:** a line with a hang-guard word (default `HANG_GUARD`), a fake-clock word, `Duration::ZERO` and `Duration::MAX`, and a
//! line carrying `// clock: expires — <the peer that never answers>` (the expiry is the subject of the test) or
//! `// clock: data — <why>` on it or on the line above; the same marker on the lines directly above a function, or on its signature
//! line, covers the function (the reason is read by the reviewer).
//!
//! **Config** is `conformance/c201.toml`, optional: `areas` (path prefixes; default the whole tree), `hang_guard`, `fake_clock` (the one
//! list of clock-port words), `real_world_also`. No path of one repository is in the code (ER-62). Rust host only.

use super::finding::Finding;
use super::lex::rust::{mask, production_lines};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use regex::Regex;
use std::sync::LazyLock;

/// The rule field: docs/rules.md rule 109's neighbour for tests; the clock rules of decision 852 (number given when the train lands).
const RULE: u32 = 852;

/// The config file, relative to the root.
pub const CONFIG: &str = "conformance/c201.toml";

const FIX: &str = "Judge by progress or an event, not a wall clock (ER-12): a hang bound is `paddock_testkit::HANG_GUARD`, time a test drives is a manual clock; a limit the test needs to run out carries `// clock: expires — <the peer that never answers>`.";

static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Duration::(from_(secs|millis|micros|nanos|secs_f64|secs_f32|mins|hours)|new)\(").expect("a fixed pattern")
});
static DURATION_STRING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""(?:--?[A-Za-z-]+[= ])?[0-9]+(?:\.[0-9]+)?(?:ms|s|m|h)""#).expect("a fixed pattern"));
static FN_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)").expect("a fixed pattern"));
static BINDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?(?:const|static|let(?:\s+mut)?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*[^=]+)?=\s*Duration::(from_|new\()")
        .expect("a fixed pattern")
});

/// What `conformance/c201.toml` holds.
#[derive(Debug, Default)]
pub struct Settings {
    /// Path prefixes the check reads; empty means the whole tree.
    pub areas: Vec<String>,
    /// Words that mark a hang bound (replaces the default).
    pub hang_guard: Option<Vec<String>>,
    /// Words that mark a clock the test drives (replaces the default).
    pub fake_clock: Option<Vec<String>>,
    /// Words that mark a function as touching the real world, besides the built-in std ones (threads, sockets, processes, real clocks).
    pub real_world_also: Vec<String>,
}

impl Settings {
    /// Reads the config text; a text that is not a table of the known keys is `Err` with what to fix.
    pub fn parse(text: &str) -> Result<Settings, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("{CONFIG}: {e}"))?;
        let list = |k: &str| -> Result<Option<Vec<String>>, String> {
            match table.get(k) {
                None => Ok(None),
                Some(toml::Value::Array(a)) => a
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("{CONFIG}: `{k}` holds only strings"))
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some),
                Some(_) => Err(format!("{CONFIG}: `{k}` is a list of strings")),
            }
        };
        if let Some(k) = table
            .keys()
            .find(|k| !["areas", "hang_guard", "fake_clock", "real_world_also"].contains(&k.as_str()))
        {
            return Err(format!("{CONFIG}: unknown key `{k}`"));
        }
        Ok(Settings {
            areas: list("areas")?.unwrap_or_default(),
            hang_guard: list("hang_guard")?,
            fake_clock: list("fake_clock")?,
            real_world_also: list("real_world_also")?.unwrap_or_default(),
        })
    }

    fn hang(&self) -> Vec<String> {
        self.hang_guard.clone().unwrap_or_else(|| vec!["HANG_GUARD".into()])
    }

    fn fake(&self) -> Vec<String> {
        self.fake_clock.clone().unwrap_or_else(|| {
            ["Clock", "ManualClock", "FakeClock", ".advance("]
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        })
    }

    fn real(&self) -> Vec<String> {
        {
            let mut all: Vec<String> = [
                "thread::spawn",
                "thread::scope",
                "thread::sleep",
                ".spawn(",
                "TcpStream",
                "TcpListener",
                "UdpSocket",
                "UnixStream",
                "UnixListener",
                "Command::new",
                "Instant::now",
                "SystemTime::now",
                "SystemClock",
                "wait_timeout",
                "recv_timeout",
                "HangWatch",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
            all.extend(self.real_world_also.iter().cloned());
            all
        }
    }

    fn in_scope(&self, rel: &str) -> bool {
        self.areas.is_empty() || self.areas.iter().any(|a| rel.starts_with(a.as_str()))
    }
}

/// Which rule a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// A duration string (`"60s"`) given to a program.
    R2,
    /// A literal limit reaches a call, a field or a builder.
    R1,
    /// Elapsed time in a verdict.
    R3,
    /// A real sleep.
    R4,
    /// A discarded wait result.
    R5,
    /// A start judged by hand in program code: a hang detector over a child that has not connected yet, or an accept deadline of
    /// a literal duration. A start is judged only by the one start judge (`StartJudge`, ADR 0031).
    R6,
}

fn marked(raw: &[&str], i: usize) -> bool {
    let has = |l: &str| l.contains("// clock: expires") || l.contains("// clock: data");
    has(raw[i]) || (i > 0 && has(raw[i - 1]))
}

fn is_assertion(m: &str) -> bool {
    let t = m.trim_start();
    t.starts_with("assert") || t.starts_with("debug_assert")
}

fn has_word(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(p) = line[from..].find(word) {
        let at = from + p;
        let before = line[..at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !id(before) && !id(after) {
            return true;
        }
        from = at + word.len();
    }
    false
}

/// The line spans (0-based, inclusive) of the outermost `fn` items of the masked text, by brace matching. A signature that ends in `;` has none.
fn fn_spans(m: &[&str]) -> Vec<(usize, usize)> {
    static FN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:pub(?:\([a-z: ]+\))?\s+)?(?:(?:async|const|unsafe)\s+)*fn\s+[A-Za-z_]").expect("a fixed pattern")
    });
    let mut out = Vec::new();
    let mut i = 0;
    while i < m.len() {
        if !FN.is_match(m[i]) {
            i += 1;
            continue;
        }
        // The body opens at the first `{` after the signature; a `;` first means a declaration with no body.
        let (mut depth, mut opened, mut end) = (0usize, false, None);
        'scan: for (j, line) in m.iter().enumerate().skip(i) {
            for c in line.chars() {
                match c {
                    '{' => {
                        depth += 1;
                        opened = true;
                    }
                    '}' if opened => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end = Some(j);
                            break 'scan;
                        }
                    }
                    ';' if !opened => break 'scan,
                    _ => {}
                }
            }
        }
        match end {
            Some(e) => {
                out.push((i, e));
                i = e + 1;
            }
            None => i += 1,
        }
    }
    out
}

/// The 1-based lines of test code in `text` that let a real clock decide, with the rule. `test_file`: the whole file is test code.
///
/// Per function: a test function that touches the real world (a word of `real_world`) and does not run on a clock port (a word of
/// `fake_clock` and no real clock call) is read line by line; every other function is not (a pure judge that takes a `Duration` as data
/// and no clock needs no marker).
pub fn scan(text: &str, test_file: bool, settings: &Settings) -> Vec<(usize, Rule)> {
    let masked = mask(text);
    let production = production_lines(text);
    let m: Vec<&str> = masked.split('\n').collect();
    let raw: Vec<&str> = text.split('\n').collect();
    let n = m.len().min(raw.len());
    let (hang, fake, real) = (settings.hang(), settings.fake(), settings.real());
    let test_line = |i: usize| test_file || (!m[i].trim().is_empty() && production[i].trim().is_empty());
    // The names a literal Duration is bound to in test code of this file.
    let mut names: Vec<(String, usize)> = Vec::new();
    for i in 0..n {
        if test_line(i)
            && !marked(&raw, i)
            && let Some(c) = BINDING.captures(m[i])
            && !hang.iter().any(|h| m[i].contains(h.as_str()))
        {
            names.push((c[1].to_string(), i));
        }
    }
    let mut out = Vec::new();
    let speaks_of_start = masked.contains("start_") || masked.contains("Start");
    let has_judge = masked.contains("StartJudge");
    // R6 reads program code.
    for i in 0..n {
        if !test_line(i) && !m[i].trim().is_empty() && !marked(&raw, i) {
            let l = m[i];
            let by_hand = (l.contains("HangWatch::new(") && speaks_of_start && !has_judge)
                || ((l.contains("accept_while(") || l.contains(".start_timeout =")) && LITERAL.is_match(l));
            if by_hand {
                out.push((i + 1, Rule::R6));
            }
        }
    }
    let spans = fn_spans(&m[..n]);
    let bodies: Vec<String> = spans.iter().map(|&(a, b)| m[a..=b].join("\n")).collect();
    let names_of: Vec<Option<String>> = spans
        .iter()
        .map(|&(a, _)| FN_NAME.captures(m[a]).map(|c| c[1].to_string()))
        .collect();
    // A function touches the real world by a word of its own, or by calling a function of this file that does (a helper that
    // starts a server); repeated until nothing is added.
    let mut touches: Vec<bool> = bodies.iter().map(|b| real.iter().any(|w| b.contains(w.as_str()))).collect();
    loop {
        let mut changed = false;
        for k in 0..spans.len() {
            if touches[k] {
                continue;
            }
            let calls = (0..spans.len()).any(|j| {
                touches[j]
                    && j != k
                    && names_of[j]
                        .as_deref()
                        .is_some_and(|nm| bodies[k].match_indices(nm).any(|(at, _)| calls_at(&bodies[k], at, nm)))
            });
            if calls {
                touches[k] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let exempt: Vec<bool> = spans
        .iter()
        .enumerate()
        .map(|(k, &(start, _))| {
            let body = &bodies[k];
            let real_clock = ["Instant::now", "SystemTime::now", "SystemClock", "thread::sleep"]
                .iter()
                .any(|w| body.contains(w));
            !test_line(start) || fn_marked(&raw, start) || (fake.iter().any(|f| has_fake(body, f)) && !real_clock)
        })
        .collect();
    // What a real-world function calls is read too: a limits helper (`fn quick() -> Limits`) hands its literals to the real world.
    let mut active: Vec<bool> = (0..spans.len()).map(|k| touches[k] && !exempt[k]).collect();
    loop {
        let mut changed = false;
        for k in 0..spans.len() {
            if !active[k] {
                continue;
            }
            for j in 0..spans.len() {
                if active[j] || exempt[j] || j == k {
                    continue;
                }
                if names_of[j]
                    .as_deref()
                    .is_some_and(|nm| bodies[k].match_indices(nm).any(|(at, _)| calls_at(&bodies[k], at, nm)))
                {
                    active[j] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (k, &(start, end)) in spans.iter().enumerate() {
        if !active[k] {
            continue;
        }
        for i in start..=end {
            if !test_line(i) || m[i].trim().is_empty() || marked(&raw, i) {
                continue;
            }
            let l = m[i];
            if hang.iter().any(|h| l.contains(h.as_str())) || fake.iter().any(|f| has_fake(l, f)) {
                continue;
            }
            let printing = ["println!", "eprintln!", "print!", "eprint!", "format!", "log::"]
                .iter()
                .any(|p| l.contains(p));
            if l.contains("thread::sleep(") {
                out.push((i + 1, Rule::R4));
            } else if l.contains("let _ =") && ["wait_timeout", "recv_timeout", "_within("].iter().any(|w| l.contains(w)) {
                out.push((i + 1, Rule::R5));
            } else if !printing && (l.contains(".elapsed()") || l.contains("duration_since") || l.contains("Instant::now() -")) {
                out.push((i + 1, Rule::R3));
            } else if !is_assertion(l) && BINDING.captures(l).is_none() {
                let literal = LITERAL.is_match(&l.replace("Duration::ZERO", "").replace("Duration::MAX", ""));
                let through_name = names.iter().any(|(n, at)| *at != i && has_word(l, n));
                if literal || through_name {
                    out.push((i + 1, Rule::R1));
                } else if !printing && DURATION_STRING.is_match(raw[i]) {
                    out.push((i + 1, Rule::R2));
                }
            }
        }
    }
    out.sort_unstable_by_key(|(l, _)| *l);
    out.dedup();
    out
}

/// Whether `name` at byte `at` of `body` is a call: a whole word followed by `(`.
fn calls_at(body: &str, at: usize, name: &str) -> bool {
    let before = body[..at].chars().next_back();
    let rest = &body[at + name.len()..];
    !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && rest.trim_start().starts_with('(')
}

/// A fake-clock word: a method (`.advance(`) is found as text, a type by whole word (`Clock` is not `SystemClock`).
fn has_fake(text: &str, word: &str) -> bool {
    if word.chars().all(|c| c.is_alphanumeric() || c == '_') {
        has_word(text, word)
    } else {
        text.contains(word)
    }
}

/// A function carries a marker on its own signature line or on the attribute and comment lines directly above it.
fn fn_marked(raw: &[&str], start: usize) -> bool {
    let has = |l: &str| l.contains("// clock: expires") || l.contains("// clock: data");
    if has(raw[start]) {
        return true;
    }
    let mut i = start;
    while i > 0 {
        let t = raw[i - 1].trim_start();
        if t.starts_with("#[") || t.starts_with("//") {
            if has(t) {
                return true;
            }
            i -= 1;
        } else {
            break;
        }
    }
    false
}

fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C201;

impl Check for C201 {
    fn id(&self) -> &'static str {
        "C201"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "no real clock decides a Rust test's verdict: no literal limit, real sleep, elapsed compare or discarded wait"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        // The probe's shapes (the sccache probe tests, 2026-12-21): each must be seen; the same with a hang guard or a marker must not.
        let bad = "#[test]\nfn t() {\n    let l = Limits { probe: Duration::from_millis(300), ..quick() };\n    std::thread::sleep(std::time::Duration::from_secs(1));\n    let _ = rx.recv_timeout(w);\n    assert!(t.elapsed() < w);\n}\n";
        let good = "#[test]\nfn t() {\n    let l = Limits { probe: HANG_GUARD, ..quick() };\n    // clock: expires — a peer that never answers\n    let m = Limits { probe: Duration::from_millis(50), ..quick() };\n    clock.advance(Duration::from_secs(5));\n}\n";
        Control {
            files: vec![("crates/a/tests/it/bad.rs", bad), ("crates/b/tests/it/good.rs", good)],
            expect: vec![
                ("crates/a/tests/it/bad.rs", 3),
                ("crates/a/tests/it/bad.rs", 4),
                ("crates/a/tests/it/bad.rs", 5),
                ("crates/a/tests/it/bad.rs", 6),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let settings = match ctx.read(CONFIG).map(|t| Settings::parse(&t)) {
            None => Settings::default(),
            Some(Ok(s)) => s,
            Some(Err(why)) => {
                // A broken config reads nothing and says so: never a silent pass (ER-33).
                return CheckOutput {
                    findings: vec![Finding::error(
                        "C201",
                        RULE,
                        CONFIG,
                        1,
                        why,
                        "Fix the file: `areas`, `hang_guard` and `fake_clock` are lists of strings.",
                    )],
                    probes: 0,
                    completed: true,
                    precondition: Precondition {
                        met: true,
                        detail: "config unreadable".into(),
                    },
                };
            }
        };
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f) && settings.in_scope(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            for (line, rule) in scan(&text, test_file(f), &settings) {
                let what = match rule {
                    Rule::R2 => "a duration string is given to a program",
                    Rule::R1 => "a fixed Duration literal reaches a call, field or builder of a test",
                    Rule::R3 => "elapsed time decides a test's verdict",
                    Rule::R4 => "a real sleep in a test",
                    Rule::R5 => "a wait result is thrown away",
                    Rule::R6 => "a start is judged by hand: use paddock_proc::StartJudge (ADR 0031)",
                };
                findings.push(Finding::error(
                    "C201",
                    RULE,
                    f,
                    line,
                    format!("{what}: a busy machine turns it red"),
                    FIX,
                ));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str) -> Vec<(usize, Rule)> {
        scan(text, true, &Settings::default())
    }

    #[test]
    fn a_literal_limit_in_a_field_a_call_and_a_bound_name_is_r1_in_a_function_that_touches_the_real_world() {
        let t = "fn t() {\n    let s = TcpStream::connect(a);\n    let l = Limits { probe: Duration::from_millis(300) };\n    run(Duration::from_secs(5));\n    const W: Duration = Duration::from_secs(2);\n    run(W);\n}\n";
        assert_eq!(hits(t), vec![(3, Rule::R1), (4, Rule::R1), (6, Rule::R1)]);
    }

    #[test]
    fn a_pure_judge_that_takes_a_duration_as_data_needs_no_marker() {
        let t = "fn t() {\n    let s = backoff(3, Duration::from_secs(1));\n    run(Duration::from_millis(5));\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn assertions_zero_hang_guard_fake_clocks_and_markers_are_not_findings() {
        let t = "fn t() {\n    let s = TcpStream::connect(a);\n    assert_eq!(d, Duration::from_secs(1));\n    run(Duration::ZERO);\n    run(HANG_GUARD);\n    clock.advance(Duration::from_secs(9));\n    // clock: expires — the peer is silent\n    run(Duration::from_millis(50));\n    run(Duration::from_secs(3)); // clock: data — a size\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn a_function_on_a_clock_port_has_no_wall_clock_but_a_real_clock_beside_it_does() {
        let port = "fn t() {\n    let c = ManualClock::new();\n    let h = std::thread::spawn(move || run(Duration::from_secs(30)));\n}\n";
        assert!(hits(port).is_empty(), "{:?}", hits(port));
        let both = "fn t() {\n    let c = ManualClock::new();\n    let t = Instant::now();\n    run(Duration::from_secs(30));\n}\n";
        assert_eq!(hits(both), vec![(4, Rule::R1)]);
        let system = "fn t() {\n    let c = SystemClock;\n    run(Duration::from_secs(30));\n}\n";
        assert_eq!(hits(system), vec![(3, Rule::R1)], "SystemClock is not the word Clock");
    }

    #[test]
    fn a_marker_above_the_function_covers_all_of_it() {
        let t = "// clock: expires — the peer never answers\n#[test]\nfn t() {\n    let s = TcpStream::connect(a);\n    run(Duration::from_millis(5));\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn a_function_that_calls_a_helper_that_touches_the_real_world_does_too() {
        let t = "fn serve() { let l = TcpListener::bind(a); }\nfn t() {\n    serve();\n    run(Duration::from_secs(3));\n}\nfn pure() {\n    run(Duration::from_secs(3));\n}\n";
        assert_eq!(hits(t), vec![(4, Rule::R1)]);
    }

    #[test]
    fn a_limits_helper_that_a_real_world_function_calls_is_read_too() {
        let t = "fn quick() -> Limits {\n    Limits { probe: Duration::from_millis(1500) }\n}\nfn t() {\n    let s = TcpStream::connect(a);\n    run(quick());\n}\nfn unrelated() -> Limits {\n    Limits { probe: Duration::from_millis(7) }\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R1)]);
    }

    #[test]
    fn a_sleep_an_elapsed_compare_a_discarded_wait_and_a_duration_string_are_r4_r3_r5_r2() {
        let t = "fn t() {\n    thread::sleep(w);\n    assert!(t.elapsed() < w);\n    let _ = cv.wait_timeout(g, w);\n    eprintln!(\"{:?}\", t.elapsed());\n    cmd.arg(\"60s\");\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R4), (3, Rule::R3), (4, Rule::R5), (6, Rule::R2)]);
    }

    #[test]
    fn a_start_judged_by_hand_in_program_code_is_r6() {
        let hand = "fn launch() {\n    let mut w = HangWatch::new(limit, 0);\n    let start_timeout = limit;\n}\n";
        assert_eq!(scan(hand, false, &Settings::default()), vec![(2, Rule::R6)]);
        let judged = "fn launch() {\n    let j = StartJudge::new(p, \"x\");\n    let mut w = HangWatch::new(limit, 0);\n}\n";
        assert!(scan(judged, false, &Settings::default()).is_empty());
        let lit = "fn f() {\n    host.accept_while(pid, Duration::from_secs(15), &mut alive);\n}\n";
        assert_eq!(scan(lit, false, &Settings::default()), vec![(2, Rule::R6)]);
        let command = "fn run() {\n    let w = HangWatch::new(limit, 0);\n}\n";
        assert!(
            scan(command, false, &Settings::default()).is_empty(),
            "a command that already runs is not a start"
        );
    }

    #[test]
    fn production_code_comments_and_strings_are_not_read() {
        let prod = "pub fn f() { run(Duration::from_secs(5)); }\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let s = TcpStream::connect(a);\n        run(Duration::from_secs(5));\n    }\n}\n";
        assert_eq!(scan(prod, false, &Settings::default()), vec![(6, Rule::R1)]);
        let c = "fn t() {\n    let s = TcpStream::connect(a);\n    // run(Duration::from_secs(5));\n    let x = \"Duration::from_secs(5)\";\n}\n";
        assert!(hits(c).is_empty());
    }

    #[test]
    fn the_config_narrows_the_areas_and_replaces_the_words() {
        let s = Settings::parse("areas = [\"crates/a/\"]\nhang_guard = [\"BOUND\"]\nreal_world_also = [\"Rig::up\"]").unwrap();
        assert!(s.in_scope("crates/a/x.rs") && !s.in_scope("crates/b/x.rs"));
        assert_eq!(
            scan("fn t() {\n    Rig::up();\n    run(Duration::from_secs(1));\n}\n", true, &s),
            vec![(3, Rule::R1)]
        );
        assert!(scan("fn t() {\n    Rig::up();\n    run(BOUND);\n}\n", true, &s).is_empty());
        assert!(
            scan("fn t() {\n    run(Duration::from_secs(1));\n}\n", true, &s).is_empty(),
            "Rig::up is what starts the real world here"
        );
        assert!(Settings::parse("areaz = []").is_err() && Settings::parse("areas = 3").is_err());
    }
}
