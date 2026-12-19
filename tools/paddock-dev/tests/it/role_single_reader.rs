//! A run's role is read in one place (ER-21, ER-22; build decision 784(a)).
//!
//! The class: five mechanisms (test-cache records, the CI-tier publish of the tool, the landing scope, the yielding of scheduled runs and
//! trials, `guard-record`) each tested the branch name `train/*` to know "this is the run that counts". When landings moved to
//! `./dev land` (a branch, no train ref) all five silently did nothing, and one run (10935) reused 0 results on 9 of 10 legs. The role of a
//! run (landing, trial, main, scheduled, rule 54, other) is now `src/ci_runs/role.rs`'s to say, from the ref, the event and the dispatch
//! token; `./dev ci role` gives it to a workflow step.
//!
//! What this guard reads: production Rust (`src`, the part of a file before its `#[cfg(test)]`; no `tests.rs`, `tests_*.rs` or the test-only `replay.rs`), the workflows and actions
//! (`.gitea`) and the CI scripts (`conformance/ci`). A string literal that tests a train branch name (`"train/`, `"refs/heads/train/`,
//! `refs/heads/train/` in a workflow or script) or a call of `is_train` outside `src/ci_runs/role.rs` is a finding, unless the file is in
//! [`TRAIN_CODE`]: the train machinery that remains and is deleted in its own branch (removal audit 2026-12-19, items 2b to 2d, 3a). That
//! list only shrinks (ER-41): an entry whose file no longer has a hit fails, so a deleted train takes its line with it, and a new file
//! needs the user.
//!
//! First green run on the real tree: the day it was written, 2026-12-19, branch ci/landing-run-role. The positive control below goes red
//! when the detector goes blind (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::{Path, PathBuf};

/// The one file that may test a train branch name.
const READER: &str = "tools/paddock-dev/src/ci_runs/role.rs";

/// The train code that remains, each with what removes it. Shrink-only.
const TRAIN_CODE: &[(&str, &str)] = &[
    (
        "tools/paddock-dev/src/ci_runs/dispatch.rs",
        "runner-wait and the train reservation (audit 2b/2c, 3a)",
    ),
    (
        "tools/paddock-dev/src/ci_runs/dispatch_guards.rs",
        "the green-main and train-audits guards (audit 3d)",
    ),
    ("tools/paddock-dev/src/ci_runs/trial.rs", "the trial's open train (audit 2b)"),
    ("tools/paddock-dev/src/disk/state.rs", "a train worktree is live (audit 2b)"),
    (
        "tools/paddock-dev/src/merge_check/branches_open.rs",
        "tool branch prefixes (audit 2b)",
    ),
    (
        "tools/paddock-dev/src/merge_check/stale_base.rs",
        "the old-base block of a train member (audit 2b)",
    ),
    (
        "tools/paddock-dev/src/pre_push/budget.rs",
        "the landing lane of a push to a train ref (audit 2b)",
    ),
    ("tools/paddock-dev/src/pre_push/mod.rs", "the push's candidate bases (audit 2b)"),
    ("tools/paddock-dev/src/queue/ports.rs", "the parked merge queue (audit item 1)"),
    (
        ".gitea/actions/runner-wait/action.yml",
        "the runner-wait action (audit 3a, decision 783)",
    ),
];

/// A train branch name tested in `text` (0-based line numbers). `rust`: skips what a `#[cfg(test)]` module holds and comment lines.
fn hits(text: &str, rust: bool) -> Vec<usize> {
    let literal = if rust {
        Regex::new(r#""(refs/heads/)?train/|(^|[^.\w])is_train\("#).unwrap()
    } else {
        Regex::new(r"refs/heads/train/").unwrap()
    };
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if rust && t.starts_with("#[cfg(test)]") {
            break;
        }
        if t.starts_with("//") || (!rust && t.starts_with('#')) || t.contains("fn is_train(") {
            continue;
        }
        if literal.is_match(line) {
            out.push(i);
        }
    }
    out
}

fn files(dir: &Path, ext: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "tests" && name != "node_modules" && name != "target" {
                files(&p, ext, out);
            }
        } else if name != "tests.rs" && !name.starts_with("tests_") && name != "replay.rs" && ext.iter().any(|e| name.ends_with(e)) {
            out.push(p);
        }
    }
}

/// `(file relative to the repository, first hit line)` of every train branch test under `repo`, the reader excluded.
fn scan(repo: &Path) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    for (dir, ext, rust) in [
        ("tools/paddock-dev/src", &[".rs"][..], true),
        (".gitea", &[".yml", ".yaml"][..], false),
        ("conformance/ci", &[".sh", ".mjs"][..], false),
    ] {
        let mut fs = Vec::new();
        files(&repo.join(dir), ext, &mut fs);
        for f in fs {
            let rel = paddock_testkit::path::text(f.strip_prefix(repo).unwrap());
            if rel == READER {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            if let Some(line) = hits(&text, rust).first() {
                found.push((rel, line + 1));
            }
        }
    }
    found
}

#[test]
fn no_file_tests_a_train_branch_name_outside_the_role_reader_except_the_train_code_that_remains() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let found = scan(&repo);
    assert!(
        Path::new(&repo).join(READER).exists(),
        "the reader {READER} moved: update this guard"
    );
    let new: Vec<String> = found
        .iter()
        .filter(|(f, _)| !TRAIN_CODE.iter().any(|(a, _)| a == f))
        .map(|(f, l)| format!("{f}:{l}"))
        .collect();
    assert!(
        new.is_empty(),
        "a train branch name is tested outside {READER}: {new:?}. A run's role is read there (`ci_runs::role::of_run`, `of_env`, `of_dispatch`; \
         `./dev ci role` in a workflow step), never from a branch name."
    );
    let stale: Vec<&str> = TRAIN_CODE
        .iter()
        .map(|(f, _)| *f)
        .filter(|f| !found.iter().any(|(g, _)| g == f))
        .collect();
    assert!(
        stale.is_empty(),
        "these files no longer test a train branch name: delete their lines from TRAIN_CODE: {stale:?}"
    );
}

#[test]
fn the_scan_sees_each_form_a_train_test_takes_and_not_the_tests_or_comments() {
    for text in [
        "if git_ref.starts_with(\"refs/heads/train/\") {}",
        "let b = r.strip_prefix(\"train/\");",
        "if is_train(&r) {}",
        "let t = a || is_train(r);",
    ] {
        assert_eq!(hits(text, true), [0], "{text}");
    }
    assert_eq!(hits("if: ${{ startsWith(github.ref, 'refs/heads/train/') }}", false), [0]);
    assert_eq!(hits("case \"$GITHUB_REF\" in\n  refs/heads/train/*) ;;", false), [1]);
    // Not findings: another type's `.is_train()`, a definition, a comment,
    assert!(hits("if priority.is_train() {}\npub fn is_train(self) -> bool {", true).is_empty());
    // a test module's fixtures, a workflow comment, the role reader's own word for it.
    assert!(hits("// a train/ ref\nlet x = 1;", true).is_empty());
    assert!(
        hits(
            "fn a() {}\n#[cfg(test)]\nmod tests { const R: &str = \"refs/heads/train/x\"; }",
            true
        )
        .is_empty()
    );
    assert!(hits("# was refs/heads/train/*\nrun: ./dev ci role", false).is_empty());
    // The reader itself is the one file that may.
    let reader = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(READER)).unwrap();
    assert!(
        !hits(&reader, true).is_empty(),
        "the reader holds the train test this guard moved there"
    );
}
