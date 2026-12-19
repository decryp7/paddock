//! C31: ADR and rule numbers are unique (rule 40; problem B18: parallel branches each took "the next number"). Files in `docs/adr/`
//! named `NNNN-title.md` (four digits) must not share a number, and a number is written the same way in every name. Rules in
//! `docs/rules.md` (`N. **Title.**` lines) use a number once. A branch writes a new rule as `NEW-<slug>. **...` and `./dev land` numbers it
//! on the merged tree (`./dev rules number`), so a placeholder is a warning on a branch and an error on main: the run's role is read with
//! `ci_runs::role`, the one reader (the caller passes `RunOptions::main_run`; this layer cannot use it), never from a branch name. A `rule NEW-<slug>` citation whose
//! placeholder is gone is an error: the rule was numbered by hand and the citation missed (`./dev rules number` does both, user decision
//! 332); test folders are not read.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C31-adr-numbers.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c31-*.json` and `tests/it/check_c31.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// The rules file.
pub const RULES: &str = "docs/rules.md";

static ADR: LazyLock<Regex> = LazyLock::new(|| rx(r"^docs/adr/(\d+)-[^/]+\.md$"));
static RULE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(\d+)\. \*\*"));
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| rx(r"^NEW-[a-z0-9-]+\. \*\*"));
static PLACEHOLDER_SLUG: LazyLock<Regex> = LazyLock::new(|| rx(r"^NEW-([a-z0-9-]+)\. \*\*"));
// JavaScript's `/\brules?\s+NEW-([a-z0-9]+(?:-[a-z0-9]+)*)/gi`: its `i` folds ASCII letters only, so the classes are written out (the
// `regex` crate's `(?i)` would also fold `ſ` and the Kelvin sign).
static CITATION: LazyLock<Regex> = LazyLock::new(|| rx(r"\b[Rr][Uu][Ll][Ee][Ss]?\s+[Nn][Ee][Ww]-([A-Za-z0-9]+(?:-[A-Za-z0-9]+)*)"));
static CITED_READ: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:md|rs|mjs|js|ts|toml|ya?ml|json|sh)$"));
static CITED_NOT_READ: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"(?:^|/)(?:conformance/test|tests?|fixtures?|node_modules|target)/|(?:^|/)(?:Cargo\.lock|package-lock\.json)$|(?:^|/)tests\.rs$")
});

/// A number as JavaScript's `Number` reads a run of digits: exact up to 2^53, the nearest double beyond (two long numbers that
/// differ only past that read as one, on both hosts).
fn number(digits: &str) -> f64 {
    digits.parse::<f64>().unwrap_or(f64::INFINITY)
}

/// The number as `String(n)` writes it (an integer below 1e21: its digits; beyond: exponent form, which no ADR reaches).
fn js_string(n: f64) -> String {
    if n.is_finite() && n < 1e21 {
        format!("{n:.0}")
    } else {
        format!("{n:e}").replace('e', "e+")
    }
}

/// A total key for an `f64` that is never NaN (digits only).
fn key(n: f64) -> u64 {
    n.to_bits()
}

/// The check.
pub struct C31;

impl Check for C31 {
    fn id(&self) -> &'static str {
        "C31"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "ADR and rule numbers are unique"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("docs/adr/0007-queue.md", "# ADR\n"),
                ("docs/adr/0007-notifier.md", "# ADR\n"),
                ("docs/adr/0008-ok.md", "# ADR\n"),
                ("docs/adr/README.md", "# ADRs\n"),
                ("docs/other/0007-x.md", "x\n"),
                (RULES, "# Rules\n\n1. **A.** x\n2. **B.** y\n1. **C.** z\n"),
                // `\x67` is `g`: written so, this file cites no rule itself (the check reads it on the real tree).
                ("AGENTS.md", "See rule NEW-\x67one.\n"),
                ("crates/x/tests/a.rs", "// rule NEW-\x67one\n"),
            ],
            expect: vec![
                ("AGENTS.md", 1),
                ("docs/adr/0007-notifier.md", 1),
                ("docs/adr/0007-queue.md", 1),
                (RULES, 5),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        // Numbers in ascending order, each with its files in the order of the listing.
        let mut by_number: BTreeMap<u64, (f64, Vec<String>)> = BTreeMap::new();
        let files = ctx.files();
        for f in files.iter() {
            let Some(m) = ADR.captures(f) else { continue };
            let digits = &m[1];
            if digits.len() != 4 {
                out.push(Finding::error(
                    "C31",
                    40,
                    f,
                    1,
                    format!("the number {digits} is not four digits"),
                    "Name ADRs NNNN-title.md with a four-digit number.",
                ));
            }
            let n = number(digits);
            by_number.entry(key(n)).or_insert_with(|| (n, Vec::new())).1.push(f.clone());
        }
        // `key` keeps the order of non-negative doubles.
        for (n, files) in by_number.values() {
            if files.len() > 1 {
                for f in files {
                    out.push(Finding::error(
                        "C31",
                        40,
                        f,
                        1,
                        format!(
                            "ADR number {:0>4} is used by {} files: {}",
                            js_string(*n),
                            files.len(),
                            files.join(", ")
                        ),
                        "Renumber the later one to the next free number (merge the branches first, then take the number).",
                    ));
                }
            }
        }
        out.extend(rule_numbers(ctx));
        out.extend(dangling_citations(ctx));
        CheckOutput {
            findings: out,
            probes: files.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} files listed", files.len()),
            },
        }
    }
}

fn rule_numbers(ctx: &Ctx) -> Vec<Finding> {
    if !ctx.exists(RULES) {
        return Vec::new();
    }
    let Some(text) = ctx.read(RULES) else {
        return Vec::new();
    };
    rule_numbers_of(&text, ctx.main_run())
}

/// The findings of one rules file for a run of `role`: a placeholder is an error on the main role's run, a warning anywhere else.
fn rule_numbers_of(text: &str, main_run: bool) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut at: BTreeMap<u64, (f64, Vec<usize>)> = BTreeMap::new();
    for (i, l) in text.split('\n').enumerate() {
        if let Some(m) = RULE.captures(l) {
            let n = number(&m[1]);
            at.entry(key(n)).or_insert_with(|| (n, Vec::new())).1.push(i + 1);
        }
        if PLACEHOLDER.is_match(l) {
            let fix = "`./dev land` numbers it on the merged tree and replaces every `rule NEW-<slug>` citation; it must not reach main. On main: run `./dev rules number` on a branch and land it.";
            out.push(if main_run {
                Finding::error(
                    "C31",
                    40,
                    RULES,
                    i + 1,
                    "a NEW- rule placeholder is on main: it was never numbered",
                    fix,
                )
            } else {
                Finding::warn("C31", 40, RULES, i + 1, "a NEW- rule placeholder is on the tree", fix)
            });
        }
    }
    for (n, ls) in at.values() {
        if ls.len() > 1 {
            out.push(Finding::error(
                "C31",
                40,
                RULES,
                ls[1],
                format!(
                    "rule number {} is used {} times (lines {})",
                    js_string(*n),
                    ls.len(),
                    ls.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
                ),
                "Write a new rule as `NEW-<slug>.`; the integrator numbers it at landing.",
            ));
        }
    }
    out
}

/// `./dev rules number` (user decision 332) numbers every `NEW-<slug>` rule and rewrites every `rule NEW-<slug>` citation in one step. A
/// citation of a slug that has no `NEW-<slug>.` placeholder in docs/rules.md is what a hand-numbered rule leaves behind (the placeholder
/// became a number, a citation or a check's rule field did not follow), so it is an error. Test folders hold invented text and are not
/// read.
fn dangling_citations(ctx: &Ctx) -> Vec<Finding> {
    if !ctx.exists(RULES) {
        return Vec::new();
    }
    let rules = ctx.read(RULES).map(|t| t.to_string()).unwrap_or_default();
    let open: std::collections::HashSet<String> = rules
        .split('\n')
        .filter_map(|l| PLACEHOLDER_SLUG.captures(l).map(|m| m[1].to_ascii_lowercase()))
        .collect();
    let mut out = Vec::new();
    for f in ctx.files().iter() {
        if !CITED_READ.is_match(f) || CITED_NOT_READ.is_match(f) {
            continue;
        }
        let Some(text) = ctx.read(f) else { continue };
        if text.is_empty() || !text.to_ascii_lowercase().contains("new-") {
            continue;
        }
        for (i, line) in text.split('\n').enumerate() {
            for m in CITATION.captures_iter(line) {
                let slug = &m[1];
                if open.contains(&slug.to_ascii_lowercase()) {
                    continue;
                }
                out.push(Finding::error(
                    "C31",
                    40,
                    f,
                    i + 1,
                    format!(
                        "`rule NEW-{slug}` is cited but docs/rules.md has no `NEW-{slug}.` rule: the rule was numbered by hand and this citation (or a check's rule field) was missed"
                    ),
                    "Run `./dev rules number` on a branch that still has the placeholder, or replace the citation with the rule's number and set the check's rule field to it.",
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::finding::Severity;

    #[test]
    fn a_placeholder_is_an_error_on_the_main_role_and_a_warning_on_every_other_role() {
        let text = "# Rules\n\n1. **A.** x\nNEW-test-hooks. **B.** y\n";
        let f = rule_numbers_of(text, false);
        assert_eq!((f.len(), f[0].severity), (1, Severity::Warn), "a branch");
        let f = rule_numbers_of(text, true);
        assert_eq!((f.len(), f[0].severity, f[0].line), (1, Severity::Error, 4), "main");
        assert!(
            rule_numbers_of("# Rules\n\n1. **A.** x\n", true).is_empty(),
            "a numbered tree is clean on main"
        );
    }

    #[test]
    fn numbers_read_and_write_as_javascript_does() {
        assert_eq!(js_string(number("0007")), "7");
        assert_eq!(js_string(number("12345")), "12345");
        assert_eq!(format!("{:0>4}", js_string(number("7"))), "0007");
    }
}
