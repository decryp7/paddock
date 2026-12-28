//! `dev audit npm`: the apps' plain npm audit of production dependencies with the family's approved exceptions
//! (`scripts/npm-audit-allow.json`, ER-46). The port of `scripts/npm-audit.mjs` (user decision 379: the script is gone), with the same
//! lines and exit codes, which `tests/golden/npm-audit/cases.json` holds as recorded from the script:
//!
//! - exit 0: passed; 1: an advisory not allowed or an exception that has ended (no date, user decision 526: a fix exists in range); 2: a broken allow list or usage;
//!   6: the audit did not look (npm could not run, a report that cannot be read or judged), never a pass (ER-33).
//! - A finding is an advisory (an object in a vulnerability's `via`) at `high` or `critical`; it passes only while the list names its
//!   id and npm shows no fixed version inside the allowed range (`fixAvailable`); an unreadable `fixAvailable` is not measured.
//!
//! It is not `parse_npm`: that one judges a whole repository with the paths of each finding, this one answers per app folder with the
//! script's ids (the GHSA id found in the advisory url, else `npm-<source>`), one finding per id.

use super::allow::{self, Exception};
use super::parse::{Fix, fix_of};
use super::{Real, Runner};
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;

/// The advisories that count.
const LEVELS: [&str; 2] = ["high", "critical"];
/// The severities npm defines; an advisory of any other severity cannot be ranked, so the report is not measured.
const SEVERITIES: [&str; 5] = ["info", "low", "moderate", "high", "critical"];

/// Arguments of `audit npm`.
#[derive(Args)]
pub struct NpmArgs {
    /// Judge a saved `npm audit --json` report (`-` reads standard input) instead of running npm here.
    #[arg(long)]
    pub report: Option<String>,
}

/// One advisory of a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advisory {
    /// The GHSA id, else `npm-<source>`.
    pub id: String,
    /// The vulnerable package.
    pub name: String,
    /// `high` or `critical`.
    pub severity: String,
    /// Its title.
    pub title: String,
    /// Its url.
    pub url: String,
    /// Whether npm shows a fixed version inside the allowed range.
    pub fix: Fix,
}

/// What a report said: its parsed document, or why npm did not look.
pub enum Measured {
    /// The report was readable and complete.
    Report(Value),
    /// Why it was not measured.
    NotMeasured(String),
}

/// The verdict of a report against the list on one day.
#[derive(Debug, Default)]
pub struct Judged {
    /// Advisories the list does not allow.
    pub blocked: Vec<Advisory>,
    /// Advisories an entry allows (no fix in range).
    pub allowed: Vec<Advisory>,
    /// Entries whose condition has come: a fixed version exists in range for an advisory they allow (they have no date, decision 526).
    pub ended: Vec<(Exception, String)>,
    /// Allowed advisories whose `fixAvailable` the report does not say: not measured, never a pass (ER-33).
    pub unread: Vec<Advisory>,
    /// Entries that matched nothing in this app (another app may still use them: a warning here, the nightly judges it).
    pub unused: Vec<Exception>,
}

/// How JavaScript's template string would write a JSON value (`undefined` for a missing one).
fn js_text(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn ghsa_in(url: &str) -> Option<&str> {
    let b = url.as_bytes();
    let part = |at: usize, n: usize| {
        b.get(at..at + n)
            .is_some_and(|p| p.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
    };
    (0..b.len()).find_map(|i| {
        let ok = url.get(i..i + 5) == Some("GHSA-")
            && part(i + 5, 4)
            && b.get(i + 9) == Some(&b'-')
            && part(i + 10, 4)
            && b.get(i + 14) == Some(&b'-')
            && part(i + 15, 4);
        ok.then(|| &url[i..i + 19])
    })
}

/// The high and critical advisories of a report, one per id, sorted by id.
pub fn advisories(report: &Value) -> Vec<Advisory> {
    let mut out: Vec<Advisory> = Vec::new();
    let vulns = report.get("vulnerabilities").and_then(Value::as_object);
    for entry in vulns.into_iter().flat_map(|m| m.values()) {
        for via in entry.get("via").and_then(Value::as_array).into_iter().flatten() {
            let Some(sev) = via.get("severity").and_then(Value::as_str).filter(|s| LEVELS.contains(s)) else {
                continue;
            };
            let url = via.get("url").and_then(Value::as_str).unwrap_or_default();
            let id = ghsa_in(url).map_or_else(|| format!("npm-{}", js_text(via.get("source"))), str::to_string);
            let a = Advisory {
                id,
                name: js_text(via.get("name")),
                severity: sev.to_string(),
                title: via.get("title").map_or(String::new(), |t| js_text(Some(t))),
                url: url.to_string(),
                fix: fix_of(entry),
            };
            match out.iter_mut().find(|o| o.id == a.id) {
                Some(slot) => *slot = a,
                None => out.push(a),
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// What `npm audit --json` said, from its text. Not JSON, an `error` object, no `vulnerabilities` object, no dependencies at all and an
/// advisory of an unknown severity are all "did not look", never a pass (ER-33).
pub fn measure(text: &str) -> Measured {
    let report = match serde_json::from_str::<Value>(text) {
        Ok(report) => report,
        Err(e) => {
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            return Measured::NotMeasured(format!(
                "npm audit printed no JSON ({}): {e}",
                lines[lines.len().saturating_sub(2)..].join(" | ")
            ));
        }
    };
    if let Some(e) = report.get("error").filter(|e| truthy(e)) {
        // A request that got no answer has an empty summary; what happened then stands in `message`.
        let why = [e.get("summary"), e.get("code"), report.get("message")]
            .into_iter()
            .flatten()
            .find(|v| !v.is_null() && v.as_str() != Some(""))
            .map_or("an error".to_string(), |v| js_text(Some(v)));
        return Measured::NotMeasured(format!("npm audit answered with {why}"));
    }
    let Some(vulns) = report.get("vulnerabilities").and_then(Value::as_object) else {
        return Measured::NotMeasured("npm audit's answer has no `vulnerabilities` object".into());
    };
    if report.pointer("/metadata/dependencies/total").and_then(Value::as_u64) == Some(0) {
        return Measured::NotMeasured("npm audit saw no dependencies (metadata.dependencies.total is 0)".into());
    }
    for entry in vulns.values() {
        for via in entry.get("via").and_then(Value::as_array).into_iter().flatten() {
            if !(via.is_object() || via.is_array()) {
                continue;
            }
            let sev = via.get("severity");
            if sev.and_then(Value::as_str).is_some_and(|s| SEVERITIES.contains(&s)) {
                continue;
            }
            let shown = sev.map_or("undefined".to_string(), Value::to_string);
            let name = via
                .get("name")
                .filter(|n| !n.is_null())
                .map_or("an advisory".to_string(), |n| js_text(Some(n)));
            return Measured::NotMeasured(format!("npm audit named an unknown severity ({shown}) for {name}"));
        }
    }
    Measured::Report(report)
}

/// The verdict: findings not allowed, entries that ended, allowed findings whose fix is unreadable, entries that matched nothing.
pub fn judge(report: &Value, allow: &[Exception]) -> Judged {
    let found = advisories(report);
    let unused = allow.iter().filter(|e| !found.iter().any(|a| a.id == e.id)).cloned().collect();
    let (covered, blocked): (Vec<Advisory>, Vec<Advisory>) = found.into_iter().partition(|a| allow.iter().any(|e| e.id == a.id));
    let mut ended: Vec<(Exception, String)> = Vec::new();
    let (mut allowed, mut unread) = (Vec::new(), Vec::new());
    for a in covered {
        match a.fix {
            Fix::NotInRange => allowed.push(a),
            Fix::InRange => {
                if let Some(e) = allow.iter().find(|e| e.id == a.id)
                    && !ended.iter().any(|(x, _)| x == e)
                {
                    ended.push((
                        e.clone(),
                        format!("npm audit shows a fixed version of {} inside the allowed range", a.name),
                    ));
                }
            }
            Fix::Unknown => unread.push(a),
        }
    }
    Judged {
        blocked,
        allowed,
        ended,
        unread,
        unused,
    }
}

/// The lines a verdict prints, and whether it passes.
pub fn lines(v: &Judged, allow: &[Exception]) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    for a in &v.allowed {
        if let Some(e) = allow.iter().find(|x| x.id == a.id) {
            out.push(format!(
                "npm-audit: {} ({}, {}) allowed while no fix is available in range: {} (approved by {}, {})",
                a.id, a.name, a.severity, e.reason, e.approved_by, e.approved
            ));
        }
    }
    for e in &v.unused {
        out.push(format!(
            "::warning::npm-audit: {} is allowed but no longer found here; remove it from scripts/npm-audit-allow.json when no app reports it (the nightly `dev audit nightly` fails an entry no lockfile uses).",
            e.id
        ));
    }
    for (e, why) in &v.ended {
        out.push(format!(
            "::error::npm-audit: the exception for {} has ended: {why}. Next step: remove it from scripts/npm-audit-allow.json and update the dependency (it has no date: it ends by this condition).",
            e.id
        ));
    }
    for a in &v.unread {
        out.push(format!(
            "::error::npm-audit: NOT MEASURED: {} ({}) is allowed but npm audit does not say whether a fix exists (fixAvailable is missing or unreadable). Not a pass; next step: run `npm audit --omit=dev --json` and read it.",
            a.id, a.name
        ));
    }
    for a in &v.blocked {
        out.push(format!(
            "::error::npm-audit: {} {} in {}: {} {}. Next step: update the dependency, or ask the user to approve an exception in scripts/npm-audit-allow.json (ER-46).",
            a.id, a.severity, a.name, a.title, a.url
        ));
    }
    out.push(format!(
        "npm-audit: {} high or critical advisory(ies), {} allowed, {} not allowed, {} ended exception(s), {} not measured.",
        v.allowed.len() + v.blocked.len() + v.ended.len() + v.unread.len(),
        v.allowed.len(),
        v.blocked.len(),
        v.ended.len(),
        v.unread.len()
    ));
    (out, v.blocked.is_empty() && v.ended.is_empty() && v.unread.is_empty())
}

/// A run that ends with one `::error::` line and an exit code (the line goes to the log as the script printed it, ER-27).
fn ended(exit: Exit, line: String) -> Result<Report, CliError> {
    Ok(Report::new(json!({"exit": exit.code(), "error": line}), line).with_exit(exit))
}

fn not_measured(why: &str, cwd: &std::path::Path) -> Result<Report, CliError> {
    ended(
        Exit::NotMeasured,
        format!(
            "::error::npm-audit: NOT MEASURED: {why}. A missing measurement never counts as a pass. Next step: run `npm audit --omit=dev` in {} where npm and the network work, or pass a saved report.",
            cwd.display()
        ),
    )
}

/// `audit npm`, with the runner and the report's text given (`None`: run npm here).
pub fn run(
    runner: &dyn Runner,
    root: &std::path::Path,
    cwd: &std::path::Path,
    report: Option<&str>,
    stdin: &mut dyn Read,
) -> Result<Report, CliError> {
    let allow = match allow::load(root) {
        Ok(a) => a,
        Err(e) => {
            return ended(
                Exit::Usage,
                format!("::error::npm-audit: {e}. Next step: fix the entry (id, reason, approvedBy, approved; no dates)."),
            );
        }
    };
    let text = match report {
        Some(path) => {
            let read = if path == "-" {
                let mut s = String::new();
                stdin.read_to_string(&mut s).map(|_| s)
            } else {
                std::fs::read_to_string(path)
            };
            match read {
                Ok(t) => t,
                Err(e) => {
                    return ended(
                        Exit::NotMeasured,
                        format!(
                            "::error::npm-audit: the report {path} cannot be read: {e}. Not measured; next step: pass a saved `npm audit --json` report."
                        ),
                    );
                }
            }
        }
        None => {
            let argv: Vec<String> = ["npm", "audit", "--omit=dev", "--json"].iter().map(|s| (*s).to_string()).collect();
            let r = runner.run(cwd, &argv, &[]);
            if r.code.is_none() {
                return ended(
                    Exit::NotMeasured,
                    format!(
                        "::error::npm-audit: npm could not run: {}. Not measured; next step: install npm or fix PATH, then run `npm audit --omit=dev` in {}.",
                        r.stderr.trim(),
                        cwd.display()
                    ),
                );
            }
            r.stdout
        }
    };
    let parsed = match measure(&text) {
        Measured::Report(r) => r,
        Measured::NotMeasured(why) => return not_measured(&why, cwd),
    };
    let verdict = judge(&parsed, &allow);
    let (out, pass) = lines(&verdict, &allow);
    let data = json!({"blocked": verdict.blocked.len(), "allowed": verdict.allowed.len(), "ended": verdict.ended.len(), "unread": verdict.unread.len(), "unused": verdict.unused.len()});
    Ok(Report::new(data, out.join("\n")).with_exit(if pass {
        Exit::Ok
    } else if verdict.blocked.is_empty() && verdict.ended.is_empty() {
        Exit::NotMeasured
    } else {
        Exit::Failure
    }))
}

/// `audit npm` from the command line.
pub fn command(a: NpmArgs) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(None)?;
    let cwd: PathBuf = std::env::current_dir().map_err(|e| CliError::failure(format!("the current folder cannot be read: {e}")))?;
    run(&Real, &root, &cwd, a.report.as_deref(), &mut std::io::stdin())
}
