//! The `ci` steps the `dev` script runs with the job's pinned tool and no compiler wrapper (its `kit_step` list) against the steps the tool has
//! (review of the twins branch, T1). Every `ci` subcommand is one of three and the test names which: a kit step (the list in `dev`), a step that
//! starts the job's own commands and so must keep the job's compiler wrapper, or a step that is not the kit's setup and gets the tool of the
//! sources as before. A new `ci` subcommand is in none of them and fails here until someone says which: no third, unnamed special case.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::Path;

/// Steps that start the job's own commands (cargo, nextest, a gate) and keep the job's compiler wrapper: a pinned tool without it would
/// compile them with no cache.
const JOB_COMMANDS: &[&str] = &[
    "run",
    "step",
    "failed-first",
    "run-test",
    "test-cache",
    "setup-rust",
    "setup-windows-tests",
    "rule54",
    "nextest-exit",
];

/// Steps that are not the kit's setup or teardown: they plan, judge, read or change a CI run or a table, and get the tool of the sources.
const NOT_KIT: &[&str] = &[
    "slot",
    "s3-guard",
    "rust-pin",
    "job-model",
    "job-record",
    "test-results",
    "deny-flags",
    "nextest-args",
    "clippy-args",
    "windows-files",
    "old-versions",
    "dev-tool-store",
    "boot-volume",
    "prune-agent-builds",
    "conformance-args",
    "triage",
    "trace",
    "record-fixture",
    "test-cost",
    "cancel",
    "landing-held",
    "verdict",
    "trial-verdict",
    "fix-items",
    "cache-audit",
    "role",
    "board",
    "run-page",
    "schedule-skip",
    "scope",
    "reuse",
    "dispatch",
    "trial-prune",
    "rerun-check",
    "nightly-ack",
    "installers-plan",
];

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

/// The names in the `kit_step` case of the `dev` script.
fn kit_steps(script: &str) -> BTreeSet<String> {
    let line = script
        .lines()
        .find(|l| l.contains("build-jobs | isolation") && l.contains("kit_step=$2"))
        .expect("the kit_step case line of the dev script");
    line.trim()
        .split(')')
        .next()
        .unwrap()
        .split('|')
        .map(|n| n.trim().to_string())
        .collect()
}

/// The `ci` subcommands in the recorded command tree.
fn ci_steps(tree: &str) -> BTreeSet<String> {
    tree.lines()
        .filter_map(|l| l.strip_prefix("cmd ci "))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (name, next) = (w.next()?, w.next()?);
            // Only a direct child (`cmd ci <name> hidden=...`), not `cmd ci slot acquire`.
            next.starts_with("hidden=").then(|| name.to_string())
        })
        .collect()
}

/// What is wrong with the division: names in no class, in two, or in a class and not a step.
fn problems(all: &BTreeSet<String>, kit: &BTreeSet<String>) -> Vec<String> {
    let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    let (jobs, rest) = (set(JOB_COMMANDS), set(NOT_KIT));
    let mut out = Vec::new();
    for n in all {
        let classes = [kit.contains(n), jobs.contains(n), rest.contains(n)].iter().filter(|b| **b).count();
        if classes == 0 {
            out.push(format!(
                "`ci {n}` is in no class: add it to the kit list in `dev`, or to JOB_COMMANDS or NOT_KIT here, with its reason"
            ));
        } else if classes > 1 {
            out.push(format!("`ci {n}` is in more than one class"));
        }
    }
    for n in kit.iter().chain(&jobs).chain(&rest) {
        if !all.contains(n) {
            out.push(format!("`{n}` is named but is no `ci` step"));
        }
    }
    out
}

#[test]
fn every_ci_step_is_a_kit_step_of_the_dev_script_or_named_as_one_that_is_not() {
    let script = std::fs::read_to_string(root().join("dev")).unwrap();
    let tree = std::fs::read_to_string(root().join("tools/paddock-dev/tests/golden/cli/command-tree.txt")).unwrap();
    let (all, kit) = (ci_steps(&tree), kit_steps(&script));
    assert!(
        all.len() > 50 && kit.len() > 10,
        "a positive control: both lists are read ({} steps, {} kit)",
        all.len(),
        kit.len()
    );
    assert_eq!(problems(&all, &kit), Vec::<String>::new());
}

#[test]
fn a_step_in_no_class_or_two_is_seen() {
    let all: BTreeSet<String> = ["build-jobs", "run", "brand-new", "dispatch"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let kit: BTreeSet<String> = ["build-jobs", "dispatch"].iter().map(|s| s.to_string()).collect();
    let said: Vec<String> = problems(&all, &kit).into_iter().filter(|l| l.starts_with("`ci ")).collect();
    assert!(said.iter().any(|l| l.contains("`ci brand-new` is in no class")), "{said:?}");
    assert!(
        said.iter().any(|l| l.contains("`ci dispatch` is in more than one class")),
        "{said:?}"
    );
    assert_eq!(said.len(), 2, "{said:?}");
}
