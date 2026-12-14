//! C167 (ER-21 class "a test that needs the git history runs in a one-commit checkout": the ER-46 growth test of the npm audit allow list
//! (it was `scripts/npm-audit.test.mjs`; since the port to `dev audit npm` it is check C195) measures its allow list against the merge base
//! and fails as `not measured: no merge base` when the job checked out one commit; runs 8327 and 8807). A workflow job that runs those
//! tests, by `npm run test:scripts` in a step's `run`, or by `./dev ci
//! run <project> <phase>` whose phase in the project's `paddock.ci.json` runs them, needs (1) an `actions/checkout` step with
//! `fetch-depth: 0` and (2) the base ref variable in the job's `env` or the running step's `env`. Workflows are read through the shared
//! YAML tree (`paddock_ci_config::yaml`) and the contracts through their JSON (ER-42); comment lines of a `run` do not count. A workflow
//! that does not parse, or no workflow at all, is "check broken" (ER-33), never a pass. A workflow or contract that cannot be read is not
//! measured. Blocking since its first green run on the real tree, ci.yml run 9030 (ER-41).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C167-growth-test-history.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c167-*.json` and `tests/it/check_c167.rs` holds this check to them. The JavaScript host's
//! `yaml` package typed plain scalars (YAML 1.2 core: null, booleans, numbers); the shared tree keeps text, so [`typed`] types a scalar
//! from its text. Accepted gap: a quoted `'~'`, `'null'`, `'true'` or number reads as the plain one would (no workflow writes those for
//! `fetch-depth` or the base ref). The parse error's wording is the shared reader's, not the `yaml` package's.

use super::finding::Finding;
use super::jsre::{rx, trim};
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use paddock_ci_config::yaml::{Node, Value as Yaml};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// The variable that names the base the growth test measures against.
pub const BASE_REF_VAR: &str = concat!("PADDOCK_", "BASE_REF");

static FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"^\.gitea/workflows/[^/]+\.ya?ml$"));
static GROWTH_TESTS: LazyLock<Regex> = LazyLock::new(|| rx(r"\bnpm run test:scripts\b"));
static DEV_CI_RUN: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|[\s;&|])\./dev ci run (\S+) (\S+)"));
static CHECKOUT: LazyLock<Regex> = LazyLock::new(|| rx(r"^actions/checkout(@|$)"));
static INT: LazyLock<Regex> = LazyLock::new(|| rx(r"^[-+]?[0-9]+$"));
static FLOAT: LazyLock<Regex> = LazyLock::new(|| rx(r"^[-+]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)(?:[eE][-+]?[0-9]+)?$"));

const RULE: u32 = 21;

fn fix() -> String {
    format!(
        "Give the job `{BASE_REF_VAR}: ${{{{ inputs.base || 'origin/main' }}}}` in its `env` and `fetch-depth: 0` on its actions/checkout step, as ci.yml's ui job does (138f8b879). Re-run: node conformance/bin/paddock-conformance.mjs --app paddock --root . --only C167"
    )
}

/// A YAML scalar typed as the `yaml` package types a plain one (YAML 1.2 core schema).
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// `~`, `null`, nothing.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer or a float (`.inf` and `.nan` included).
    Number(f64),
    /// Anything else, and every mapping or sequence (as text: empty).
    Text(String),
}

/// The typed value of a node (a mapping or sequence is [`Typed::Text`] of nothing: neither a number nor a usable string here).
pub fn typed(node: &Node) -> Typed {
    let Some(t) = node.text() else { return Typed::Text(String::new()) };
    if let Yaml::Scalar { block: true, .. } = node.value {
        return Typed::Text(t.to_string());
    }
    match t {
        "~" | "null" | "Null" | "NULL" | "" => Typed::Null,
        "true" | "True" | "TRUE" => Typed::Bool(true),
        "false" | "False" | "FALSE" => Typed::Bool(false),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => Typed::Number(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => Typed::Number(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => Typed::Number(f64::NAN),
        _ => {
            if let Some(h) = t.strip_prefix("0x") {
                return i64::from_str_radix(h, 16).map_or(Typed::Text(t.into()), |n| Typed::Number(n as f64));
            }
            if let Some(o) = t.strip_prefix("0o") {
                return i64::from_str_radix(o, 8).map_or(Typed::Text(t.into()), |n| Typed::Number(n as f64));
            }
            if INT.is_match(t) || FLOAT.is_match(t) {
                return t.parse::<f64>().map_or(Typed::Text(t.into()), Typed::Number);
            }
            Typed::Text(t.to_string())
        }
    }
}

/// JavaScript's `Number(value)` of a typed scalar.
fn js_number(v: &Typed) -> f64 {
    match v {
        Typed::Null => 0.0,
        Typed::Bool(b) => f64::from(u8::from(*b)),
        Typed::Number(n) => *n,
        Typed::Text(s) => {
            let s = trim(s);
            if s.is_empty() {
                return 0.0;
            }
            for (p, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
                if let Some(d) = s.strip_prefix(p) {
                    return i64::from_str_radix(d, radix).map_or(f64::NAN, |n| n as f64);
                }
            }
            match s {
                "Infinity" | "+Infinity" => f64::INFINITY,
                "-Infinity" => f64::NEG_INFINITY,
                _ if FLOAT.is_match(s) => s.parse().unwrap_or(f64::NAN),
                _ => f64::NAN,
            }
        }
    }
}

/// JavaScript's `String(value ?? '')` of a node: null is empty, a number keeps its text.
fn text_of(node: Option<&Node>) -> String {
    match node.map(typed) {
        None | Some(Typed::Null) => String::new(),
        Some(_) => node.and_then(Node::text).unwrap_or_default().to_string(),
    }
}

/// The command lines of a `run` value that are not comments.
fn code_lines(run: &str) -> Vec<&str> {
    run.split('\n').map(trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

/// Whether the project's contract phase runs the growth tests: `Some(true)`, `Some(false)`, or `None` when the contract cannot be read
/// (none found, or not JSON). A contract that exists but cannot be read is pushed to `unread`.
fn phase_runs_tests(ctx: &Ctx, project: &str, phase: &str, unread: &mut Vec<String>) -> Option<bool> {
    for path in [format!("{project}/paddock.ci.json"), format!("apps/{project}/paddock.ci.json")] {
        let Some(text) = ctx.read(&path) else {
            if ctx.exists(&path) {
                unread.push(path);
            }
            continue;
        };
        let parsed: Value = serde_json::from_str(&text).ok()?;
        if parsed.is_null() {
            return None;
        }
        let runs = parsed
            .get(phase)
            .and_then(Value::as_array)
            .is_some_and(|commands| commands.iter().any(|c| GROWTH_TESTS.is_match(&js_string(c))));
        return Some(runs);
    }
    None
}

/// JavaScript's `String(value)` of a JSON value (enough for a command list).
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Array(a) => a.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
        other => other.to_string(),
    }
}

/// Whether a step runs the growth tests (`Some(true)`), does not (`Some(false)`), or runs a phase whose contract cannot be read (`None`).
fn step_runs_tests(ctx: &Ctx, step: &Node, unread: &mut Vec<String>) -> Option<bool> {
    let run = text_of(step.get("run"));
    let mut unknown = false;
    for line in code_lines(&run) {
        if GROWTH_TESTS.is_match(line) {
            return Some(true);
        }
        let Some(m) = DEV_CI_RUN.captures(line) else { continue };
        match phase_runs_tests(ctx, &m[1], &m[2], unread) {
            Some(true) => return Some(true),
            None => unknown = true,
            Some(false) => {}
        }
    }
    if unknown { None } else { Some(false) }
}

fn has_base(env: Option<&Node>) -> bool {
    match env.and_then(|e| e.get(BASE_REF_VAR)).map(typed) {
        Some(Typed::Text(s)) => !trim(&s).is_empty(),
        _ => false,
    }
}

/// What one job lacks (empty when it does not run the tests or has what they need).
pub fn job_problems(ctx: &Ctx, job: &Node, unread: &mut Vec<String>) -> Vec<String> {
    let steps: &[Node] = match job.get("steps") {
        Some(s) if matches!(s.value, Yaml::Seq(_)) => s.items(),
        _ => &[],
    };
    let runners: Vec<&Node> = steps.iter().filter(|s| step_runs_tests(ctx, s, unread) == Some(true)).collect();
    if runners.is_empty() {
        return Vec::new();
    }
    let mut problems = Vec::new();
    let checkouts: Vec<&Node> = steps.iter().filter(|s| CHECKOUT.is_match(&text_of(s.get("uses")))).collect();
    let full = checkouts.iter().any(|s| {
        s.get("with")
            .and_then(|w| w.get("fetch-depth"))
            .is_some_and(|d| js_number(&typed(d)) == 0.0)
    });
    if !full {
        problems.push(if checkouts.is_empty() {
            "a full-history actions/checkout step (`fetch-depth: 0`)".to_string()
        } else {
            "`fetch-depth: 0` on its actions/checkout step (it fetches one commit, so there is no merge base)".to_string()
        });
    }
    if !has_base(job.get("env")) && !runners.iter().all(|s| has_base(s.get("env"))) {
        problems.push(format!("{BASE_REF_VAR} in its `env` (the base the growth test measures against)"));
    }
    problems
}

fn broken(file: &str, message: String, fix: &str) -> Finding {
    Finding::error("C167", RULE, file, 1, message, fix)
        .unwaivable()
        .with_outcome(Outcome::CheckBroken)
}

/// The check.
pub struct C167;

impl Check for C167 {
    fn id(&self) -> &'static str {
        "C167"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "A workflow job that runs the merge-base growth tests checks out the history and names the base ref"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                ".gitea/workflows/ci.yml",
                "jobs:\n  ui:\n    steps:\n      - uses: actions/checkout@v4\n      - run: npm run test:scripts\n",
            )],
            expect: vec![(".gitea/workflows/ci.yml", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let app = ctx.config().app();
        if !app.is_empty() && app != "paddock" && !ctx.is_in_memory() {
            return CheckOutput::not_applicable("only Paddock's own workflows are read");
        }
        let files: Vec<String> = ctx.files().iter().filter(|f| FILE.is_match(f)).cloned().collect();
        let done = |findings: Vec<Finding>, unread: &[String], n: usize| {
            CheckOutput {
                findings,
                probes: n.max(1),
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: format!("{n} workflow(s) read"),
                },
            }
            .unless_unread(unread)
        };
        if files.is_empty() {
            return done(
                vec![broken(
                    ".gitea/workflows",
                    "check broken: no workflow file was found to read".into(),
                    "Run it with --root at the repository root.",
                )],
                &[],
                0,
            );
        }
        let mut findings = Vec::new();
        let mut unread = Vec::new();
        for file in &files {
            let Some(text) = ctx.read(file) else {
                unread.push(file.clone());
                continue;
            };
            let doc = match paddock_ci_config::yaml::parse(&text) {
                Ok(d) => d,
                // An empty file is `null` to the `yaml` package: no jobs.
                Err(e) if e == "an empty YAML file" => continue,
                Err(e) => {
                    let first = e.split('\n').next().unwrap_or_default().to_string();
                    findings.push(broken(
                        file,
                        format!("check broken: the workflow does not parse ({first})"),
                        "Fix the YAML (C111 names the line).",
                    ));
                    continue;
                }
            };
            let Some(jobs) = doc.get("jobs") else { continue };
            for (id, job) in jobs.entries() {
                let problems = job_problems(ctx, job, &mut unread);
                if problems.is_empty() {
                    continue;
                }
                findings.push(Finding::error(
                    "C167",
                    RULE,
                    file,
                    1,
                    format!(
                        "job `{id}` runs `npm run test:scripts`, tests that may need the git history, but lacks {}: it fails as \"not measured: no merge base\" (runs 8327, 8807)",
                        problems.join(" and ")
                    ),
                    fix(),
                ));
            }
        }
        done(findings, &unread, files.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(yaml: &str) -> Node {
        paddock_ci_config::yaml::parse(yaml).unwrap()
    }

    #[test]
    fn plain_scalars_are_typed_as_the_yaml_package_types_them() {
        let d = node("a: 0\nb: '0'\nc:\nd: false\ne: x\nf: 0x10\n");
        assert_eq!(typed(d.get("a").unwrap()), Typed::Number(0.0));
        assert_eq!(js_number(&typed(d.get("b").unwrap())), 0.0);
        assert_eq!(typed(d.get("c").unwrap()), Typed::Null);
        assert_eq!(js_number(&typed(d.get("d").unwrap())), 0.0);
        assert!(js_number(&typed(d.get("e").unwrap())).is_nan());
        assert_eq!(typed(d.get("f").unwrap()), Typed::Number(16.0));
    }

    #[test]
    fn the_base_ref_must_be_text_that_is_not_blank() {
        let d = node("ok:\n  PADDOCK_BASE_REF: origin/main\nnum:\n  PADDOCK_BASE_REF: 1\nnone:\n  PADDOCK_BASE_REF:\n");
        assert!(has_base(d.get("ok")));
        assert!(!has_base(d.get("num")));
        assert!(!has_base(d.get("none")));
    }
}
