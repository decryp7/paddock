//! C201: no real clock decides a Rust test's verdict (decisions 693, 711, 852, 857; ER-12, ER-21, ER-62). One generic check
//! for a class seen again and again: **a fixed real-time limit, a real sleep or an elapsed-time compare decides whether a test passes**,
//! so a busy machine turns it red (the sccache probe's 300 ms, the chromium stall, the plugin start wait). Four older partial checks each
//! read one name list and let every new shape through; this one reads the shape. It is meant to replace C30, C71's Rust half and C193's
//! test half once it blocks (the research note `real-clock-tests-2026-12-21`, section 4).
//!
//! Read: the Rust test code of the files in scope (a file under a `tests` folder or named `tests.rs` or `*_tests.rs`, and the
//! `#[cfg(test)]` items of any other file), comments masked. Rules, one finding per line:
//! - **R1** a `Duration` built from a literal (`Duration::from_millis(300)`) or from a name bound to one in the same file (`const`
//!   or `let`) on a line that is not a comparison or an assertion: a limit of the test's own that reaches a call, a field or a builder.
//! - **R3** `.elapsed()`, `duration_since` or `Instant::now() -` on a line that does not print: elapsed time in a verdict.
//! - **R4** `thread::sleep(`: a real sleep.
//! - **R5** `let _ =` over `wait_timeout`, `recv_timeout` or `*_within(`: a wait result thrown away.
//! - **R6** (program code, whole tree) a start judged by hand: `HangWatch::new(` in a file that speaks of starting (`start_`, `Start`)
//!   and not of `StartJudge`, or `accept_while(` / `.start_timeout =` given a `Duration` literal. A start is judged only by `StartJudge`
//!   (a child that is paused waits, a spinning one is told from an idle one); `HangWatch` is for a command that already runs.
//! Not yet read (blind spots, next slice): R2 (a duration string such as `"60s"` given to a program), a value computed at run time
//! (`limit * 2`), a limit passed through a helper in another file, a Duration inside a macro other than the assert forms.
//!
//! **Exempt:** a line with a hang-guard word (default `HANG_GUARD`), a fake-clock word (default `ManualClock`, `FakeClock`, `ManualPace`,
//! `TestSeams`, `.advance(`), `Duration::ZERO` and `Duration::MAX`, and a line carrying `// clock: expires — <the peer that never answers>`
//! or `// clock: data — <why>` on it or on the line above (the reason is read by the reviewer).
//!
//! **Config** is `conformance/c201.toml`, optional: `areas` (path prefixes; the check reads only these, default the whole tree),
//! `hang_guard`, `fake_clock`. No path of one repository is in the code (ER-62). **Report-only** (`Mode::ReportOnly`) at its start; it
//! blocks per area as each area's fix branch lists the area in `areas` at zero findings (ER-41; no baseline). Lexical by design: a
//! finding is a place to read. Rust host only.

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
        if let Some(k) = table.keys().find(|k| !["areas", "hang_guard", "fake_clock"].contains(&k.as_str())) {
            return Err(format!("{CONFIG}: unknown key `{k}`"));
        }
        Ok(Settings {
            areas: list("areas")?.unwrap_or_default(),
            hang_guard: list("hang_guard")?,
            fake_clock: list("fake_clock")?,
        })
    }

    fn hang(&self) -> Vec<String> {
        self.hang_guard.clone().unwrap_or_else(|| vec!["HANG_GUARD".into()])
    }

    fn fake(&self) -> Vec<String> {
        self.fake_clock.clone().unwrap_or_else(|| {
            ["ManualClock", "FakeClock", "ManualPace", "TestSeams", ".advance("]
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        })
    }

    fn in_scope(&self, rel: &str) -> bool {
        self.areas.is_empty() || self.areas.iter().any(|a| rel.starts_with(a.as_str()))
    }
}

/// Which rule a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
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

/// The 1-based lines of test code in `text` that let a real clock decide, with the rule. `test_file`: the whole file is test code.
pub fn scan(text: &str, test_file: bool, settings: &Settings) -> Vec<(usize, Rule)> {
    let masked = mask(text);
    let production = production_lines(text);
    let m: Vec<&str> = masked.split('\n').collect();
    let raw: Vec<&str> = text.split('\n').collect();
    let (hang, fake) = (settings.hang(), settings.fake());
    let test_line = |i: usize| test_file || (!m[i].trim().is_empty() && production[i].trim().is_empty());
    // The names a literal Duration is bound to in test code of this file.
    let mut names: Vec<(String, usize)> = Vec::new();
    for i in 0..m.len().min(raw.len()) {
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
    for i in 0..m.len().min(raw.len()) {
        if !test_line(i) && !m[i].trim().is_empty() && !marked(&raw, i) {
            let l = m[i];
            let by_hand = (l.contains("HangWatch::new(") && speaks_of_start && !has_judge)
                || ((l.contains("accept_while(") || l.contains(".start_timeout =")) && LITERAL.is_match(l));
            if by_hand {
                out.push((i + 1, Rule::R6));
            }
            continue;
        }
        if !test_line(i) || m[i].trim().is_empty() || marked(&raw, i) {
            continue;
        }
        let l = m[i];
        if hang.iter().any(|h| l.contains(h.as_str())) || fake.iter().any(|f| l.contains(f.as_str())) {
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
            }
        }
    }
    out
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
        Mode::ReportOnly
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
                    Rule::R1 => "a fixed Duration literal reaches a call, field or builder of a test",
                    Rule::R3 => "elapsed time decides a test's verdict",
                    Rule::R4 => "a real sleep in a test",
                    Rule::R5 => "a wait result is thrown away",
                    Rule::R6 => "a start is judged by hand: use paddock_proc::StartJudge (ADR 0031)",
                };
                findings.push(Finding::warn(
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
    fn a_literal_limit_in_a_field_a_call_and_a_bound_name_is_r1() {
        let t = "fn t() {\n    let l = Limits { probe: Duration::from_millis(300) };\n    run(Duration::from_secs(5));\n    const W: Duration = Duration::from_secs(2);\n    run(W);\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R1), (3, Rule::R1), (5, Rule::R1)]);
    }

    #[test]
    fn assertions_zero_hang_guard_fake_clocks_and_markers_are_not_findings() {
        let t = "fn t() {\n    assert_eq!(d, Duration::from_secs(1));\n    run(Duration::ZERO);\n    run(HANG_GUARD);\n    clock.advance(Duration::from_secs(9));\n    // clock: expires — the peer is silent\n    run(Duration::from_millis(50));\n    run(Duration::from_secs(3)); // clock: data — a size\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn a_sleep_an_elapsed_compare_and_a_discarded_wait_are_r4_r3_r5() {
        let t = "fn t() {\n    thread::sleep(w);\n    assert!(t.elapsed() < w);\n    let _ = cv.wait_timeout(g, w);\n    eprintln!(\"{:?}\", t.elapsed());\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R4), (3, Rule::R3), (4, Rule::R5)]);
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
        let prod = "pub fn f() { run(Duration::from_secs(5)); }\n#[cfg(test)]\nmod tests {\n    fn t() {\n        run(Duration::from_secs(5));\n    }\n}\n";
        assert_eq!(scan(prod, false, &Settings::default()), vec![(5, Rule::R1)]);
        let c = "fn t() {\n    // run(Duration::from_secs(5));\n    let s = \"Duration::from_secs(5)\";\n}\n";
        assert!(hits(c).is_empty());
    }

    #[test]
    fn the_config_narrows_the_areas_and_replaces_the_words() {
        let s = Settings::parse("areas = [\"crates/a/\"]\nhang_guard = [\"BOUND\"]").unwrap();
        assert!(s.in_scope("crates/a/x.rs") && !s.in_scope("crates/b/x.rs"));
        assert!(scan("fn t() { run(BOUND); run(HANG_GUARD_X); }\n", true, &s).is_empty());
        assert!(Settings::parse("areaz = []").is_err() && Settings::parse("areas = 3").is_err());
    }
}
