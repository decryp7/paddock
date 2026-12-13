//! C113: a job that gates on time never shares a runner with a heavy job (ER-12, rule 5, ER-9; debrief.yml 8007 measured the macOS
//! start-up benchmark at 1.8x its budgets beside the LTO bundle job). Timing jobs run real-app start-up budgets, benchmarks and the
//! sidecar start checks; heavy jobs are the bundle, installer, gates and Rust test builds. One workflow file at a time: jobs of
//! different files are not compared. In one file every timing job must be ordered with every heavy job that can run on a runner class
//! it also uses: the timing job `needs:` the heavy one (through any chain), or the heavy one needs it.
//!
//! The declaration is a comment inside the job (it works on a `uses:` job too, which has no `env:`):
//! `# paddock-timing-job: <classes> — <why>` (classes: `any`, or a list of linux, windows, macos), `# paddock-timing-overlap: <reason>`
//! (the overlap is accepted for now) and `# paddock-heavy-job` (marks a heavy job whose id is not one of the heavy names). A job that
//! calls a reusable workflow has no `runs-on`: its classes are all three. Two jobs that cannot run in the same run (one only for a
//! tag, one only off a tag) are not paired.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C113-timing-jobs.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c113-*.json` and `tests/it/check_c113.rs` holds this check to them. It reads the job
//! blocks of the line-based workflow reader ([`Ctx::workflows`]), which records a workflow file it cannot read as not measured.

use super::finding::Finding;
use super::jsre::{DOT, rx};
use super::record::Precondition;
use super::util::workflows::Job;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const CLASSES: [&str; 3] = ["linux", "windows", "macos"];

static HEAVY_ID: LazyLock<Regex> =
    LazyLock::new(|| rx(r"^(?:bundle|installers?(?:-.+)?|gates|build(?:-.+)?|rust-lint|rust-test(?:-.+)?|ci)$"));
static TIMING: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"(?m)^\s*#\s*paddock-timing-job:\s*([a-z, ]+?)\s*[—–-]+\s*(\S{DOT}{{2,}})$"
    ))
});
static TIMING_DECL: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*#\s*paddock-timing-job:"));
static OVERLAP: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?m)^\s*#\s*paddock-timing-overlap:\s*(\S{DOT}{{2,}})$")));
static HEAVY_MARK: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*#\s*paddock-heavy-job\b"));
static RUNS_ON: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?m)^\s{{4}}runs-on:\s*({DOT}+?)\s*$")));
static MATRIX_OS: LazyLock<Regex> = LazyLock::new(|| rx(r"matrix\.os"));
static OS_LIST: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s+os:\s*\[([^\]]*)\]"));
static IF_LINE: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"(?m)^\s{{4}}if:\s*({DOT}+?)\s*$")));
static TAG: LazyLock<Regex> = LazyLock::new(|| rx(r"startsWith\(\s*github\.ref\s*,\s*'refs/tags/"));
static NOT_TAG: LazyLock<Regex> = LazyLock::new(|| rx(r"!\s*startsWith\(\s*github\.ref\s*,\s*'refs/tags/"));
static BLANK_OR_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\s*(#{DOT}*)?$")));
static CLASS_SPLIT: LazyLock<Regex> = LazyLock::new(|| rx(r"[,\s]+"));

fn class_of(runner: &str) -> Option<&'static str> {
    let r = runner.to_lowercase();
    if r.contains("mac") {
        Some("macos")
    } else if r.contains("win") {
        Some("windows")
    } else if r.contains("ubuntu") || r.contains("linux") {
        Some("linux")
    } else {
        None
    }
}

/// The body of a job without the comment and blank lines that trail it (they belong to the next job's header).
fn body(text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    while lines.last().is_some_and(|l| BLANK_OR_COMMENT.is_match(l)) {
        lines.pop();
    }
    lines.join("\n")
}

fn all_classes() -> Vec<&'static str> {
    CLASSES.to_vec()
}

fn push_unique(set: &mut Vec<&'static str>, c: &'static str) {
    if !set.contains(&c) {
        set.push(c);
    }
}

/// The runner classes a job uses (in the order of first mention, as a JavaScript `Set` keeps them): from `runs-on`, expanded through a
/// `matrix.os` list; a reusable-workflow call uses all.
fn runner_classes(text: &str) -> Vec<&'static str> {
    let Some(on) = RUNS_ON.captures(text).map(|c| c[1].to_string()) else {
        return all_classes();
    };
    let mut set = Vec::new();
    if MATRIX_OS.is_match(&on) {
        let Some(list) = OS_LIST.captures(text).map(|c| c[1].to_string()) else {
            return all_classes();
        };
        for s in list.split(',') {
            if let Some(c) = class_of(s) {
                push_unique(&mut set, c);
            }
        }
    } else if let Some(c) = class_of(&on) {
        push_unique(&mut set, c);
    }
    set
}

fn if_of(text: &str) -> String {
    IF_LINE.captures(text).map(|c| c[1].to_string()).unwrap_or_default()
}

/// `tag` when the job runs only on a tag, `branch` when only off one, empty when either.
fn side(if_text: &str) -> &'static str {
    if !TAG.is_match(if_text) || if_text.contains("||") {
        return "";
    }
    if NOT_TAG.is_match(if_text) { "branch" } else { "tag" }
}

/// One timing job and a heavy job it is not ordered with.
struct Pair {
    line: usize,
    job: String,
    heavy: String,
    classes: Vec<&'static str>,
}

/// The jobs by id in the order they were first seen; a later job with the same id replaces the earlier one in place (a JavaScript `Map`).
fn by_id(jobs: &[Job]) -> Vec<Job> {
    let mut order: Vec<Job> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for j in jobs {
        let job = Job {
            text: body(&j.text),
            ..j.clone()
        };
        match at.get(j.id.as_str()) {
            Some(&i) => order[i] = job,
            None => {
                at.insert(j.id.as_str(), order.len());
                order.push(job);
            }
        }
    }
    order
}

fn ancestors<'a>(jobs: &'a [Job], id: &'a str, seen: &mut HashSet<&'a str>) {
    let Some(j) = jobs.iter().find(|j| j.id == id) else { return };
    for n in &j.needs {
        if seen.insert(n.as_str()) {
            ancestors(jobs, n, seen);
        }
    }
}

/// The unordered timing/heavy pairs of one workflow file.
fn unordered_pairs(jobs: &[Job]) -> Vec<Pair> {
    let jobs = by_id(jobs);
    let mut out = Vec::new();
    for t in &jobs {
        let Some(decl) = TIMING.captures(&t.text) else { continue };
        if OVERLAP.is_match(&t.text) {
            continue;
        }
        let classes = decl[1].trim();
        let want: Vec<&str> = if classes == "any" {
            CLASSES.to_vec()
        } else {
            CLASS_SPLIT.split(classes).filter(|c| CLASSES.contains(c)).collect()
        };
        let mine: Vec<&str> = runner_classes(&t.text).into_iter().filter(|c| want.contains(c)).collect();
        for h in &jobs {
            if h.id == t.id || !(HEAVY_ID.is_match(&h.id) || HEAVY_MARK.is_match(&h.text)) {
                continue;
            }
            let shared: Vec<&'static str> = runner_classes(&h.text).into_iter().filter(|c| mine.contains(c)).collect();
            if shared.is_empty() {
                continue;
            }
            let (mut of_t, mut of_h) = (HashSet::new(), HashSet::new());
            ancestors(&jobs, &t.id, &mut of_t);
            ancestors(&jobs, &h.id, &mut of_h);
            if of_t.contains(h.id.as_str()) || of_h.contains(t.id.as_str()) {
                continue;
            }
            let (a, b) = (side(&if_of(&t.text)), side(&if_of(&h.text)));
            if !a.is_empty() && !b.is_empty() && a != b {
                continue;
            }
            out.push(Pair {
                line: t.line,
                job: t.id.clone(),
                heavy: h.id.clone(),
                classes: shared,
            });
        }
    }
    out
}

/// The check.
pub struct C113;

impl Check for C113 {
    fn id(&self) -> &'static str {
        "C113"
    }

    fn rule(&self) -> u32 {
        12
    }

    fn title(&self) -> &'static str {
        "Timing jobs never overlap heavy jobs on a runner class"
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Both
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                ".gitea/workflows/w.yml",
                "jobs:\n  bundle:\n    runs-on: macos-latest\n  bench:\n    # paddock-timing-job: macos — start-up budget\n    runs-on: macos-latest\n  ordered:\n    # paddock-timing-job: macos — budget\n    needs: [bundle]\n    runs-on: macos-latest\n  accepted:\n    # paddock-timing-job: macos — budget\n    # paddock-timing-overlap: a platform limit\n    runs-on: macos-latest\n",
            )],
            expect: vec![(".gitea/workflows/w.yml", 4)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let workflows = ctx.workflows();
        let mut out = Vec::new();
        for w in workflows.iter() {
            for j in &w.jobs {
                let b = body(&j.text);
                if TIMING_DECL.is_match(&b) && !TIMING.is_match(&b) {
                    out.push(Finding::error(
                        "C113",
                        12,
                        &w.file,
                        j.line,
                        format!("job `{}`: the paddock-timing-job declaration needs classes and a reason", j.id),
                        "Write `# paddock-timing-job: macos — <why this job gates on time>` (classes: any, or linux, windows, macos).",
                    ));
                }
            }
            for p in unordered_pairs(&w.jobs) {
                out.push(Finding::error(
                    "C113",
                    12,
                    &w.file,
                    p.line,
                    format!(
                        "timing job `{}` is not ordered with heavy job `{}` (both run on {}): its budget would measure the other job's load",
                        p.job,
                        p.heavy,
                        p.classes.join(", ")
                    ),
                    format!(
                        "Add `{h}` to the needs of `{t}` (with `if: ${{{{ !cancelled() && ... }}}}` so a failed heavy job does not skip it), or the reverse. If a platform limit forbids it, say so with `# paddock-timing-overlap: <reason>` in the job.",
                        h = p.heavy,
                        t = p.job
                    ),
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: workflows.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workflow files read", workflows.len()),
            },
        }
    }
}
