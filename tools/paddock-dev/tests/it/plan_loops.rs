//! A test that plans a list of files plans them in one batch (ER-12, ER-44; the nightly 11286, 2026-12-21).
//!
//! The class (ER-21): `bundle_due::plan_of` read the repository graph and built the model again for every file it planned, about sixteen
//! files a test; two tests took 521 s and 566 s on the Windows runner and went red as FLAKY (timeout, then a pass). The same loop was in
//! `plan_reach` (43 s and 82 s on the Mac). `planned_each` builds the model once for all the files (the bulk API of the principles), and
//! `read_graph` once serves any number of requests.
//!
//! What this guard reads: in the integration tests (`tests/it`), a call of a reader of the model or the graph (`planned_on_graph(`,
//! `planned_with_graph(`, `planned(`, `read_graph(`, `build_world(`, `build_world_in_part(`, `reach_for(`, `world_reach(`), or of a function of the same file that
//! calls one (the incident's own shape: `plan_of` held `planned_on_graph`; also through a helper of a helper), inside a loop: the body of a
//! `for`, or the closure of `.map`, `.for_each`, `.flat_map`, `.filter_map`. A loop that is meant to plan one request per item, over a small
//! fixed list or a fixture repository, carries a `// per-item: <why>` comment on the call, the line above it or the loop line. A function that
//! builds the model once and keeps it (a `OnceLock`, a thread-local cell) carries `// cached: <why>`; neither it nor what only calls it is a
//! finding. Positive controls below: the planted loops are found, and found no more when they carry the comment.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

/// The comment that allows a per-item plan, with the reason after it.
const ALLOW: &str = "per-item:";

/// The comment on a function that builds the model once and keeps it, with the reason after it.
const CACHED: &str = "cached:";

/// What a function that keeps the model it built holds in its body: a `// cached:` mark counts only with one of these.
const CACHE_HOLDERS: [&str; 4] = ["OnceLock", "OnceCell", "LazyLock", "thread_local!"];

/// The calls that build the model or the graph (the readers of `plan.rs` and `repo_model.rs` that cost a model, or a graph, each time).
const CALLS: [&str; 8] = [
    "planned_on_graph(",
    "planned_with_graph(",
    "planned(",
    "read_graph(",
    "build_world(",
    "build_world_in_part(",
    "reach_for(",
    "world_reach(",
];

/// The openers of a loop whose body runs once per item: a closure of an iterator adapter, or a `for`.
const CLOSURES: [&str; 5] = [".map(|", ".for_each(|", ".flat_map(|", ".filter_map(|", ".inspect(|"];

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The code of a line: without its trailing comment.
fn code(line: &str) -> &str {
    line.split("//").next().unwrap_or(line)
}

/// Whether `line` calls one of `names` (each `name(`) as a function: not `fn name(`, not a method or path of another name.
fn calls(line: &str, names: &[String]) -> bool {
    let code = code(line);
    names.iter().any(|c| {
        code.match_indices(c.as_str()).any(|(i, _)| {
            let before = &code[..i];
            // A reader of CALLS may be named through its module (`repo_model::reach_for(`); a function of this file is called by its bare
            // name (`Command::new(` is not a call of a helper called `new`).
            let path_ok = CALLS.contains(&c.as_str());
            !before.ends_with("fn ")
                && !before
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.' || ch == '"' || (ch == ':' && !path_ok))
        })
    })
}

/// The functions of this file that, directly or through another function of the file, call a reader of [`CALLS`]: `name(` for each. The
/// incident's shape: a test helper `plan_of` that holds `planned_on_graph`, called once per file in a loop.
fn helpers_of(lines: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = CALLS.iter().map(|c| c.to_string()).collect();
    let mut helpers: Vec<String> = Vec::new();
    loop {
        let mut grew = false;
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            let Some(rest) = t.strip_prefix("pub fn ").or_else(|| t.strip_prefix("fn ")) else {
                continue;
            };
            let name = rest.split(['(', '<']).next().unwrap_or("").trim().to_string();
            // A function that reads the model once and keeps it (a `OnceLock`, a thread-local cell) says so with `// cached: <why>` on its
            // line or the line above: calling it in a loop is free, and so is calling what only calls it.
            let said_cached = line.contains(CACHED) || (i > 0 && lines[i - 1].contains(CACHED));
            if name.is_empty() || helpers.contains(&name) || CALLS.iter().any(|c| c.trim_end_matches('(') == name) {
                continue;
            }
            let base = indent(line);
            let body: Vec<&&str> = lines
                .iter()
                .skip(i + 1)
                .take_while(|b| b.trim().is_empty() || indent(b) > base)
                .collect();
            // The mark counts only when the body really keeps what it built; a false mark is a finding like any helper.
            if said_cached && body.iter().any(|b| CACHE_HOLDERS.iter().any(|h| code(b).contains(h))) {
                continue;
            }
            if body.iter().any(|b| calls(b, &names)) {
                helpers.push(name.clone());
                names.push(format!("{name}("));
                grew = true;
            }
        }
        if !grew {
            return helpers;
        }
    }
}

/// The 1-based lines of `text` that call a plan or graph reader, or a function of the file that does, inside a loop (a `for`, or the closure
/// of `.map`, `.for_each` and the like) and have no `// per-item:` reason.
fn per_file_plans(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut names: Vec<String> = CALLS.iter().map(|c| c.to_string()).collect();
    names.extend(helpers_of(&lines).into_iter().map(|h| format!("{h}(")));
    let allowed = |j: usize| lines[j].contains(ALLOW) || (j > 0 && lines[j - 1].contains(ALLOW));
    let mut found = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let is_for = t.starts_with("for ") && t.trim_end().ends_with('{');
        let closure = CLOSURES.iter().find_map(|c| code(line).find(c).map(|at| at + c.len()));
        if !is_for && closure.is_none() {
            continue;
        }
        let base = indent(line);
        // A closure that holds the call on its own line: `.map(|f| plan_of(&root, f))`.
        if let Some(at) = closure
            && calls(&line[at..], &names)
            && !allowed(i)
        {
            found.push(i + 1);
        }
        // A `for` or a closure that opens a block: the lines indented deeper than it.
        if is_for || code(line).trim_end().ends_with('{') {
            for (j, body) in lines.iter().enumerate().skip(i + 1) {
                if !body.trim().is_empty() && indent(body) <= base {
                    break;
                }
                if calls(body, &names) && !allowed(i) && !allowed(j) {
                    found.push(j + 1);
                }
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
            if paddock_testkit::path::is_dir(&p) {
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

/// The exact shape of the incident (nightly 11286): `plan_of` of `bundle_due` held `read_graph` and `planned_on_graph`, and the tests called
/// it once per file. Planted as it was, in a `for`, in the closures of `.map` and `.for_each`, and through a helper of a helper.
#[test]
fn the_audit_of_per_file_plans_sees_a_helper_called_in_a_loop() {
    let helper = "fn plan_of(root: &Path, file: &str) -> Value {\n    let history = GitHistory::new(root, D);\n    let graph = read_graph(root, &history).unwrap();\n    let req = Request { files: vec![file.to_string()] };\n    planned_on_graph(root, &history, &req, &graph).unwrap()\n}\n";
    let in_for = format!("{helper}#[test]\nfn t() {{\n    for file in files {{\n        let plan = plan_of(&root, &file);\n    }}\n}}\n");
    assert_eq!(per_file_plans(&in_for), [10]);
    let in_map = format!("{helper}#[test]\nfn t() {{\n    let plans: Vec<_> = files.iter().map(|f| plan_of(&root, f)).collect();\n}}\n");
    assert_eq!(per_file_plans(&in_map), [9]);
    let in_block =
        format!("{helper}#[test]\nfn t() {{\n    files.iter().for_each(|f| {{\n        let p = plan_of(&root, f);\n    }});\n}}\n");
    assert_eq!(per_file_plans(&in_block), [10]);
    let twice = format!(
        "{helper}fn plans(root: &Path, f: &str) -> Value {{\n    plan_of(root, f)\n}}\n#[test]\nfn t() {{\n    for f in files {{\n        plans(&root, &f);\n    }}\n}}\n"
    );
    assert_eq!(per_file_plans(&twice), [13]);
    for call in [
        "planned_with_graph(",
        "repo_model::reach_for(",
        "build_world(",
        "build_world_in_part(",
    ] {
        let text = format!("fn t() {{\n    for f in files {{\n        let x = {call}&root, &h, &graph);\n    }}\n}}\n");
        assert_eq!(per_file_plans(&text), [3], "{call}");
    }
    // A helper that keeps the model it built says so and is free in a loop; so is what only calls it.
    let cached = "// cached: built once per test\nfn world() -> u8 {\n    static W: OnceLock<u8> = OnceLock::new();\n    build_world(&root(), &h, &graph, None)\n}\nfn plan_of(f: &str) -> u8 {\n    world()\n}\n#[test]\nfn t() {\n    for f in files {\n        plan_of(f);\n    }\n}\n";
    assert!(per_file_plans(cached).is_empty());
    assert_eq!(per_file_plans(&cached.replace("// cached: built once per test\n", "")), [11]);
    // A false mark (the body keeps nothing) is a finding: the cached helper without a OnceLock is a helper like any other.
    let false_mark = cached.replace("    static W: OnceLock<u8> = OnceLock::new();\n", "");
    assert_eq!(
        per_file_plans(&false_mark),
        [11],
        "a `// cached:` on a body that keeps nothing does not count"
    );
    // One call outside a loop, a helper never called in a loop, a batch reader and a reasoned loop are fine.
    let once = format!("{helper}#[test]\nfn t() {{\n    let plan = plan_of(&root, \"a\");\n}}\n");
    assert!(per_file_plans(&once).is_empty());
    let batch = "fn t() {\n    for f in files {\n        let x = planned_each(&root, &h, &graph, &f);\n    }\n}\n";
    assert!(per_file_plans(batch).is_empty());
    let reasoned = in_for.replace(
        "        let plan = plan_of(&root, &file);",
        "        // per-item: a fixture repository each\n        let plan = plan_of(&root, &file);",
    );
    assert!(per_file_plans(&reasoned).is_empty());
}
