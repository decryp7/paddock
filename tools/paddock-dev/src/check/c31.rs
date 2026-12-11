//! C31: ADR and rule numbers are unique (rule 40; problem B18: parallel branches each took "the next number"). Files in `docs/adr/`
//! named `NNNN-title.md` (four digits) must not share a number, and a number is written the same way in every name. Rules in
//! `docs/rules.md` (`N. **Title.**` lines) use a number once. A branch writes a new rule as `NEW-<slug>. **...` and the train integrator
//! numbers it at landing (user, 2026-11-25), so a placeholder is a warning here, never an error.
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
            ],
            expect: vec![("docs/adr/0007-notifier.md", 1), ("docs/adr/0007-queue.md", 1), (RULES, 5)],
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
    let mut out = Vec::new();
    let mut at: BTreeMap<u64, (f64, Vec<usize>)> = BTreeMap::new();
    for (i, l) in text.split('\n').enumerate() {
        if let Some(m) = RULE.captures(l) {
            let n = number(&m[1]);
            at.entry(key(n)).or_insert_with(|| (n, Vec::new())).1.push(i + 1);
        }
        if PLACEHOLDER.is_match(l) {
            out.push(Finding::warn(
                "C31",
                40,
                RULES,
                i + 1,
                "a NEW- rule placeholder is on the tree",
                "The train integrator assigns the next free number at landing and replaces every `rule NEW-<slug>` citation; it must not reach main.",
            ));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_and_write_as_javascript_does() {
        assert_eq!(js_string(number("0007")), "7");
        assert_eq!(js_string(number("12345")), "12345");
        assert_eq!(format!("{:0>4}", js_string(number("7"))), "0007");
    }
}
