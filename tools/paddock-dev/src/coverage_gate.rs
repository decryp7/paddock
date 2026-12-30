//! `./dev coverage-gate <lcov.info> [minimum percent]`: the line-coverage gate over an lcov file (decision 379: the port of
//! `scripts/coverage-gate.mjs`, which it replaces). The floor (default 90) is over everything and gates. The security code in
//! [`SECURITY`] has a 99% target that is report-only (a `::warning::` with the files below it) until the privileged and trust tests land.
//!
//! Every line of the file counts. With `--library <name>` the minimum holds for each library named, not for the whole (ADR 0050, no library
//! below 90 %), and the rest is only shown. A library of which the file holds no line is an error, never a pass (ER-33).
//!
//! A minimum that is not a finite number is a usage error (ER-33); the script printed `NaN` in its error line and exited 1.
//!
//! Differences from the script, kept on purpose and listed in the hand-off: an unreadable lcov file is one `::error::` line and exit 1
//! (the script threw a stack trace, exit 1); ties in the crate table compare by byte order (the script used ICU `localeCompare`, equal
//! for the lower-case hyphenated crate names); a minimum written as hex, octal or binary (`0x10`) is not a number here (the script
//! read it as one).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
use crate::js_value::{js_number, js_show, to_fixed2};
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use regex::Regex;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::LazyLock;

/// The floor of the workspace when no minimum is given.
pub const DEFAULT_MINIMUM: &str = "90";
/// The target of the security code (report-only: a hint by design, it names the files below the target; the privileged and trust tests
/// are not written, and a gate before them would fail on code nobody can test yet).
// report-only: by design -- a target the security code is measured against, not a floor that stops a landing
pub const SECURITY_MINIMUM: f64 = 99.0;

/// One security pattern: how it prints (the JS literal the script printed) and what it matches. The middle one needs a look-ahead,
/// which the `regex` crate does not have, so a pattern is a function.
pub struct Pattern {
    /// The pattern as the warning prints it.
    pub shown: &'static str,
    /// Whether a source path is in this area.
    pub matches: fn(&str) -> bool,
}

/// A pattern that is a literal of this file (its tests run every one).
fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

static ENV_PRIVATE: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|/)paddock-env/src/private\.rs$"));
static SERVICE_PRIVILEGED: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|/)paddock-service/src/privileged/"));
static IPC_TRUST: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|/)paddock-ipc/src/(?:trust|identity)\.rs$"));
static CRATES_FOLDER: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|/)(?:crates|kit)/([^/]+)/"));
static FIRST_FOLDER: LazyLock<Regex> = LazyLock::new(|| re(r"^([^/]+)/"));

/// Security code that keeps the strict minimum: paddock-env's private module, paddock-service's privileged side (a test double
/// `trust_fake.rs` is not security code), paddock-ipc's trust and identity.
pub const SECURITY: [Pattern; 3] = [
    Pattern {
        shown: r"/(?:^|\/)paddock-env\/src\/private\.rs$/",
        matches: |p| ENV_PRIVATE.is_match(p),
    },
    Pattern {
        shown: r"/(?:^|\/)paddock-service\/src\/privileged\/(?!trust_fake\.rs$)/",
        matches: |p| SERVICE_PRIVILEGED.find_iter(p).any(|m| &p[m.end()..] != "trust_fake.rs"),
    },
    Pattern {
        shown: r"/(?:^|\/)paddock-ipc\/src\/(?:trust|identity)\.rs$/",
        matches: |p| IPC_TRUST.is_match(p),
    },
];

/// The crate a source path belongs to: the folder after `crates/` or `kit/`, else the first folder of a relative path.
pub fn crate_of(path: &str) -> String {
    if let Some(c) = CRATES_FOLDER.captures(path).or_else(|| FIRST_FOLDER.captures(path)) {
        return c[1].to_string();
    }
    "(other)".to_string()
}

/// Lines and hits of one crate or file.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    /// Counted lines.
    pub total: u64,
    /// Lines run at least once.
    pub hit: u64,
}

/// What [`measure`] found.
#[derive(Default, Debug)]
pub struct Measured {
    /// Everything counted.
    pub all: Count,
    /// Per crate.
    pub crates: BTreeMap<String, Count>,
    /// Security lines in total.
    pub security: Count,
    /// Per security file, in first-seen order.
    pub security_files: Vec<(String, Count)>,
    /// Which patterns of [`SECURITY`] saw a file.
    pub matched: [bool; 3],
}

/// Reads lcov text.
pub fn measure(lcov: &str) -> Measured {
    let mut out = Measured::default();
    let mut file = String::new();
    for line in lcov.split('\n') {
        if let Some(f) = line.strip_prefix("SF:") {
            file = f.to_string();
        } else if let Some(rest) = line.strip_prefix("DA:") {
            // `DA:<line>,<count>[,<checksum>]`
            let count = js_number(rest.split(',').nth(1).unwrap_or(""));
            let hit = count > 0.0;
            out.all.total += 1;
            out.all.hit += u64::from(hit);
            if let Some(k) = SECURITY.iter().position(|p| (p.matches)(&file)) {
                out.matched[k] = true;
                out.security.total += 1;
                out.security.hit += u64::from(hit);
                let at = match out.security_files.iter().position(|(f, _)| *f == file) {
                    Some(i) => i,
                    None => {
                        out.security_files.push((file.clone(), Count::default()));
                        out.security_files.len() - 1
                    }
                };
                out.security_files[at].1.total += 1;
                out.security_files[at].1.hit += u64::from(hit);
            }
            let c = out.crates.entry(crate_of(&file)).or_default();
            c.total += 1;
            c.hit += u64::from(hit);
        }
    }
    out
}

fn percent_of(c: Count) -> f64 {
    if c.total == 0 {
        100.0
    } else {
        100.0 * c.hit as f64 / c.total as f64
    }
}

/// The per-crate table, the crates with most uncovered lines first.
pub fn table(crates: &BTreeMap<String, Count>) -> String {
    let mut rows: Vec<(&String, Count, u64)> = crates.iter().map(|(n, c)| (n, *c, c.total - c.hit)).collect();
    rows.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(b.0)));
    let width = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0).max(5);
    let mut out = vec![format!(
        "{:<width$} {:>7} {:>7} {:>7} {:>7}",
        "crate", "lines", "covered", "missing", "%"
    )];
    for (name, c, missing) in rows {
        out.push(format!(
            "{name:<width$} {:>7} {:>7} {:>7} {:>7}",
            c.total,
            c.hit,
            missing,
            to_fixed2(percent_of(c))
        ));
    }
    out.join("\n")
}

/// What is wrong with one library, when something is.
fn below(library: &str, found: Option<Count>, min: f64) -> Option<String> {
    let Some(c) = found.filter(|c| c.total > 0) else {
        return Some(format!(
            "::error::{library}: not measured, the file holds no line of it. Next step: check the name, and that the coverage run tests this library."
        ));
    };
    let percent = percent_of(c);
    (percent < min).then(|| {
        format!(
            "::error::{library}: line coverage {}% is below the minimum {}%: {} lines uncovered. Next step: add tests for this library.",
            to_fixed2(percent),
            js_show(min),
            c.total - c.hit
        )
    })
}

/// Runs the gate over lcov text: the output lines and the exit code. The rule: the aggregate is at least the minimum, or, when
/// `libraries` names some, each of them is.
pub fn gate(lcov: &str, minimum: &str, libraries: &[String]) -> (Exit, Vec<String>) {
    let m = measure(lcov);
    let percent = if m.all.total == 0 {
        0.0
    } else {
        100.0 * m.all.hit as f64 / m.all.total as f64
    };
    let mut lines = vec![
        format!("lines {}/{} = {}%", m.all.hit, m.all.total, to_fixed2(percent)),
        table(&m.crates),
    ];
    let unmatched: Vec<&str> = SECURITY
        .iter()
        .enumerate()
        .filter(|(k, _)| !m.matched[*k])
        .map(|(_, p)| p.shown)
        .collect();
    // Named libraries are those of another workspace, and the security code lies in `crates/`.
    if libraries.is_empty() && (m.security.total == 0 || !unmatched.is_empty()) {
        let which = if unmatched.is_empty() {
            "any security pattern".to_string()
        } else {
            unmatched.join(", ")
        };
        lines.push(format!(
            "::warning::security code: not measured (no file in the lcov matches {which}). Next step: check SECURITY in tools/paddock-dev/src/coverage_gate.rs and the llvm-cov ignore regex."
        ));
    }
    if m.security.total > 0 {
        let sp = 100.0 * m.security.hit as f64 / m.security.total as f64;
        lines.push(format!(
            "security lines {}/{} = {}% (target {}%, report-only)",
            m.security.hit,
            m.security.total,
            to_fixed2(sp),
            SECURITY_MINIMUM
        ));
        if sp < SECURITY_MINIMUM {
            let below: Vec<String> = m
                .security_files
                .iter()
                .filter(|(_, c)| c.hit < c.total && 100.0 * c.hit as f64 / (c.total as f64) < SECURITY_MINIMUM)
                .map(|(f, c)| format!("{f} {}/{}", c.hit, c.total))
                .collect();
            lines.push(format!(
                "::warning::security code line coverage {}% is below the {}% target (report-only until the privileged/trust tests land). Files below it: {}",
                to_fixed2(sp),
                SECURITY_MINIMUM,
                below.join(", ")
            ));
        }
    }
    let min = js_number(minimum);
    if !libraries.is_empty() {
        let faults: Vec<String> = libraries.iter().filter_map(|l| below(l, m.crates.get(l).copied(), min)).collect();
        let exit = if faults.is_empty() { Exit::Ok } else { Exit::Failure };
        lines.extend(faults);
        return (exit, lines);
    }
    let pass = m.all.total > 0 && percent >= min;
    if !pass {
        let needed = if min.is_nan() {
            f64::NAN
        } else {
            ((min / 100.0 * m.all.total as f64).ceil() - m.all.hit as f64).max(0.0)
        };
        lines.push(format!(
            "::error::line coverage {}% is below the minimum {}%: {} lines uncovered, {} more must be covered. Next step: add tests for the crates at the top of the table above.",
            to_fixed2(percent),
            js_show(min),
            m.all.total - m.all.hit,
            js_show(needed)
        ));
    }
    (if pass { Exit::Ok } else { Exit::Failure }, lines)
}

/// Arguments of `coverage-gate`.
#[derive(Args)]
pub struct CoverageGateArgs {
    /// The lcov file (`lcov.info`).
    lcov: Option<PathBuf>,
    /// The lowest line coverage in percent that passes (default 90).
    minimum: Option<String>,
    /// A library that has to reach the minimum itself; repeat it for each. Then no minimum holds for the whole.
    #[arg(long = "library", value_name = "NAME")]
    libraries: Vec<String>,
}

impl CoverageGateArgs {
    /// The arguments of a call from code.
    pub fn new(lcov: Option<PathBuf>, minimum: Option<String>) -> CoverageGateArgs {
        CoverageGateArgs {
            lcov,
            minimum,
            libraries: Vec::new(),
        }
    }
}

/// `coverage-gate`.
pub fn command(a: &CoverageGateArgs) -> Result<Report, CliError> {
    let Some(path) = &a.lcov else {
        return Err(CliError::usage("usage: dev coverage-gate <lcov.info> [minimum percent]"));
    };
    // ER-33: a floor that cannot be read is refused here; the script judged against NaN and printed it.
    let minimum = a.minimum.as_deref().unwrap_or(DEFAULT_MINIMUM);
    if minimum.trim().is_empty() || !js_number(minimum).is_finite() {
        return Err(CliError::usage(format!(
            "coverage-gate: the minimum '{}' is not a number. Next step: pass a decimal percentage such as 90 (the default) or 66.5.",
            minimum.trim()
        )));
    }
    let text = std::fs::read_to_string(path).map_err(|e| {
        CliError::failure(format!(
            "::error::coverage-gate: {} cannot be read: {e}. Next step: run the coverage step that writes it first.",
            path.display()
        ))
    })?;
    let (exit, lines) = gate(&text, minimum, &a.libraries);
    Ok(Report::new(json!({ "exit": exit.code(), "lines": lines }), lines.join("\n")).with_exit(exit))
}
