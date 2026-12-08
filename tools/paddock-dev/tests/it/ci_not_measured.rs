//! Rule 109 in CI (ER-33, ER-42): every step of every workflow and action that runs nextest goes through `./dev ci not-measured`, so a test
//! that records itself not measured never passes there. The steps are read through the workflow parser (`paddock_ci_config::yaml`), not
//! a text search of the files; the command line of each step is then read for the one thing that matters, whether a nextest run has the
//! wrapper in front of it. The contracts (`paddock.ci.json`) run through `./dev ci run`, which makes the same channel for every line
//! (tests in `src/ci_run/tests.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_ci_config::yaml::{self, Node};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The wrapper every nextest run must have in front of it.
const WRAPPER: &str = "ci not-measured";

/// One step that runs tests: where, and its command line.
#[derive(Debug, PartialEq, Eq)]
struct Site {
    file: String,
    step: String,
    line: String,
    wrapped: bool,
}

/// The logical command lines of a `run:` text (a line ending in `\` joins the next), comments and blank lines left out.
fn commands(run: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for raw in run.lines() {
        let t = raw.trim();
        if let Some(head) = t.strip_suffix('\\') {
            cur.push_str(head);
            cur.push(' ');
            continue;
        }
        cur.push_str(t);
        let line = std::mem::take(&mut cur);
        if !line.is_empty() && !line.starts_with('#') {
            out.push(line);
        }
    }
    out
}

/// Whether a command line starts a test run: `cargo nextest run`, or a coverage run that drives nextest (`cargo llvm-cov nextest`).
/// `nextest list` and the words of a notice (`nextest runs only ...`) are not runs.
fn runs_tests(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    words.windows(3).any(|w| w == ["cargo", "nextest", "run"]) || words.windows(3).any(|w| w == ["cargo", "llvm-cov", "nextest"])
}

fn steps_of(doc: &Node, in_workflow: bool) -> Vec<&Node> {
    if in_workflow {
        doc.get("jobs")
            .map(|j| {
                j.entries()
                    .iter()
                    .flat_map(|(_, job)| job.get("steps").map(Node::items).unwrap_or(&[]))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        doc.get("runs")
            .and_then(|r| r.get("steps"))
            .map(Node::items)
            .unwrap_or(&[])
            .iter()
            .collect()
    }
}

/// Every test-running command of one workflow or action file.
fn sites(file: &str, text: &str, in_workflow: bool) -> Vec<Site> {
    let doc = yaml::parse(text).unwrap_or_else(|e| panic!("{file} is not YAML: {e}"));
    let mut out = Vec::new();
    for step in steps_of(&doc, in_workflow) {
        let Some(run) = step.get_text("run") else { continue };
        for line in commands(run).into_iter().filter(|l| runs_tests(l)) {
            out.push(Site {
                file: file.to_string(),
                step: step.get_text("name").unwrap_or("(unnamed)").to_string(),
                wrapped: line.contains(WRAPPER),
                line,
            });
        }
    }
    out
}

/// Every site of the repository's workflows and composite actions.
fn real_sites() -> Vec<Site> {
    let root = root();
    let mut out = Vec::new();
    let mut read = |rel: String, in_workflow: bool| {
        let text = std::fs::read_to_string(root.join(&rel)).unwrap().replace("\r\n", "\n");
        out.extend(sites(&rel, &text, in_workflow));
    };
    let mut workflows: Vec<_> = std::fs::read_dir(root.join(".gitea/workflows"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    workflows.sort();
    for w in workflows.iter().filter_map(|w| w.to_str()).filter(|w| w.ends_with(".yml")) {
        read(format!(".gitea/workflows/{w}"), true);
    }
    let mut actions: Vec<_> = std::fs::read_dir(root.join(".gitea/actions"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    actions.sort();
    for a in actions.iter().filter(|a| a.join("action.yml").exists()) {
        read(
            format!(".gitea/actions/{}/action.yml", a.file_name().unwrap().to_str().unwrap()),
            false,
        );
    }
    out
}

/// The tree: no step runs nextest without the wrapper. Positive control: the tree has many such steps, so a reader that found none (a
/// parser that stopped seeing `steps`) is red here, not silently green.
#[test]
fn tree_every_ci_step_that_runs_nextest_goes_through_ci_not_measured() {
    let all = real_sites();
    assert!(
        all.len() >= 15,
        "the reader found only {} test runs in the workflows and actions: {all:#?}",
        all.len()
    );
    for must in ["ci.yml", "debrief.yml", "nightly.yml", "publish.yml", "app-gates/action.yml"] {
        assert!(
            all.iter().any(|s| s.file.ends_with(must)),
            "no test run was read from {must}: {all:#?}"
        );
    }
    let bare: Vec<String> = all
        .iter()
        .filter(|s| !s.wrapped)
        .map(|s| format!("{} (step `{}`): {}", s.file, s.step, s.line))
        .collect();
    assert!(
        bare.is_empty(),
        "these steps run nextest without `./dev ci not-measured --` (rule 109: a test that could not look would pass there):\n{}",
        bare.join("\n")
    );
}

/// Positive control (ER-33): a workflow and an action with an unwrapped run are found, a wrapped one and the words of a notice are not.
#[test]
fn a_step_without_the_wrapper_is_found_and_a_wrapped_one_is_not() {
    let workflow = "name: x\njobs:\n  t:\n    steps:\n      - name: bare\n        run: |\n          cargo nextest list\n          echo \"::notice::nextest runs only the selected tests\"\n          cargo nextest run --profile ci -p a\n      - name: wrapped\n        run: |\n          \"$dev\" ci not-measured -- cargo nextest run \\\n            -p b\n      - name: coverage\n        run: TZ=Pacific/Auckland cargo llvm-cov nextest -p c\n";
    let got = sites("w.yml", workflow, true);
    let bare: Vec<&str> = got.iter().filter(|s| !s.wrapped).map(|s| s.step.as_str()).collect();
    assert_eq!(bare, ["bare", "coverage"], "{got:#?}");
    assert_eq!(got.iter().filter(|s| s.wrapped).count(), 1);
    let action =
        "name: a\nruns:\n  using: composite\n  steps:\n    - name: tests\n      shell: bash\n      run: step cargo nextest run -p z\n";
    let got = sites("a/action.yml", action, false);
    assert_eq!((got.len(), got[0].wrapped), (1, false), "{got:#?}");
}
