//! C07: the release is consistent before a tag exists and checked once more at the tag. Static: the version agrees in Cargo.toml,
//! package.json, tauri.conf.json and the CHANGELOG head; the release job `needs` every gate. Preflight (`--preflight vX.Y.Z`): the tag
//! commit is not `[skip ci]`, no `fix/*` or `release/*` branch has commits missing from the tag. Catches B10, B11, B12. The CI result of
//! the tagged commit is not read here: the tag workflow asks `./dev ci verdict` (the one reader of the runs).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C07-release-preflight.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c07-*.json` and `tests/it/check_c07.rs` holds this check to them. A `git` call of the
//! preflight that fails is a not-measured error (ER-33) where the JavaScript check threw.

use super::baseline;
use super::finding::Finding;
use super::jsre::rx;
use super::outcome::Outcome;
use super::record::Precondition;
use super::util::version::version_sources;
use super::util::workflows::Job;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode, Needs};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

const RULE: u32 = 25;

static RELEASE_ID: LazyLock<Regex> = LazyLock::new(|| rx("(?i)release|publish"));
static PUBLISHES: LazyLock<Regex> = LazyLock::new(|| rx(r"publish\.mjs|publish-release"));
static TAG: LazyLock<Regex> = LazyLock::new(|| rx(r"^v\d+\.\d+\.\d+(-[\w.]+)?$"));
static SKIP_CI: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\[skip ci\]|\[ci skip\]|\[no ci\]|\[skip actions\]"));

/// Jobs that publish: by id, or because they run the shared publish script.
fn release_jobs(jobs: &[Job]) -> Vec<&Job> {
    jobs.iter()
        .filter(|j| RELEASE_ID.is_match(&j.id) || PUBLISHES.is_match(&j.text))
        .collect()
}

fn transitive_needs<'a>(jobs: &'a [Job], id: &str, seen: &mut HashSet<&'a str>) {
    let Some(job) = jobs.iter().find(|j| j.id == id) else { return };
    for n in &job.needs {
        if seen.insert(n.as_str()) {
            transitive_needs(jobs, n, seen);
        }
    }
}

fn needs_of<'a>(jobs: &'a [Job], id: &str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    transitive_needs(jobs, id, &mut seen);
    seen
}

fn static_findings(ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    let sources = version_sources(ctx);
    if sources.is_empty() {
        out.push(Finding::error(
            "C07",
            RULE,
            ctx.config().str("tauriDir"),
            1,
            "no version found in tauri.conf.json, package.json, Cargo.toml or CHANGELOG.md",
            "Write the version in the places the release reads.",
        ));
    }
    let mut versions: Vec<&str> = Vec::new();
    for s in &sources {
        if !versions.contains(&s.version.as_str()) {
            versions.push(&s.version);
        }
    }
    if versions.len() > 1 {
        out.push(Finding::error(
            "C07",
            RULE,
            &sources[0].file,
            1,
            format!(
                "the version differs: {}",
                sources
                    .iter()
                    .map(|s| format!("{}={}", s.file, s.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "Bump every place together (one release commit).",
        ));
    }
    let non_gates = ctx.config().strings("nonGates");
    for w in ctx.workflows().iter() {
        for rel in release_jobs(&w.jobs) {
            let have = needs_of(&w.jobs, &rel.id);
            let missing: Vec<&str> = w
                .jobs
                .iter()
                .filter(|j| j.id != rel.id && !non_gates.contains(&j.id) && !needs_of(&w.jobs, &j.id).contains(rel.id.as_str()))
                .filter(|j| !have.contains(j.id.as_str()))
                .map(|j| j.id.as_str())
                .collect();
            if !missing.is_empty() {
                // Warning, not error: C07 was never gated (docs/gates.toml [[not_gated]], review 2026-12-20) and nine release jobs of the monorepo
                // workflows still miss a gate it names; the workflows are a change of their own (ER-41: a check starts report-only).
                out.push(Finding::warn(
                    "C07",
                    RULE,
                    &w.file,
                    rel.line,
                    format!("release job \"{}\" does not need: {}", rel.id, missing.join(", ")),
                    format!(
                        "Add them to `needs:` of {} so a tag cannot publish past a red or skipped gate.",
                        rel.id
                    ),
                ));
            }
        }
    }
    out
}

/// The preflight of `tag`: findings only. A `git` call that fails after the tag is known is a not-measured error.
fn preflight(ctx: &Ctx, tag: &str) -> Vec<Finding> {
    let root = ctx.root();
    let at = format!("tag {tag}");
    let err = |msg: String, fix: String| Finding::error("C07", RULE, &at, 1, msg, fix);
    if !TAG.is_match(tag) {
        return vec![err(format!("{tag} is not a vX.Y.Z tag"), "Use a semver tag.".into())];
    }
    let Ok(sha) = baseline::git(root, &["rev-parse", &format!("{tag}^{{commit}}")]) else {
        return vec![err(
            format!("tag {tag} does not exist in this checkout"),
            "Create the tag on the release commit first (locally), then run the preflight.".into(),
        )];
    };
    let sha = sha.trim().to_string();
    let unmeasured = |what: &str, why: &(String, String)| {
        Finding::error(
            "C07",
            RULE,
            &at,
            1,
            format!("not measured: {what}: {} ({})", why.0, why.1.trim()),
            "Run the preflight in a full checkout with the branches fetched.",
        )
        .unwaivable()
        .with_outcome(Outcome::NotMeasured)
    };
    let mut out = Vec::new();
    match baseline::git(root, &["log", "-1", "--format=%B", &sha]) {
        Ok(subject) => {
            if SKIP_CI.is_match(&subject) {
                out.push(err(
                    format!("the tagged commit {} is [skip ci]: no run exists for it", &sha[..sha.len().min(10)]),
                    "Tag a commit CI has built, never a [skip ci] commit.".into(),
                ));
            }
        }
        Err(why) => return vec![unmeasured("the tagged commit's message cannot be read", &why)],
    }
    let version = &tag[1..];
    for s in version_sources(ctx) {
        if s.version != version {
            out.push(Finding::error(
                "C07",
                RULE,
                &s.file,
                1,
                format!("{} says {}, the tag says {version}", s.file, s.version),
                "Bump the file in the release commit and retag.",
            ));
        }
    }
    // A first release has no earlier tag.
    let prev = baseline::git(root, &["describe", "--tags", "--abbrev=0", &format!("{sha}^")])
        .map(|p| p.trim().to_string())
        .unwrap_or_default();
    let listed = match baseline::git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/fix",
            "refs/heads/release",
            "refs/remotes/origin/fix",
            "refs/remotes/origin/release",
        ],
    ) {
        Ok(l) => l,
        Err(why) => {
            out.push(unmeasured("the fix and release branches cannot be listed", &why));
            return out;
        }
    };
    for b in listed.split('\n').filter(|l| !l.is_empty()) {
        let range = if prev.is_empty() { b.to_string() } else { format!("{prev}..{b}") };
        match baseline::git(root, &["rev-list", "--no-merges", &range, &format!("^{sha}")]) {
            Ok(text) => {
                let missing: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
                if !missing.is_empty() {
                    out.push(err(
                        format!(
                            "{b} has {} commit(s) the tag does not contain ({})",
                            missing.len(),
                            missing.iter().take(3).map(|c| &c[..c.len().min(8)]).collect::<Vec<_>>().join(", ")
                        ),
                        format!("Merge {b} before tagging, or list it in docs/release-waivers.md with a reason."),
                    ));
                }
            }
            Err(why) => out.push(unmeasured(&format!("the commits of {b} cannot be listed"), &why)),
        }
    }
    out
}

/// The check.
pub struct C07;

impl Check for C07 {
    fn id(&self) -> &'static str {
        "C07"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Release consistency and tag preflight"
    }

    fn mode(&self) -> Mode {
        // C07 was never gated (docs/gates.toml [[not_gated]], review 2026-12-20): nine release jobs of the monorepo workflows do not need every gate it names; fixing the workflows is its own change.
        Mode::ReportOnly
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Rust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("app/src-tauri/tauri.conf.json", "{\"version\": \"1.2.3\"}\n"),
                ("app/package.json", "{\"version\": \"1.2.4\"}\n"),
                (
                    ".gitea/workflows/ci.yml",
                    "jobs:\n  gates:\n    runs-on: x\n  release:\n    runs-on: x\n    needs: []\n",
                ),
            ],
            expect: vec![(".gitea/workflows/ci.yml", 4), ("app/src-tauri/tauri.conf.json", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = static_findings(ctx);
        if let Some(tag) = ctx.config().run_input("preflight") {
            findings.extend(preflight(ctx, tag));
        }
        CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the version sources and workflows were read".into(),
            },
        }
    }
}
