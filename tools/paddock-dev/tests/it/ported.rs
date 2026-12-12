//! The shared harness of a check ported from the JavaScript host (decision 371): the Rust check's answer on a fixture tree, held to the
//! answer the JavaScript check gave on the same tree (recorded in `tests/fixtures/check/recorded/<case>.json` through the one bless of
//! [`crate::recorded::expect`]), and its run over this working tree, which must be sound ([`crate::recorded::live_tree_problems`]).
//! While a check's JavaScript module still exists, [`js_answer`] runs it live, so the parity is measured before the module is deleted.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, js_findings, live_base, node, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use serde_json::{Value, json};
use std::path::Path;

/// The options of a run of check `id` over `root` as app `app` (the app's `paddock.conformance.json` when it has one, as `./dev
/// conformance` reads it).
pub(crate) fn options(id: &str, root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::load(root, Some(app)).unwrap(),
        scope: None,
        only: Some(vec![id.to_string()]),
        files: None,
        today: "2026-12-11".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

/// The part of a report both hosts write.
pub(crate) fn shared_part(v: &Value) -> Value {
    json!({"app": v["app"], "checks": v["checks"], "findings": js_findings(&v["findings"]), "waived": v["waived"], "errors": v["errors"], "warnings": v["warnings"]})
}

/// The Rust check's answer over `root`.
pub(crate) fn rust_answer(id: &str, root: &Path, app: &str) -> Value {
    shared_part(&run_checks(&options(id, root, app), &registry()).unwrap().json())
}

const JS_RUN: &str = r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
const { runChecks } = await import(pathToFileURL(join(process.cwd(), 'conformance/src/runner.mjs')).href);
const r = await runChecks({ root: process.env.PORT_ROOT, app: process.env.PORT_APP, only: [process.env.PORT_ID], options: { baseRef: 'origin/main' } });
process.stdout.write(JSON.stringify(r));
"#;

/// The JavaScript check's answer over `root`, run live.
pub(crate) fn js_answer(id: &str, root: &Path, app: &str) -> Value {
    let out = node(
        JS_RUN,
        &[
            ("PORT_ROOT", root.display().to_string()),
            ("PORT_APP", app.to_string()),
            ("PORT_ID", id.to_string()),
        ],
    );
    shared_part(&serde_json::from_str(&out).unwrap())
}

/// Whether the JavaScript module of check `id` is still in the tree (`conformance/src/checks/<id>-*.mjs`) and node can run it.
pub(crate) fn js_module_present(id: &str) -> bool {
    let dir = repo_root().join("conformance/src/checks");
    let prefix = format!("{id}-");
    let present = std::fs::read_dir(dir)
        .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with(&prefix)))
        .unwrap_or(false);
    present && super::check::has_node()
}

/// Holds the Rust check `id` over the fixture tree `root` to the JavaScript answer recorded for `case`. While the JavaScript module
/// exists, its live answer must be the same first: that is the parity a port is measured by, and what a bless then records.
pub(crate) fn hold(case: &str, id: &str, root: &Path) {
    hold_as(case, id, root, "fixture");
}

/// [`hold`] for a check that runs only as app `app` (a Paddock-root check: `paddock`).
pub(crate) fn hold_as(case: &str, id: &str, root: &Path, app: &str) {
    let got = crate::recorded::scrub(rust_answer(id, root, app));
    if js_module_present(id) {
        let js = crate::recorded::scrub(js_answer(id, root, app));
        assert_eq!(
            got["findings"], js["findings"],
            "{id} on {case}: the Rust and JavaScript checks differ"
        );
        assert_eq!(got, js, "{id} on {case}: the Rust and JavaScript checks differ");
    }
    let want = crate::recorded::expect(case, &got);
    assert_eq!(got["findings"], want["findings"], "{id} on {case}");
    assert_eq!(got, want, "{id} on {case}");
}

/// The run of check `id` over this working tree is sound: it ran, looked, passed its control and found no error.
pub(crate) fn live_tree_sound(id: &str) {
    let root = repo_root();
    let id_owned = id.to_string();
    let r = paddock_testkit::guarded("a ported check over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            let opts = RunOptions {
                base_ref: Some(live_base(&root)),
                ..options(&id_owned, &root, "paddock")
            };
            run_checks_in(&tree, &opts, &registry()).unwrap()
        }
    });
    if !crate::recorded::assert_live_tree_sound(id, &r.json()) {
        return;
    }
    if js_module_present(id) {
        assert_eq!(
            shared_part(&r.json()),
            js_answer(id, &root, "paddock"),
            "{id} over this tree: the Rust and JavaScript checks differ"
        );
    }
}

/// The run of check `id` over this working tree for a check CI does not gate (`conformance.skip`, docs/gates.toml `not_gated`): the tree
/// may well hold findings, so soundness here is that the check ran to the end over what it read and passed its own control; while the
/// JavaScript module exists, its answer over the tree must be the same.
pub(crate) fn live_tree_runs(id: &str) {
    let root = repo_root();
    let id_owned = id.to_string();
    let r = paddock_testkit::guarded("a ported check over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            let opts = RunOptions {
                base_ref: Some(live_base(&root)),
                ..options(&id_owned, &root, "paddock")
            };
            run_checks_in(&tree, &opts, &registry()).unwrap()
        }
    });
    let json = r.json();
    let runs = json["runs"].as_array().unwrap();
    assert!(!runs.is_empty(), "{id}: the report has no run record");
    for run in runs {
        if run["notCheckedOut"].as_array().is_some_and(|a| !a.is_empty()) {
            paddock_testkit::not_measured::record(
                env!("CARGO_PKG_NAME"),
                &format!("{id}: a path of this commit is not checked out here (a sparse checkout)"),
                "run it in a full checkout",
            );
            return;
        }
        assert!(
            run["ran"] == true && run["completed"] == true && run["control"] == true,
            "{id}: did not run to the end: {run}"
        );
    }
    if js_module_present(id) {
        assert_eq!(
            shared_part(&json),
            js_answer(id, &root, "paddock"),
            "{id} over this tree: the Rust and JavaScript checks differ"
        );
    }
}

/// A scratch tree of `files`.
pub(crate) fn tree_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

/// `git args` in `root`, with a fixed identity; fails the test when git does.
pub(crate) fn git(root: &Path, args: &[&str]) {
    let out = paddock_dev::git_env::git()
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}
