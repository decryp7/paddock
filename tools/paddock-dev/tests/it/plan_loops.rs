//! A test that plans a list of files plans them in one batch (ER-12, ER-44; the nightly 11286, 2026-12-21).
//!
//! The class (ER-21): `bundle_due::plan_of` read the repository graph and built the model again for every file it planned, about sixteen
//! files a test; two tests took 521 s and 566 s on the Windows runner and went red as FLAKY (timeout, then a pass). The same loop was in
//! `plan_reach` (43 s and 82 s on the Mac). `planned_each` builds the model once for all the files (the bulk API of the principles), and
//! `read_graph` once serves any number of requests.
//!
//! What this guard reads: in the integration tests (`tests/it`), a call of `planned_on_graph(`, `planned(` or `read_graph(` inside the body of a
//! `for` loop (the lines indented deeper than the `for` line). A loop that is meant to plan one request per item, over a small fixed list or a
//! fixture repository, carries a `// per-item: <why>` comment on the call, the line above it or the `for` line (AGENTS.md: a loop that runs a
//! command or request once per item needs one). Positive control below: the planted loop is found, and found no more when it carries the comment.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

/// The comment that allows a per-item plan, with the reason after it.
const ALLOW: &str = "per-item:";

/// The calls that build the model or the graph.
const CALLS: [&str; 3] = ["planned_on_graph(", "planned(", "read_graph("];

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Whether `line` calls one of [`CALLS`] as a function (not `fn planned(`, not a path segment or a method of another name).
fn calls(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or(line);
    CALLS.iter().any(|c| {
        code.match_indices(c).any(|(i, _)| {
            let before = &code[..i];
            !before.ends_with("fn ")
                && !before
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.')
        })
    })
}

/// The 1-based lines of `text` that call a plan or graph reader inside a `for` loop and have no `// per-item:` reason.
fn per_file_plans(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if !(t.starts_with("for ") && t.trim_end().ends_with('{')) {
            continue;
        }
        let base = indent(line);
        let allowed_for = line.contains(ALLOW) || (i > 0 && lines[i - 1].contains(ALLOW));
        for (j, body) in lines.iter().enumerate().skip(i + 1) {
            if !body.trim().is_empty() && indent(body) <= base {
                break;
            }
            if calls(body) && !allowed_for && !body.contains(ALLOW) && !(j > 0 && lines[j - 1].contains(ALLOW)) {
                found.push(j + 1);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

fn test_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it");
    let mut files = Vec::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    files
}

#[test]
fn a_test_plans_its_files_in_one_batch_never_one_model_per_file() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for f in test_files() {
        for line in per_file_plans(&std::fs::read_to_string(&f).unwrap()) {
            found.push(format!("{}:{line}", f.strip_prefix(manifest).unwrap().display()));
        }
    }
    assert!(
        found.is_empty(),
        "these calls plan or read the graph inside a `for` loop: plan the files together with `planned_each` (one model for all), or say why \
         the loop is per item with `// per-item: <why>`: {found:?}"
    );
}

/// The positive control (ER-33): the planted per-file plan is found, and a loop with its reason, a call outside a loop and the
/// definition of a function of that name are not.
#[test]
fn the_audit_of_per_file_plans_sees_a_planted_loop() {
    let planted = "fn t() {\n    for f in files {\n        let plan = planned_on_graph(&root, &h, &req(f), &graph).unwrap();\n    }\n}\n";
    assert_eq!(per_file_plans(planted), [3]);
    let graph_in_loop = "fn t() {\n    for f in files {\n        let g = read_graph(&root, &h).unwrap();\n    }\n}\n";
    assert_eq!(per_file_plans(graph_in_loop), [3]);
    let reasoned = planted.replace(
        "    for f in files {",
        "    // per-item: three requests over a fixture\n    for f in files {",
    );
    assert!(per_file_plans(&reasoned).is_empty());
    let on_line = planted.replace(".unwrap();\n    }", ".unwrap(); // per-item: one request each\n    }");
    assert!(per_file_plans(&on_line).is_empty());
    let outside =
        "fn t() {\n    let plan = planned_on_graph(&root, &h, &req, &graph).unwrap();\n    for f in files {\n        check(f);\n    }\n}\n";
    assert!(per_file_plans(outside).is_empty());
    let definition = "fn t() {\n    for f in files {\n        fn planned(x: u8) {}\n    }\n}\n";
    assert!(per_file_plans(definition).is_empty());
}
