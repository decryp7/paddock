//! The audit tools' output as typed findings (parse, don't validate): `cargo deny --format json check advisories` and
//! `npm audit --json`. A run that did not look (no summary, an error object, unparseable text) is [`Measure::NotMeasured`],
//! never an empty list: an empty list is the answer "looked, found nothing" (ER-33).

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// One advisory that hits one dependency of one lockfile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The lockfile it was found in, with its tool: `cargo crates/Cargo.lock`, `npm package-lock.json`.
    pub source: String,
    /// The advisory: `RUSTSEC-...` or `GHSA-...` (a yanked crate: `yanked`).
    pub id: String,
    /// The vulnerable dependency.
    pub package: String,
    /// Its version (cargo) or the affected range (npm).
    pub version: String,
    /// How the workspace reaches it, root first: `app 0.1.0 > time 0.1.43`.
    pub path: String,
    /// The advisory's title.
    pub title: String,
    /// Whether a fixed version is available inside the allowed range (npm's `fixAvailable`): what ends an exception (user decision 526).
    pub fix: Fix,
    /// What `ignore` in the deny.toml beside the lockfile says about it (cargo only).
    pub entry: Entry,
}

/// What a deny.toml's `ignore` says about a finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// No entry names it.
    None,
    /// An entry accepts it, with this reason.
    Accepts(String),
    /// The finding is the entry itself: no package has the advisory it names (`unused-ignored-advisory = "deny"`).
    Unneeded,
}

/// What npm's `fixAvailable` says about a vulnerable package. An exception has no date; this is the condition that ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    /// A fixed version exists within the allowed range (`fixAvailable: true`, or an object that is not a semver-major bump).
    InRange,
    /// No fix, or only one that needs a major bump (`false`, or `isSemVerMajor: true`): the exception may stand.
    NotInRange,
    /// The report does not say (no `fixAvailable`, or a shape that is not read): not measured, never a pass (ER-33).
    Unknown,
}

/// Reads `fixAvailable` of one vulnerability entry of an `npm audit --json` report.
pub fn fix_of(entry: &Value) -> Fix {
    match entry.get("fixAvailable") {
        Some(Value::Bool(true)) => Fix::InRange,
        Some(Value::Bool(false)) => Fix::NotInRange,
        Some(o @ Value::Object(_)) => match o.get("isSemVerMajor").and_then(Value::as_bool) {
            Some(false) => Fix::InRange,
            Some(true) => Fix::NotInRange,
            None => Fix::Unknown,
        },
        _ => Fix::Unknown,
    }
}

impl Finding {
    /// What makes two findings the same advisory on the same dependency of the same lockfile, in this change and on main. For a cargo
    /// lockfile the version belongs to it: a change that moves to another vulnerable version has taken a new decision, so it is red at
    /// once (user decision 569; the lettre case). An npm finding carries an affected range, which is no version of the change's own.
    pub fn key(&self) -> (String, String, String, String) {
        let version = if self.source.starts_with("cargo ") {
            self.version.clone()
        } else {
            String::new()
        };
        (self.source.clone(), self.id.clone(), self.package.clone(), version)
    }
}

/// What one audit run answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Measure {
    /// The tool ran to its end: these are its findings (possibly none).
    Found(Vec<Finding>),
    /// The tool did not look; the reason is what to read before running it again.
    NotMeasured(Unmeasured),
}

/// Why an audit did not look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmeasured {
    /// The reason, as it is printed.
    pub why: String,
    /// Whether the cause is a server that was not reached or could not answer: then the same audit, run again, may work.
    pub not_reached: bool,
}

impl Unmeasured {
    /// A server that was not reached or could not answer.
    pub fn not_reached(why: impl Into<String>) -> Self {
        Unmeasured {
            why: why.into(),
            not_reached: true,
        }
    }
}

/// Every other cause, and one that is not known: nobody is told to run the audit again as it is.
impl<S: Into<String>> From<S> for Unmeasured {
    fn from(why: S) -> Self {
        Unmeasured {
            why: why.into(),
            not_reached: false,
        }
    }
}

impl std::fmt::Display for Unmeasured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// npm's severities, lowest first.
pub const NPM_LEVELS: [&str; 5] = ["info", "low", "moderate", "high", "critical"];

/// The rank of an npm severity, or `None` for one npm does not define (the report then cannot be judged: not measured).
fn rank(level: &str) -> Option<usize> {
    NPM_LEVELS.iter().position(|l| *l == level)
}

pub(super) fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(2)..].join(" | ")
}

fn krate(v: &Value) -> Option<(String, String)> {
    let k = v.get("Krate")?;
    Some((k.get("name")?.as_str()?.to_string(), k.get("version")?.as_str()?.to_string()))
}

/// The first parent chain of a diagnostic's graph, root first.
fn cargo_path(graph: &Value) -> String {
    let mut chain = Vec::new();
    let mut at = Some(graph);
    while let Some(node) = at {
        if let Some((n, v)) = krate(node) {
            chain.push(format!("{n} {v}"));
        }
        at = node.get("parents").and_then(Value::as_array).and_then(|p| p.first());
    }
    chain.reverse();
    chain.join(" > ")
}

/// The advisory and the reason of the `ignore` entry that a diagnostic points at: its first two labels (cargo-deny 0.20.2).
fn ignore_entry(fields: &Value) -> Option<(String, String)> {
    let span = |label: &str| fields.pointer(label).and_then(Value::as_str).map(str::to_string);
    let reason = span("/labels/1/span").unwrap_or_else(|| "no reason given".to_string());
    Some((span("/labels/0/span")?, reason))
}

/// `cargo deny --format json check advisories`: the JSON lines on stderr (stdout when a version prints them there). Only
/// diagnostics of severity `error` count, as in the blocking `cargo deny check` (a `warn` setting stays a warning), and those that an
/// `ignore` entry accepts ([`Entry::Accepts`]), which cargo-deny prints as notes.
pub fn parse_deny(source: &str, text: &str) -> Measure {
    let mut found: Vec<Finding> = Vec::new();
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    let mut notes: Vec<Finding> = Vec::new();
    let mut summary_errors: Option<u64> = None;
    let mut summary_notes: Option<u64> = None;
    let mut last_error_log = String::new();
    for line in text.lines().filter(|l| l.trim_start().starts_with('{')) {
        let v = match serde_json::from_str::<Value>(line) {
            Ok(v) => v,
            // A line that may be an advisory and cannot be read: the run is not measured (decision 268).
            Err(e) => {
                return Measure::NotMeasured(format!("cargo deny printed a JSON line that cannot be read: {} ({e})", line.trim()).into());
            }
        };
        let fields = v.get("fields");
        match v.get("type").and_then(Value::as_str) {
            Some("summary") => {
                summary_errors = fields.and_then(|f| f.pointer("/advisories/errors")).and_then(Value::as_u64);
                summary_notes = fields.and_then(|f| f.pointer("/advisories/notes")).and_then(Value::as_u64);
            }
            Some("log") if fields.and_then(|f| f.get("level")).and_then(Value::as_str) == Some("ERROR") => {
                last_error_log = fields
                    .and_then(|f| f.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
            }
            Some("diagnostic") => {
                let Some(f) = fields else { continue };
                let severity = f.get("severity").and_then(Value::as_str);
                let code = f.get("code").and_then(Value::as_str).unwrap_or_default();
                let advisory = f.get("advisory");
                let unneeded = code == "advisory-not-detected" && severity == Some("error");
                if code == "advisory-ignored" || unneeded {
                    let Some((id, reason)) = ignore_entry(f) else {
                        return Measure::NotMeasured(format!("cargo deny named no advisory for an `ignore` entry: {}", line.trim()).into());
                    };
                    if unneeded {
                        found.push(Finding {
                            source: source.to_string(),
                            id,
                            package: String::new(),
                            version: String::new(),
                            path: String::new(),
                            title: reason,
                            fix: Fix::Unknown,
                            entry: Entry::Unneeded,
                        });
                    } else {
                        entries.insert(id, reason);
                    }
                    continue;
                }
                let into = match severity {
                    Some("error") => &mut found,
                    Some("note") => &mut notes,
                    _ => continue,
                };
                if advisory.is_none() && code != "yanked" {
                    continue;
                }
                let graph = f.pointer("/graphs/0");
                let (package, version) = graph
                    .and_then(krate)
                    .or_else(|| {
                        let p = advisory?.get("package")?.as_str()?;
                        Some((p.to_string(), String::new()))
                    })
                    .unwrap_or_default();
                let finding = Finding {
                    source: source.to_string(),
                    id: advisory
                        .and_then(|a| a.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or(code)
                        .to_string(),
                    package,
                    version,
                    path: graph.map(cargo_path).unwrap_or_default(),
                    title: f.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
                    fix: Fix::Unknown,
                    entry: Entry::None,
                };
                if !into.contains(&finding) {
                    into.push(finding);
                }
            }
            _ => {}
        }
    }
    match summary_errors {
        None => {
            let why = if last_error_log.is_empty() {
                last_lines(text)
            } else {
                last_error_log
            };
            Measure::NotMeasured(format!("cargo deny printed no summary ({why})").into())
        }
        Some(n) if n > 0 && found.is_empty() => {
            Measure::NotMeasured(format!("cargo deny counted {n} advisory errors but printed no advisory diagnostic").into())
        }
        Some(_) => {
            // cargo-deny prints an advisory as a note only when an entry accepts it, and counts its notes even when it doesn't print them.
            if entries.is_empty() && summary_notes != Some(0) {
                let counted = summary_notes.map_or("an unknown number of".to_string(), |n| n.to_string());
                return Measure::NotMeasured(
                    format!("cargo deny counted {counted} notes but named no `ignore` entry they belong to").into(),
                );
            }
            if let Some(id) = entries.keys().find(|id| !notes.iter().any(|f| f.id == **id)) {
                return Measure::NotMeasured(format!("cargo deny accepted {id} but did not print what it hits").into());
            }
            for f in notes {
                let Some(reason) = entries.get(&f.id) else {
                    return Measure::NotMeasured(
                        format!("cargo deny printed {} as a note but named no `ignore` entry for it", f.id).into(),
                    );
                };
                found.push(Finding {
                    entry: Entry::Accepts(reason.clone()),
                    ..f
                });
            }
            Measure::Found(found)
        }
    }
}

/// The advisory id of an npm `via` url (`https://github.com/advisories/GHSA-xxxx`).
fn npm_id(via: &Value) -> String {
    let url = via.get("url").and_then(Value::as_str).unwrap_or_default();
    match url.rsplit('/').next() {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => format!("npm-{}", via.get("source").map(Value::to_string).unwrap_or_default()),
    }
}

/// The shortest chain from a direct dependency down to `package`, root first, along the report's `effects` edges.
fn npm_path(vulns: &BTreeMap<&str, &Value>, package: &str) -> String {
    let mut prev: BTreeMap<&str, &str> = BTreeMap::new();
    let mut seen: BTreeSet<&str> = BTreeSet::from([package]);
    let mut queue: VecDeque<&str> = VecDeque::from([package]);
    let mut root = package;
    while let Some(at) = queue.pop_front() {
        let entry = vulns.get(at);
        if entry.and_then(|e| e.get("isDirect")).and_then(Value::as_bool) == Some(true) {
            root = at;
            break;
        }
        for next in entry
            .and_then(|e| e.get("effects"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if seen.insert(next) {
                prev.insert(next, at);
                queue.push_back(next);
            }
        }
    }
    let mut chain = vec![root];
    let mut at = root;
    while let Some(p) = prev.get(at) {
        chain.push(p);
        at = p;
    }
    chain.join(" > ")
}

/// Whether an error answer of `npm audit --json` is about the registry, read from its fields and never from its words (npm 11, tried on
/// 28 December 2026): an answer of the server has its `statusCode`, a request that got none has a `message` and an `error` without a `code` or
/// text, and an error of npm's own (no lockfile: `ENOLOCK`) has a `code`. npm gives the second shape for an unknown host, a wrong protocol and a page
/// of HTML too: such a mistake costs a landing one rerun, then it is red.
fn npm_was_not_reached(answer: &Value) -> bool {
    if let Some(status) = answer.get("statusCode") {
        return status.as_u64().is_some_and(|s| s >= 500);
    }
    let error = answer.get("error");
    let has = |field: &str| {
        error
            .and_then(|e| e.get(field))
            .is_some_and(|v| v.as_str().is_none_or(|s| !s.is_empty()))
    };
    answer.get("message").is_some_and(Value::is_string) && !has("code") && !has("summary") && !has("detail")
}

/// `npm audit --json` (npm 7 and later), the advisories at `level` or above.
pub fn parse_npm(source: &str, text: &str, level: &str) -> Measure {
    let v = match serde_json::from_str::<Value>(text) {
        Ok(v) => v,
        Err(e) => return Measure::NotMeasured(format!("npm audit printed no JSON ({}): {e}", last_lines(text)).into()),
    };
    if let Some(e) = v.get("error") {
        let named = [e.get("summary"), e.get("code"), v.get("message")];
        let why = named.into_iter().flatten().filter_map(Value::as_str).find(|w| !w.is_empty());
        let why = format!("npm audit answered with {}", why.unwrap_or("an error"));
        return Measure::NotMeasured(if npm_was_not_reached(&v) {
            Unmeasured::not_reached(why)
        } else {
            why.into()
        });
    }
    let Some(vulns) = v.get("vulnerabilities").and_then(Value::as_object) else {
        return Measure::NotMeasured("npm audit's answer has no `vulnerabilities` object".into());
    };
    if v.pointer("/metadata/dependencies/total").and_then(Value::as_u64) == Some(0) {
        return Measure::NotMeasured("npm audit saw no dependencies (metadata.dependencies.total is 0)".into());
    }
    let by_name: BTreeMap<&str, &Value> = vulns.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let Some(min) = rank(level) else {
        return Measure::NotMeasured(format!("{level} is not an npm severity level").into());
    };
    let mut found: Vec<Finding> = Vec::new();
    for entry in vulns.values() {
        for via in entry
            .get("via")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|x| x.is_object())
        {
            let sev = via.get("severity");
            let Some(rank) = sev.and_then(Value::as_str).and_then(rank) else {
                let name = via.get("name").and_then(Value::as_str).unwrap_or("an advisory");
                return Measure::NotMeasured(
                    format!(
                        "npm audit named an unknown severity ({}) for {name}",
                        sev.map_or("none".to_string(), Value::to_string)
                    )
                    .into(),
                );
            };
            if rank < min {
                continue;
            }
            let package = via.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let finding = Finding {
                source: source.to_string(),
                id: npm_id(via),
                path: npm_path(&by_name, &package),
                version: via.get("range").and_then(Value::as_str).unwrap_or_default().to_string(),
                title: via.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
                fix: fix_of(entry),
                entry: Entry::None,
                package,
            };
            if !found.contains(&finding) {
                found.push(finding);
            }
        }
    }
    found.sort_by(|a, b| (&a.id, &a.package).cmp(&(&b.id, &b.package)));
    Measure::Found(found)
}
