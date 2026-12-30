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
        main_run: false,
    }
}

/// The part of a report both hosts write.
pub(crate) fn shared_part(v: &Value) -> Value {
    json!({"app": v["app"], "checks": v["checks"], "findings": js_findings(&v["findings"]), "waived": v["waived"], "errors": v["errors"], "warnings": v["warnings"]})
}

/// What a run is told besides its tree: whether it reads the dependency graph (`--no-graph`, C99) and its `--scope`.
#[derive(Clone, Copy, Default)]
pub(crate) struct Told<'a> {
    pub no_graph: bool,
    pub scope: Option<&'a str>,
}

impl Told<'_> {
    fn to_rust(self, mut o: RunOptions) -> RunOptions {
        if self.no_graph {
            o.config = o.config.without_graph();
        }
        o.scope = self.scope.map(str::to_string);
        o
    }

    fn to_js(self) -> Value {
        let mut o = json!({"baseRef": "origin/main"});
        if self.no_graph {
            o["graph"] = json!("skipped");
        }
        if let Some(scope) = self.scope {
            o["scope"] = json!(scope);
        }
        o
    }
}

/// The Rust check's answer over `root`.
pub(crate) fn rust_answer(id: &str, root: &Path, app: &str, told: Told) -> Value {
    shared_part(&run_checks(&told.to_rust(options(id, root, app)), &registry()).unwrap().json())
}

const JS_RUN: &str = r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
const { runChecks } = await import(pathToFileURL(join(process.cwd(), 'conformance/src/runner.mjs')).href);
const r = await runChecks({ root: process.env.PORT_ROOT, app: process.env.PORT_APP, only: [process.env.PORT_ID], options: JSON.parse(process.env.PORT_OPTIONS) });
process.stdout.write(JSON.stringify(r));
"#;

/// The JavaScript check's answer over `root`, run live.
pub(crate) fn js_answer(id: &str, root: &Path, app: &str, told: Told) -> Value {
    let out = node(
        JS_RUN,
        &[
            ("PORT_ROOT", root.display().to_string()),
            ("PORT_APP", app.to_string()),
            ("PORT_ID", id.to_string()),
            ("PORT_OPTIONS", told.to_js().to_string()),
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
    hold_told(case, id, root, Told::default());
}

/// [`hold`] for a run that is told more than its tree.
pub(crate) fn hold_told(case: &str, id: &str, root: &Path, told: Told) {
    let got = crate::recorded::scrub(rust_answer(id, root, "fixture", told));
    if js_module_present(id) {
        let js = crate::recorded::scrub(js_answer(id, root, "fixture", told));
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

/// A tree the check cannot look at (an unreadable file, text that does not parse): the port reports `not measured`, never a pass, and the
/// recorded JavaScript answer for the same tree (`recorded/<case>.json`, with its reason) shows what it said instead: a pass, an empty
/// list, a verdict on text it never saw, or a crash (ER-33).
#[cfg(unix)]
pub(crate) fn blind(case: &str, id: &str, root: &Path) {
    let recorded = crate::recorded::deliberate(case);
    assert!(
        recorded["reason"].as_str().is_some_and(|r| r.len() > 20),
        "{case}: the recorded difference needs its reason"
    );
    let js = &recorded["js"];
    assert!(
        js["checks"] == json!([id]),
        "{case}: the recorded JavaScript answer is of another check: {js}"
    );
    let report = run_checks(&options(id, root, "fixture"), &registry()).unwrap().json();
    let run = &report["runs"][0];
    assert_eq!(run["status"], "not measured", "{id} on {case}: {run}");
    assert_eq!(run["completed"], false, "{id} on {case}");
    assert!(
        run["precondition"]["detail"].as_str().unwrap().starts_with("not measured: "),
        "{id} on {case}: {run}"
    );
}

/// Makes `rel` of the tree unreadable (mode 000) and says whether it now is: a root user (a CI container) still reads it. The tree is a
/// temporary folder, removed by its guard.
#[cfg(unix)]
pub(crate) fn make_unreadable(root: &Path, rel: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.join(rel), std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::read(root.join(rel)).is_err()
}

/// Makes `rel` of the tree `root` unreadable; where the user can read it anyway (root in a CI container) the test is `not measured`
/// (rule 109), never a pass.
#[cfg(unix)]
macro_rules! unreadable_or_skip {
    ($root:expr, $rel:expr) => {
        if !$crate::ported::make_unreadable($root, $rel) {
            paddock_testkit::not_measured!("this user reads a mode 000 file (root), so the file cannot be made unreadable here");
        }
    };
}
#[cfg(unix)]
pub(crate) use unreadable_or_skip;

/// The run of check `id` over this working tree is sound: it ran, looked, passed its control and found no error.
pub(crate) fn live_tree_sound(id: &str) {
    live_tree_sound_told(id, Told::default());
}

/// [`live_tree_sound`] for a run that is told more than its tree.
pub(crate) fn live_tree_sound_told(id: &str, told: Told<'static>) {
    let root = repo_root();
    let id_owned = id.to_string();
    let r = paddock_testkit::guarded("a ported check over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            let opts = RunOptions {
                base_ref: Some(live_base(&root)),
                ..told.to_rust(options(&id_owned, &root, "paddock"))
            };
            run_checks_in(&tree, &opts, &registry()).unwrap()
        }
    });
    crate::recorded::assert_live_tree_sound(id, &r.json());
    if js_module_present(id) {
        assert_eq!(
            shared_part(&r.json()),
            js_answer(id, &root, "paddock", told),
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
