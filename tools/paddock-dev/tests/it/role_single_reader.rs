//! A run's role is read in one place (ER-21, ER-22; build decision 784(a)).
//!
//! The class: five mechanisms (test-cache records, the CI-tier publish of the tool, the landing scope, the yielding of scheduled runs and
//! trials, `guard-record`) each tested the branch name `train/*` to know "this is the run that counts". When landings moved to
//! `./dev land` (a branch, no train ref) all five silently did nothing, and one run (10935) reused 0 results on 9 of 10 legs. The role of a
//! run (landing, trial, main, scheduled, rule 54, other) is now `src/ci_runs/role.rs`'s to say, from the ref, the event and the dispatch
//! token; `./dev ci role` gives it to a workflow step.
//!
//! What this guard reads: production Rust (`tools/paddock-dev/src` and every `crates/*/src`, each `#[cfg(test)]` item skipped by itself; no `tests.rs`, `tests_*.rs`, `*_tests.rs` or the
//! test-only `replay.rs`), the workflows and actions (`.gitea`) and the CI scripts (`conformance/ci`, `scripts`). A string literal that tests a train branch name (`"train/`, `"refs/heads/train/`,
//! `refs/heads/train/` in a workflow or script) or a call of `is_train` outside `src/ci_runs/role.rs` is a finding, unless the file is in
//! [`TRAIN_CODE`]: the train machinery that remains and is deleted in its own branch (removal audit 2026-12-19, items 2b to 2d, 3a). That
//! list only shrinks (ER-41): each file lists how many hits it may have; more hits, or a file with a hit that is not listed, fails, and
//! so does an entry whose file has fewer hits than it lists, so a deleted train takes its line with it, and a new file needs the user.
//!
//! First green run on the real tree: the day it was written, 2026-12-19, branch ci/landing-run-role. The positive control below goes red
//! when the detector goes blind (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::{Path, PathBuf};

/// The one file that may test a train branch name.
const READER: &str = "tools/paddock-dev/src/ci_runs/role.rs";

/// The train code that remains, each with what removes it. Shrink-only.
const TRAIN_CODE: &[(&str, usize, &str)] = &[
    (
        "tools/paddock-dev/src/ci_runs/dispatch.rs",
        3,
        "runner-wait, the train reservation and the rule-54 pairing (audit 2c, 3a)",
    ),
    (
        "tools/paddock-dev/src/ci_runs/dispatch_guards.rs",
        1,
        "the green-main and train-audits guards (audit 3d)",
    ),
    (
        "tools/paddock-dev/src/ci_runs/rule54.rs",
        1,
        "the throwaway ref's train name (audit 2b)",
    ),
    (
        "tools/paddock-dev/src/ci_runs/run_test.rs",
        1,
        "`ci run-test` refuses a train ref (audit 2b)",
    ),
    ("tools/paddock-dev/src/ci_runs/trial.rs", 1, "the trial's open train (audit 2b)"),
    ("tools/paddock-dev/src/disk/state.rs", 1, "a train worktree is live (audit 2b)"),
    (
        "tools/paddock-dev/src/merge_check/branches_open.rs",
        2,
        "tool branch prefixes (audit 2b)",
    ),
    (
        "tools/paddock-dev/src/merge_check/stale_base.rs",
        3,
        "the old-base block of a train member (audit 2b)",
    ),
    (
        "tools/paddock-dev/src/pre_push/budget.rs",
        1,
        "the landing lane of a push to a train ref (audit 2b)",
    ),
    ("tools/paddock-dev/src/pre_push/mod.rs", 1, "the push's candidate bases (audit 2b)"),
    ("tools/paddock-dev/src/queue/ports.rs", 1, "the parked merge queue (audit item 1)"),
    (
        ".gitea/actions/runner-wait/action.yml",
        1,
        "the runner-wait action (audit 3a, decision 783)",
    ),
    (
        "crates/paddock-approvals/src/stage.rs",
        1,
        "the approval stage of a train ref is the member gate; a landing branch is the strictest, `landing` (audit 2b)",
    ),
];

/// The lines of `text` that are production code, as `(0-based line, text)`: a `#[cfg(test)]` item is skipped by itself (one line for
/// `mod x;`, up to the matching brace for an inline module or function), never the rest of the file after it (the 28 files with
/// `#[cfg(test)] mod tests;` in the middle kept their production code below it; ER-33).
fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let strings = Regex::new(r#""([^"\\]|\\.)*""#).unwrap();
    let braces = |l: &str| {
        let bare = strings.replace_all(l, "");
        (bare.matches('{').count() as i64, bare.matches('}').count() as i64)
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("#[cfg(test)]") {
            // The item: skip further attributes, then up to its `;` or the closing brace of its first `{`.
            i += 1;
            let mut depth = 0i64;
            let mut opened = false;
            while i < lines.len() {
                let t = lines[i].trim_start();
                if !opened && (t.starts_with("#[") || t.is_empty()) {
                    i += 1;
                    continue;
                }
                let (o, c) = braces(lines[i]);
                depth += o - c;
                opened |= o > 0;
                i += 1;
                if (opened && depth <= 0) || (!opened && t.trim_end().ends_with(';')) {
                    break;
                }
            }
            continue;
        }
        out.push((i, lines[i]));
        i += 1;
    }
    out
}

/// A train branch name tested in `text` (0-based line numbers). `rust`: skips each `#[cfg(test)]` item and comment lines.
fn hits(text: &str, rust: bool) -> Vec<usize> {
    let literal = if rust {
        // A literal that starts `train/` or `refs/heads/train/`, a whole-word `"train"` given to a name test (`starts_with("train")`; the
        // priority lane `"train"` is no branch), or a call of `is_train`.
        Regex::new(r#""(refs/heads/)?train/|(starts_with|ends_with|strip_prefix|contains)\(\s*"train"|(^|[^.\w])is_train\("#).unwrap()
    } else {
        Regex::new(r"refs/heads/train/").unwrap()
    };
    let all: Vec<(usize, &str)> = if rust {
        production_lines(text)
    } else {
        text.lines().enumerate().collect()
    };
    all.into_iter()
        .filter(|(_, line)| {
            let t = line.trim_start();
            !(t.starts_with("//") || (!rust && t.starts_with('#')) || t.contains("fn is_train(")) && literal.is_match(line)
        })
        .map(|(i, _)| i)
        .collect()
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
        } else if name != "tests.rs"
            && !name.starts_with("tests_")
            && !name.ends_with("_tests.rs")
            && !name.ends_with(".test.mjs")
            && name != "replay.rs"
            && ext.iter().any(|e| name.ends_with(e))
        {
            out.push(p);
        }
    }
}

/// `(file relative to the repository, number of hits)` of every train branch test under `repo`, the reader excluded.
fn scan(repo: &Path) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut dirs = vec![
        ("tools/paddock-dev/src".to_string(), &[".rs"][..], true),
        (".gitea".to_string(), &[".yml", ".yaml"][..], false),
        ("conformance/ci".to_string(), &[".sh", ".mjs"][..], false),
        ("scripts".to_string(), &[".sh", ".mjs"][..], false),
    ];
    // Every shared crate's production source.
    if let Ok(read) = std::fs::read_dir(repo.join("crates")) {
        for e in read.filter_map(|e| e.ok()) {
            if e.path().join("src").is_dir() {
                dirs.push((format!("crates/{}/src", e.file_name().to_string_lossy()), &[".rs"][..], true));
            }
        }
    }
    for (dir, ext, rust) in dirs {
        let mut fs = Vec::new();
        files(&repo.join(&dir), ext, &mut fs);
        for f in fs {
            let rel = paddock_testkit::path::text(f.strip_prefix(repo).unwrap());
            if rel == READER {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let n = hits(&text, rust).len();
            if n > 0 {
                found.push((rel, n));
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
    let allowed = |f: &str| TRAIN_CODE.iter().find(|(a, _, _)| *a == f).map(|(_, n, _)| *n);
    let grown: Vec<String> = found
        .iter()
        .filter(|(f, n)| allowed(f).is_none_or(|max| *n > max))
        .map(|(f, n)| format!("{f}: {n} (listed: {})", allowed(f).unwrap_or(0)))
        .collect();
    assert!(
        grown.is_empty(),
        "a train branch name is tested outside {READER}: {grown:?}. A run's role is read there (`ci_runs::role::of_run`, `of_env`, \
         `of_dispatch`; `./dev ci role` in a workflow step), never from a branch name."
    );
    let shrunk: Vec<String> = TRAIN_CODE
        .iter()
        .filter(|(f, max, _)| found.iter().find(|(g, _)| g == f).is_none_or(|(_, n)| n < max))
        .map(|(f, max, _)| format!("{f} (listed {max})"))
        .collect();
    assert!(
        shrunk.is_empty(),
        "these files test fewer train branch names than TRAIN_CODE lists: lower or delete their lines: {shrunk:?}"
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

/// Positive control on a real file (ER-33): `test_cache/mod.rs` has `#[cfg(test)] mod tests;` near its top and `write_allowed` far below
/// it. A scan that stops at the first `#[cfg(test)]` never saw that function (28 files were blind to everything below their test module).
/// The real file has no hit; the same file with the old kind of train test put into `write_allowed` has one, below the test module.
#[test]
fn the_scan_reads_the_production_code_below_a_test_module_of_a_real_file() {
    let real = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/test_cache/mod.rs")).unwrap();
    assert!(hits(&real, true).is_empty(), "test_cache/mod.rs tests no train branch name");
    let cfg_test = real
        .lines()
        .position(|l| l.trim_start().starts_with("#[cfg(test)]"))
        .expect("a #[cfg(test)] in the real file");
    let at = real.find("pub fn write_allowed").expect("write_allowed");
    let body = at + real[at..].find('{').unwrap() + 1;
    assert!(
        real[..body].lines().count() > cfg_test + 1,
        "write_allowed is below the test module"
    );
    let planted = format!(
        "{}\n    if get(\"GITHUB_REF\").starts_with(\"refs/heads/train/\") {{ return Ok(()); }}{}",
        &real[..body],
        &real[body..]
    );
    let found = hits(&planted, true);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0] > cfg_test,
        "the hit is below the test module: line {} against {}",
        found[0],
        cfg_test
    );
    // An inline test module is skipped whole, a function after it is read, and an item gated by `cfg(test)` on one line is skipped alone.
    let inline = "#[cfg(test)]\nmod t {\n    fn a() { let _ = \"train/x\"; }\n}\nfn b() { let _ = \"train/y\"; }\n#[cfg(test)]\nuse x::is_train;\nfn c() { is_train(r); }";
    assert_eq!(hits(inline, true), [4, 7]);
}
