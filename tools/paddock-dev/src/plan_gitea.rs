//! What the planner reads of a `.gitea/` workflow: `workflow_jobs`, the split of a workflow file into its header and jobs (the rerun
//! of failed jobs reads it), `CI_JOBS`, the table the job model is held to, and the files-mode refusal of a committed workflow, action
//! or script (its reach is read from a commit range). The rules that once sent a changed workflow to the projects it reaches are
//! deleted with the rule tables (user decision 178, 2026-11-30: one planner); the model's CI adapter does that now.
//!
//! A line-based reading of the workflow files, no YAML library: whatever the split cannot prove (anchors, odd indentation, an unknown
//! job, a file that is not a workflow) answers `None`, and the caller plans everything.

use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

fn re(pattern: &str) -> Regex {
    // The patterns are literals of this file, checked by the tests below.
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

/// What each job of ci.yml runs for: the plan project(s) that make the job run (`apps` = every app leg).
pub const CI_JOBS: &[(&str, &[&str])] = &[
    ("plan", &["everything"]),
    ("dev-tool-prebuild", &["paddock-dev"]),
    ("paddock-dev", &["paddock-dev"]),
    ("ui", &["ui", "eslint", "icons"]),
    ("e2e", &["ui"]),
    ("e2e-webkit", &["ui"]),
    ("conformance", &["conformance"]),
    ("tools", &["tools"]),
    ("crates", &["crates"]),
    ("crate", &["crates"]),
    ("test-cache-shadow", &["crates"]),
    ("app", &["apps"]),
    // The installers of the apps that declare them (rule 54, decision 784 (e)); which apps are due is the plan's `bundle_legs`.
    ("bundle", &["apps"]),
    ("gitleaks", &["conformance"]),
    // The short checks in one job (C99, audit, heavy tool). The job itself runs on every change (the audit step); its C99 step runs for `c99` and its heavy tool steps for `tools`, so an edit of it marks those two (and
    // conformance, as every plan does).
    ("quick", &["conformance", "c99", "tools"]),
];

/// The header (everything up to `jobs:`) and the text of each job, in file order.
#[derive(Debug, PartialEq)]
pub struct Workflow {
    /// Everything before and including `jobs:`.
    pub header: String,
    /// `(name, text)` per job.
    pub jobs: Vec<(String, String)>,
}

static YAML_REUSE: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)(^|[\s:\[{,-])[&*][A-Za-z0-9_-]+|<<:"));
static JOBS_KEY: LazyLock<Regex> = LazyLock::new(|| re(r"^jobs:\s*$"));
static JOB_KEY: LazyLock<Regex> = LazyLock::new(|| re(r"^ {2}([A-Za-z0-9_-]+):\s*(#.*)?$"));

fn trim_end(s: &str) -> String {
    s.trim_end().to_string()
}

/// Splits a workflow file into its header and jobs, or `None` when that shape is not found, when a two-space line is
/// neither a job key nor a comment, or when the file uses anchors or aliases (so a job may depend on text outside it).
pub fn workflow_jobs(text: &str) -> Option<Workflow> {
    if YAML_REUSE.is_match(text) {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let at = lines.iter().position(|l| JOBS_KEY.is_match(l))?;
    let mut jobs: Vec<(String, Vec<&str>)> = Vec::new();
    let mut cur: Option<usize> = None;
    for l in &lines[at + 1..] {
        if let Some(m) = JOB_KEY.captures(l) {
            let name = m[1].to_string();
            let i = match jobs.iter().position(|(k, _)| *k == name) {
                Some(i) => {
                    jobs[i].1.clear(); // a Map.set of an existing key keeps its place and replaces the lines
                    i
                }
                None => {
                    jobs.push((name, Vec::new()));
                    jobs.len() - 1
                }
            };
            cur = Some(i);
            continue;
        }
        let two_space_other = l.starts_with("  ") && l.chars().nth(2).is_some_and(|c| !c.is_whitespace()) && !l.starts_with("  #");
        if two_space_other {
            return None; // a flow mapping, a quoted key...: not the shape we know
        }
        if l.chars().next().is_some_and(|c| !c.is_whitespace()) && !l.starts_with('#') {
            return None; // another top-level key after jobs
        }
        if l.starts_with('\t') {
            return None;
        }
        if let Some(i) = cur {
            jobs[i].1.push(l);
        } else if !l.trim().is_empty() && !l.trim().starts_with('#') {
            return None;
        }
    }
    if jobs.is_empty() {
        return None;
    }
    Some(Workflow {
        header: trim_end(&lines[..=at].join("\n")),
        jobs: jobs.into_iter().map(|(k, v)| (k, trim_end(&v.join("\n")))).collect(),
    })
}

static GITEA_FILE: LazyLock<Regex> = LazyLock::new(|| re(r"^\.gitea/(workflows|actions)/.+"));
/// The scripts a workflow runs and the helpers they import: `conformance/ci`, `conformance/release` and `conformance/src/util`.
static TRACED_SCRIPT: LazyLock<Regex> = LazyLock::new(|| re(r"^conformance/((ci|release)|src/util)/.+"));

/// Whether `f` is a `.gitea` file or traced script that files mode (HEAD against the working tree) cannot read: it is committed and
/// not dirty (`dirty` holds the paths under `.gitea` and `conformance` that differ from HEAD, [`crate::plan_repo::dirty_paths`]), so
/// both sides are the same text. Files mode refuses it ([`crate::plan::planned_on_graph`]); a commit range can read it.
pub fn committed_unreadable(f: &str, dirty: &BTreeSet<String>) -> bool {
    needs_a_commit_range(f) && !dirty.contains(f)
}

/// Whether the reach of `f` is read from its text (a `.gitea` workflow or action, or a script a workflow runs): files mode can read it
/// only when it is dirty, a commit range always.
pub fn needs_a_commit_range(f: &str) -> bool {
    TRACED_SCRIPT.is_match(f) || GITEA_FILE.is_match(f)
}
