//! C171: a Rust test builds an absolute path from parts under a temporary folder (`paddock_testkit::path::under`, `abs`), never from a
//! Unix-style literal such as `"/srv/dt"`. On Windows `/srv/dt` is not absolute (no drive), so a test that passes it to a validator
//! (`Path::is_absolute`, `dev_targets_of`, ...) fails there only: two Windows-only CI failures on 2026-11-25 (`join("wt/a/crates")` read
//! back as text, and "/dev-targets-x" is not absolute). Compare paths with `paddock_testkit::path::same_path`, never as text.
//!
//! Flagged, in Rust test code (the files under `tests/`, `tests.rs`, `*_test(s).rs`, and the `#[cfg(test)]` items of other files;
//! comments and string insides are masked, so only real code is read): a string literal that starts with `/` and a name, given to
//! `Path::new(..)`, `PathBuf::from(..)` or a known validator ([`VALIDATORS`]: `dev_targets_of`). Not flagged: an item behind `#[cfg(unix)]`
//! or `#[cfg(not(windows))]`, a file that starts with `#![cfg(unix)]` (a `/dev/null` case is Unix by nature), and a site with
//! `// conformance: abs-path — <why>` on its line or the line above, or on the line above the statement that holds it (rustfmt moves a
//! literal of a spread-out call below its comment: the throttle move, bf651d875).
//!
//! Split (user decision 2026-11-26, after a third Windows-only failure of this class, run 9116): a site on a line the change ADDS
//! (`git diff -M -U0` against the merge base with the gate's base ref, the working tree included; renames are detected, so the lines of a
//! file that only moved are not added, ER-21) is an ERROR, so no new Unix literal lands; every existing site stays a WARNING until the
//! 2026-12-09 review in docs/gates.toml sorts them (ER-41). When the base cannot be read the added lines are unknown: a warning outside
//! CI, a not-measured error in CI (ER-33, ADR 0089: a blocking check that cannot see its base does not pass).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C171-abs-path-literals.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c171-*.json` and `tests/it/check_c171.rs` holds this check to them. Positions are UTF-16
//! units, as the masked text is aligned to them.

use super::baseline::{self, Unmeasured};
use super::finding::Finding;
use super::jsre::rx;
use super::lex::rust::{mask, only_test_items, without_items_where};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const RULE: u32 = 42;
const FILE: &str = "tools/paddock-dev/src/check/c171.rs";
/// Functions that validate or derive a path and are given path text in tests; add a name here when a new validator needs the same care.
const VALIDATORS: [&str; 1] = ["dev_targets_of"];
const FIX: &str = "Use paddock-testkit::path (rule 42, share first). Build the path from parts under a temporary folder with `paddock_testkit::path::under` (or `paddock_testkit::path::abs` where no folder is needed) and compare with `paddock_testkit::path::same_path`, never as text. A Unix-only case sits behind `#[cfg(unix)]` or carries `// conformance: abs-path — <why>`.";
const MESSAGE: &str = "passes a Unix-style absolute path literal to a path constructor or validator: it is not absolute on Windows (the 2026-11-25 Windows-only CI failures)";

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*abs-path\s*[—–-]+\s*\S[^\n\r\u{2028}\u{2029}]{2,}"));
static SKIP_PATH: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?:^|/)(?:target|vendor|node_modules)/|(?:^|/)fixtures?/|^apps/debrief/docs/research/"));
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)tests/.+\.rs$|(?:^|/)tests\.rs$|_tests?\.rs$"));
/// The calls; the JavaScript pattern's `(?<![\w])` is checked by [`call_starts`] (the regex crate has no look-behind). The optional
/// `std::path::` of `Path::new` is not part of the match: its start is the same place for everything the check reads.
static CALL: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?:Path::new|PathBuf::from|{})\s*\(", VALIDATORS.join("|"))));
static UNIX_LITERAL: LazyLock<Regex> = LazyLock::new(|| rx(r#""(/[A-Za-z0-9_.~-][^"\n]*)""#));
static CFG_UNIX_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*#!\[\s*cfg\s*\(\s*unix\s*\)\s*\]"));
static OPEN_OR_CLOSE: LazyLock<Regex> = LazyLock::new(|| rx(r"(\w*)\s*\(|\)"));
static ARG_START: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|[,(])\s*&?\s*$"));
static UNIX: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*unix\s*$"));
static NOT_WINDOWS: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*not\s*\(\s*windows\s*\)\s*$"));

/// Whether a `cfg(..)` predicate (its inner text) names Unix only. The string insides are masked, so only `unix` and `not(windows)`.
fn unix_only(p: &str) -> bool {
    UNIX.is_match(p) || NOT_WINDOWS.is_match(p)
}

/// Whether a literal that follows `before` (the call's argument text up to it) is itself an argument: `("/a"`, `(x, "/a"` and
/// `(Some("/a")` are; `(abs("/a")` is not, because a helper turned it into a path of this OS (a wrapper is the fix this check asks for).
fn is_direct_argument(before: &str) -> bool {
    let mut opened: Vec<String> = Vec::new();
    for m in OPEN_OR_CLOSE.captures_iter(before) {
        if &m[0] == ")" {
            opened.pop();
        } else {
            opened.push(m.get(1).map_or(String::new(), |g| g.as_str().to_string()));
        }
    }
    let depth = opened.iter().filter(|w| w.as_str() != "Some").count();
    depth == 0 && ARG_START.is_match(before)
}

/// The 0-based index of the line where the statement holding `index` of `region` (masked text, UTF-16 units) starts: walks back over
/// brackets (an enclosing `(`, `[` or `{` of an expression continues, a closed group is skipped) to the previous `;`, an enclosing
/// block's `{` or a closed block's `}`.
fn statement_start_line(region: &[u16], index: usize) -> usize {
    let at = |i: usize| char::from_u32(u32::from(region[i])).unwrap_or('\u{fffd}');
    let mut depth = 0usize;
    let mut i = index as isize - 1;
    while i >= 0 {
        match at(i as usize) {
            ')' | ']' | '}' => {
                if at(i as usize) == '}' && depth == 0 {
                    break;
                }
                depth += 1;
            }
            '(' | '[' | '{' => {
                if depth > 0 {
                    depth -= 1;
                } else if at(i as usize) == '{' {
                    break;
                }
            }
            ';' if depth == 0 => break,
            _ => {}
        }
        i -= 1;
    }
    let mut start = (i + 1) as usize;
    while start < index && at(start).is_whitespace() {
        start += 1;
    }
    region[..start].iter().filter(|&&c| c == u16::from(b'\n')).count()
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// The UTF-16 index of byte offset `byte` of `s`.
fn units_before(s: &str, byte: usize) -> usize {
    s[..byte].encode_utf16().count()
}

/// The 1-based lines of the Unix-style literals of one file (empty for a file that is not Rust test code).
pub fn sites(text: &str, file: &str) -> Vec<usize> {
    if !file.ends_with(".rs") || SKIP_PATH.is_match(file) {
        return Vec::new();
    }
    let masked = mask(text);
    if CFG_UNIX_FILE.is_match(&masked) {
        return Vec::new();
    }
    let region_text = without_items_where(
        &if TEST_FILE.is_match(file) {
            masked
        } else {
            only_test_items(&masked)
        },
        &unix_only,
    );
    let region = utf16(&region_text);
    let source = utf16(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let waived = |n: usize| n >= 1 && lines.get(n - 1).is_some_and(|l| WAIVER.is_match(l));
    let mut out: Vec<usize> = Vec::new();
    for m in CALL.find_iter(&region_text) {
        let before = region_text[..m.start()].chars().next_back();
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let from = units_before(&region_text, m.end());
        let mut depth = 1i32;
        let mut end = from;
        while end < region.len() && depth > 0 {
            depth += match region[end] {
                x if x == u16::from(b'(') => 1,
                x if x == u16::from(b')') => -1,
                _ => 0,
            };
            end += 1;
        }
        let args = string(&source[from..end.min(source.len())]);
        for lit in UNIX_LITERAL.find_iter(&args) {
            let at = from + units_before(&args, lit.start());
            if region.get(at) != Some(&u16::from(b'"')) {
                continue; // masked away: a comment or the inside of another literal
            }
            if !is_direct_argument(&string(&region[from..at])) {
                continue;
            }
            let line = source[..at].iter().filter(|&&c| c == u16::from(b'\n')).count() + 1;
            let stmt = statement_start_line(&region, units_before(&region_text, m.start())) + 1;
            if [line, line.saturating_sub(1), stmt, stmt.saturating_sub(1)]
                .iter()
                .any(|&n| waived(n))
            {
                continue;
            }
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// The lines a change adds since the merge base, per file, or the reason git cannot say.
fn added_since(ctx: &Ctx) -> Result<HashMap<String, HashSet<usize>>, String> {
    let root = ctx.root();
    let cannot = |(what, _): (String, String)| format!("no merge base or diff ({})", what.chars().take(120).collect::<String>());
    let base = baseline::merge_base(root, &ctx.base_ref()).map_err(cannot)?;
    let mut args = vec!["diff"];
    args.extend(crate::git_diff::DIFF_FLAGS);
    args.extend([base.as_str(), "--", "*.rs"]);
    let diff = baseline::git(root, &args).map_err(cannot)?;
    let files =
        crate::git_diff::parse(&diff).map_err(|e| format!("no merge base or diff ({})", e.chars().take(120).collect::<String>()))?;
    let mut out: HashMap<String, HashSet<usize>> = HashMap::new();
    for f in files {
        let set = out.entry(f.path.clone()).or_default();
        for h in &f.hunks {
            set.extend(h.new_start..h.new_start + h.new_len);
        }
    }
    Ok(out)
}

/// The check.
pub struct C171;

impl Check for C171 {
    fn id(&self) -> &'static str {
        "C171"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Rust tests build absolute paths with paddock_testkit::path, never from a Unix-style literal"
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/tests/t.rs",
                    "fn t() {\n    let p = Path::new(\"/srv/dt\");\n    let q = abs(\"/srv/x\");\n    // conformance: abs-path — a Unix case\n    let r = PathBuf::from(\"/srv/y\");\n    let s = Path::new(\"relative\");\n}\n",
                ),
                ("crates/a/src/lib.rs", "fn f() { let p = Path::new(\"/srv/prod\"); }\n"),
            ],
            expect: vec![("crates/a/tests/t.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut found: Vec<(String, usize)> = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.ends_with(".rs") {
                continue;
            }
            let Ok(text) = ctx.read_needed(f) else { continue };
            probes += 1;
            if !text.contains("\"/") {
                continue;
            }
            found.extend(sites(&text, f).into_iter().map(|line| (f.clone(), line)));
        }
        let mut findings = Vec::new();
        if !found.is_empty() {
            // A tree of memory (the positive control) has no git: every site stays a warning.
            let added = if ctx.is_in_memory() { Ok(HashMap::new()) } else { added_since(ctx) };
            if let Err(reason) = &added {
                findings.push(baseline::unmeasured_finding(
                    ctx.in_ci(),
                    "C171",
                    RULE,
                    FILE,
                    "the added-line block",
                    &Unmeasured::NoBase(reason.clone()),
                ));
            }
            for (file, line) in &found {
                let is_new = added.as_ref().is_ok_and(|a| a.get(file).is_some_and(|s| s.contains(line)));
                findings.push(if is_new {
                    Finding::error("C171", RULE, file, *line, format!("{MESSAGE}; this line is new, so it blocks"), FIX)
                } else {
                    Finding::warn("C171", RULE, file, *line, MESSAGE, FIX)
                });
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}
