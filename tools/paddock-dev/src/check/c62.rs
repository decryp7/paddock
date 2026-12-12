//! C62: every limit is in a registry and every registry row has a test (ADR 0019 check 2, plan 1.4b; Debrief ADR 0065 part 3).
//! Two directions, both at warning level until the Debrief list is reasoned (ADR 0019 phases it so):
//!  1. a row declared in a crate (`LimitRow::stop("id", ...)` or `id: LimitId::new("id")`) has a case in that crate, a `limit_cases!`
//!     entry (`name: "id" => stop(...)`) or a `limit_case!(stop|cut, REGISTRY, "id", ...)` call;
//!  2. in a crate that has a registry, a limit-shaped constant (`MAX_*`, `*_LIMIT`, `*_TIMEOUT`, `*_CAP`, `*_BUDGET`) that no registry
//!     file mentions is reported once per crate with its first names. Input-validation lengths are waived by name in
//!     `paddock.conformance.json` (`"limitWaivers": ["MAX_NAME", ...]`) or whole crates (`"limitSkip": ["crate"]`).
//!
//! A row is found two ways: the literal forms above, and any `const NAME: LimitRow = ...;` item, whose id is the first dotted string
//! literal in it (a crate's own helper such as `row("archive.entries", ...)` is no `LimitRow::stop`). Rows in `#[cfg(test)]` modules, in
//! tests/ and in tests.rs are fixtures and are not checked. The tests themselves run in Rust (`limit_cases!` compares the cases with the
//! registry's rows both ways); this check finds a missing case without compiling, and the unregistered constants no test can find.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C62-limit-completeness.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c62-*.json` and `tests/it/check_c62.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{DOT, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx, Mode};
use regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

const RULE: u32 = 40;

static ROW_ID: LazyLock<Regex> =
    LazyLock::new(|| rx(r#"\bLimitRow::stop\s*\(\s*"([a-z][a-z0-9_.]*)"|\bid\s*:\s*LimitId::new\s*\(\s*"([a-z][a-z0-9_.]*)""#));
static CASE_ID: LazyLock<Regex> =
    LazyLock::new(|| rx(r#""([a-z][a-z0-9_.]*)"\s*=>\s*(?:stop|cut)\s*\(|\blimit_case!\s*\(\s*(?:stop|cut)\s*,[^"]*"([a-z][a-z0-9_.]*)""#));
static LIMIT_CONST: LazyLock<Regex> = LazyLock::new(|| rx(r"\bconst\s+((?:MAX_[A-Z0-9_]+|[A-Z0-9_]+_(?:LIMIT|TIMEOUT|CAP|BUDGET)))\s*:"));
static ROW_ITEM: LazyLock<Regex> = LazyLock::new(|| rx(r"\bconst\s+[A-Z0-9_]+\s*:\s*LimitRow\s*="));
static ID_LITERAL: LazyLock<Regex> = LazyLock::new(|| rx(r#""([a-z][a-z0-9_]*\.[a-z0-9_.]*[a-z0-9_])""#));
static CFG_TEST: LazyLock<Regex> = LazyLock::new(|| rx(r"#\[cfg\(test\)\]"));
static CRATE_OF: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^({DOT}*?/?(?:crates/)?[^/]+)/(?:src|tests)/")));
static SKIPPED_DIR: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(fuzz|target)/"));
static TEST_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(tests/|tests\.rs$)"));

/// The end of the item that starts at `from`: the first `;` outside brackets, or the matching `}` of a block (strings skipped).
fn item_end(source: &str, from: usize) -> usize {
    let b = source.as_bytes();
    let mut depth: i64 = 0;
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => depth -= 1,
            b'}' => {
                depth -= 1;
                if depth <= 0 {
                    return i + 1;
                }
            }
            b';' if depth <= 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    source.len()
}

/// The source without its `#[cfg(test)]` items (a module, a function or a use), keeping the line count.
fn without_test_items(source: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for m in CFG_TEST.find_iter(source) {
        if m.start() < at {
            continue;
        }
        let end = item_end(source, m.end());
        out.push_str(&source[at..m.start()]);
        out.extend(source[m.start()..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
        at = end;
    }
    out.push_str(&source[at..]);
    out
}

fn line_at(source: &str, i: usize) -> usize {
    source[..i].matches('\n').count() + 1
}

/// Ids of the limit rows declared in a Rust source: `(id, line)`, in source order.
fn row_ids(source: &str) -> Vec<(String, usize)> {
    let mut found: BTreeMap<usize, (String, usize)> = BTreeMap::new();
    for m in ROW_ID.captures_iter(source) {
        let (at, id) = (
            m.get(0).map_or(0, |w| w.start()),
            m.get(1).or_else(|| m.get(2)).map_or("", |g| g.as_str()),
        );
        found.insert(at, (id.to_string(), line_at(source, at)));
    }
    for m in ROW_ITEM.find_iter(source) {
        let from = m.end();
        let item = &source[from..item_end(source, from)];
        if let Some(lit) = ID_LITERAL.captures(item) {
            let id = lit[1].to_string();
            if !found.values().any(|r| r.0 == id) {
                let at = from + lit.get(0).map_or(0, |w| w.start());
                found.insert(at, (id, line_at(source, at)));
            }
        }
    }
    found.into_values().collect()
}

/// Ids that a source has a case for.
fn case_ids(source: &str) -> Vec<String> {
    CASE_ID
        .captures_iter(source)
        .map(|m| m.get(1).or_else(|| m.get(2)).map_or(String::new(), |g| g.as_str().to_string()))
        .collect()
}

/// Names of the limit-shaped constants of a source (test modules are not skipped: a constant there is no limit either way).
fn limit_constants(source: &str) -> Vec<String> {
    LIMIT_CONST.captures_iter(source).map(|m| m[1].to_string()).collect()
}

/// The check.
pub struct C62;

impl Check for C62 {
    fn id(&self) -> &'static str {
        "C62"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Every limit row has a case, and limit-shaped constants are in a registry"
    }

    fn mode(&self) -> Mode {
        // Warnings only until the Debrief limit list is reasoned (ADR 0019 phases it).
        Mode::ReportOnly
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/src/lib.rs",
                    "const R: LimitRow = LimitRow::stop(\"a.no_case\", 1);\nconst S: LimitRow = LimitRow::stop(\"a.has_case\", 1);\n",
                ),
                ("crates/a/src/other.rs", "const MAX_LOOSE: usize = 3;\n"),
                (
                    "crates/a/tests/limits.rs",
                    "limit_cases! {\n    x: \"a.has_case\" => stop(got = 2, limit = 1),\n}\n",
                ),
            ],
            expect: vec![("crates/a/src/lib.rs", 1), ("crates/a/src/other.rs", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let skip: HashSet<String> = ctx.config().strings("limitSkip").into_iter().collect();
        let waived: HashSet<String> = ctx.config().strings("limitWaivers").into_iter().collect();
        let mut by_crate: Vec<(String, Vec<String>)> = Vec::new();
        for f in ctx.files().iter().filter(|x| x.ends_with(".rs") && !SKIPPED_DIR.is_match(x)) {
            let Some(c) = CRATE_OF.captures(f).map(|m| m[1].to_string()) else {
                continue;
            };
            if skip.contains(c.rsplit('/').next().unwrap_or("")) {
                continue;
            }
            match by_crate.iter_mut().find(|(name, _)| *name == c) {
                Some((_, files)) => files.push(f.clone()),
                None => by_crate.push((c, vec![f.clone()])),
            }
        }
        let mut out = Vec::new();
        let mut probes = 0;
        for (krate, files) in &by_crate {
            let mut rows: Vec<(String, usize, String)> = Vec::new();
            let mut cases: HashSet<String> = HashSet::new();
            let mut registry_text: Vec<String> = Vec::new();
            let mut constants: Vec<(String, String)> = Vec::new();
            for f in files {
                let Ok(src) = ctx.read_needed(f) else { continue };
                probes += 1;
                // A row declared in a `#[cfg(test)]` module or under tests/ is a fixture, not a limit.
                let found = if TEST_PATH.is_match(f) {
                    Vec::new()
                } else {
                    row_ids(&without_test_items(&src))
                };
                for (id, line) in &found {
                    rows.push((id.clone(), *line, f.clone()));
                }
                cases.extend(case_ids(&src));
                if !found.is_empty() {
                    registry_text.push(src.to_string());
                }
                for name in limit_constants(&src) {
                    constants.push((name, f.clone()));
                }
            }
            for (id, line, file) in &rows {
                if !cases.contains(id) {
                    out.push(Finding::warn(
                        "C62",
                        RULE,
                        file,
                        *line,
                        format!("limit row \"{id}\" has no limit_cases! case in {krate}"),
                        format!(
                            "Add `name: \"{id}\" => stop(got = ..., limit = ..., setting = ...)` (or `=> cut(...)`) to the crate's limit_cases! with the data at and over the limit."
                        ),
                    ));
                }
            }
            if rows.is_empty() {
                continue;
            }
            let mentioned = registry_text.join("\n");
            let mut loose: Vec<&str> = Vec::new();
            for (name, _) in &constants {
                if !waived.contains(name) && !loose.contains(&name.as_str()) && !rx(&format!(r"\b{name}\b")).is_match(&mentioned) {
                    loose.push(name);
                }
            }
            if let Some(first) = loose.first()
                && let Some((_, file)) = constants.iter().find(|(n, _)| n == first)
            {
                out.push(Finding::warn(
                    "C62",
                    RULE,
                    file,
                    1,
                    format!(
                        "{krate} has {} limit-shaped constant(s) no registry file mentions (first: {})",
                        loose.len(),
                        loose.iter().take(5).copied().collect::<Vec<_>>().join(", ")
                    ),
                    "Make each a row of the crate's registry with a case, or list the input-validation ones in \"limitWaivers\" of paddock.conformance.json.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}
