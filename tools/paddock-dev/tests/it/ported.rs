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
const r = await runChecks({ root: process.env.PORT_ROOT, app: process.env.PORT_APP, only: [process.env.PORT_ID], options: { baseRef: 'origin/main', paddock: process.env.PORT_PADDOCK || undefined, ...JSON.parse(process.env.PORT_OPTIONS || '{}') } });
process.stdout.write(JSON.stringify(r));
"#;

/// The JavaScript check's answer over `root`, run live.
pub(crate) fn js_answer(id: &str, root: &Path, app: &str) -> Value {
    js_answer_with(id, root, app, None)
}

/// [`js_answer`] with a Paddock checkout (`--paddock`), for a check that compares an app with it (C13).
pub(crate) fn js_answer_with(id: &str, root: &Path, app: &str, paddock: Option<&Path>) -> Value {
    js_answer_opts(id, root, app, paddock, &json!({}))
}

/// [`js_answer_with`] with more options of the JavaScript run (`{"graph": "off"}`, `{"scope": "apps/x"}`).
pub(crate) fn js_answer_opts(id: &str, root: &Path, app: &str, paddock: Option<&Path>, options: &Value) -> Value {
    let out = node(
        JS_RUN,
        &[
            ("PORT_ROOT", root.display().to_string()),
            ("PORT_APP", app.to_string()),
            ("PORT_ID", id.to_string()),
            ("PORT_PADDOCK", paddock.map(|p| p.display().to_string()).unwrap_or_default()),
            ("PORT_OPTIONS", options.to_string()),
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

/// The Rust check's answer over `root` with a Paddock checkout, as `./dev conformance --paddock <dir>` gives it.
pub(crate) fn rust_answer_with(id: &str, root: &Path, app: &str, paddock: &Path) -> Value {
    let mut opts = options(id, root, app);
    opts.config = opts.config.with("paddock", json!(paddock.display().to_string()));
    shared_part(&run_checks(&opts, &registry()).unwrap().json())
}

/// [`hold`] for a check that needs a Paddock checkout: both hosts get `paddock`.
pub(crate) fn hold_with(case: &str, id: &str, root: &Path, paddock: &Path) {
    let got = crate::recorded::scrub(rust_answer_with(id, root, "fixture", paddock));
    if js_module_present(id) {
        let js = crate::recorded::scrub(js_answer_with(id, root, "fixture", Some(paddock)));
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

/// Holds the Rust check `id` over the fixture tree `root` to the JavaScript answer recorded for `case`. While the JavaScript module
/// exists, its live answer must be the same first: that is the parity a port is measured by, and what a bless then records.
pub(crate) fn hold(case: &str, id: &str, root: &Path) {
    hold_as(case, id, root, "fixture");
}

/// [`hold`] with the run's app named (a check that reads only Paddock's own tree runs as `paddock`, as its JavaScript tests ran it).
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

/// [`hold_as`] with run settings both hosts take: `js` are the JavaScript run's options, `rust` the same settings as the Rust host's
/// config keys, and `scope` the run's `--scope`.
pub(crate) fn hold_set(case: &str, id: &str, root: &Path, js: &Value, rust: &[(&str, Value)], scope: Option<&str>) {
    let mut opts = options(id, root, "fixture");
    opts.scope = scope.map(str::to_string);
    for (k, v) in rust {
        opts.config = opts.config.clone().with(k, v.clone());
    }
    let got = crate::recorded::scrub(shared_part(&run_checks(&opts, &registry()).unwrap().json()));
    if js_module_present(id) {
        let mut js = js.clone();
        if let Some(s) = scope {
            js["scope"] = json!(s);
        }
        let js = crate::recorded::scrub(js_answer_opts(id, root, "fixture", None, &js));
        assert_eq!(
            got["findings"], js["findings"],
            "{id} on {case}: the Rust and JavaScript checks differ"
        );
        assert_eq!(got, js, "{id} on {case}: the Rust and JavaScript checks differ");
    }
    let want = crate::recorded::expect(case, &got);
    assert_eq!(got, want, "{id} on {case}");
}

/// A tree the check cannot look at (an unreadable file, text that does not parse), made by the caller at `root`: the port reports
/// `not measured`, never a pass, and the recorded JavaScript answer for the same tree (`recorded/<case>.json`, with its reason) shows what it said instead: a pass, an empty
/// list, a verdict on text it never saw, or a crash (ER-33).
#[cfg(unix)]
pub(crate) fn blind_at(case: &str, id: &str, root: &Path) {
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
    crate::recorded::assert_live_tree_sound(id, &r.json());
    if js_module_present(id) {
        assert_eq!(
            shared_part(&r.json()),
            js_answer(id, &root, "paddock"),
            "{id} over this tree: the Rust and JavaScript checks differ"
        );
    }
}

/// The run of check `id` over `rel` of this working tree as app `app` (`""` and `paddock` for the root) for a check whose findings on
/// the real tree are expected (a check the contract skips, or one that runs only on the apps): it ran, looked, passed its control and
/// met its precondition, and while the JavaScript module exists, its answer is the JavaScript one. Unlike [`live_tree_sound`] it does
/// not ask for zero errors.
pub(crate) fn live_tree_runs(id: &str, rel: &str, app: &str) {
    live_tree_runs_with(id, rel, app, &[]);
}

/// [`live_tree_runs`] with `config` set on the check's run (C99 runs its scans with the graph off: see its test).
pub(crate) fn live_tree_runs_with(id: &str, rel: &str, app: &str, config: &[(&str, Value)]) {
    let root = repo_root().join(rel);
    let config: Vec<(String, Value)> = config.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    let id_owned = id.to_string();
    let app_owned = app.to_string();
    let r = paddock_testkit::guarded("a ported check over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            let mut opts = RunOptions {
                base_ref: Some(live_base(&repo_root())),
                ..options(&id_owned, &root, &app_owned)
            };
            for (k, v) in config {
                opts.config = opts.config.with(&k, v);
            }
            run_checks_in(&tree, &opts, &registry()).unwrap()
        }
    });
    let report = r.json();
    let without_errors = json!({"errors": 0, "findings": [], "runs": report["runs"]});
    let problems = crate::recorded::live_tree_problems(&without_errors);
    assert!(problems.is_empty(), "{id} over {rel} as {app}: the run is not sound: {problems:?}");
    if js_module_present(id) {
        assert_eq!(
            shared_part(&report),
            js_answer(id, &root, app),
            "{id} over {rel} as {app}: the Rust and JavaScript checks differ"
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

/// A deliberate difference from the JavaScript check (ER-33, the coordinator's change to the port method after batch 3): a listed file the
/// check cannot read. `reason` says what the JavaScript check did (it passed over the file, or crashed); the port reports "not measured".
/// The tree is `files` with `unreadable` made unreadable (mode 000), so the test skips itself where the file system lets the owner read
/// it anyway (a root user). The Rust answer is recorded under `case` as the deliberate difference; there is no live JavaScript run, since
/// the point is that the two differ.
#[cfg(unix)]
pub(crate) fn blind(case: &str, id: &str, files: &[(&str, &str)], unreadable: &str, reason: &str) {
    blind_in(case, id, &tree_of(files), unreadable, reason, None);
}

/// [`blind`] run as `app` (a check that reads only Paddock's own tree).
#[cfg(unix)]
pub(crate) fn blind_as(case: &str, id: &str, files: &[(&str, &str)], unreadable: &str, reason: &str, app: &str) {
    blind_with(case, id, &tree_of(files), unreadable, reason, None, app);
}

/// [`blind`] over a tree already made, with a Paddock checkout when the check needs one (C13).
#[cfg(unix)]
pub(crate) fn blind_in(case: &str, id: &str, d: &tempfile::TempDir, unreadable: &str, reason: &str, paddock: Option<&Path>) {
    blind_with(case, id, d, unreadable, reason, paddock, "fixture");
}

#[cfg(unix)]
fn blind_with(case: &str, id: &str, d: &tempfile::TempDir, unreadable: &str, reason: &str, paddock: Option<&Path>, app: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = d.path().join(unreadable);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&path).is_ok() {
        eprintln!("{case}: this user reads a mode 000 file, so the blind case cannot be made here");
        return;
    }
    let mut opts = options(id, d.path(), app);
    if let Some(p) = paddock {
        opts.config = opts.config.with("paddock", json!(p.display().to_string()));
    }
    let report = run_checks(&opts, &registry()).unwrap().json();
    let measured = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["check"] == id && f["outcome"] == "not-measured");
    assert!(
        measured,
        "{id} on {case} ({reason}): a file it cannot read must make the run not measured, got {report}"
    );
    let got = crate::recorded::scrub(shared_part(&report));
    let want = crate::recorded::expect(case, &got);
    assert_eq!(got, want, "{id} on {case}");
}
