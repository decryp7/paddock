//! The recorded answers of the planner (`./dev plan`: the graph planner, through `plan::planned`) on the fixture repository: the one reference of what it must answer.
//!
//! - `recorded_*`: cases in `tests/golden/cases.json` run on the fixture repository in `tests/golden/fixture` (built in a scratch
//!   folder with two commits, tagged `fixture-base` and `fixture-head`, and one commit per folder of `tests/golden/steps` on a
//!   side branch, tagged `step-<folder>`: the `.gitea` and shared-script edits); the answers are in `tests/golden/expected/`.
//!   They were first recorded from `scripts/affected.mjs` (retired 2026-11-18, ADR 0022 R4); the planner itself now writes them:
//!   a changed answer is a reviewed edit made with `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(golden::)'`, never by hand and never in CI.
//! - `recorded_command_line_*`: the same for the command line (`--ci`, the argument forms) in
//!   `tests/golden/ci-cases.json`, recorded into `tests/golden/expected/cli/`.
//! - `the_ci_jobs_table_*`: `plan_gitea::CI_JOBS` against `tests/golden/ci-jobs.json`.
//! - The narrowing tests: edits to a copy of this repository, answered by the planner alone, with positive controls.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{Request, planned, planned_on_graph, read_graph};
use paddock_repo_graph::GitHistory;
use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// `why` lists reasons in the order the script visited its sets; the closure here is sorted, so compare them as sets.
fn canonical(mut v: Value) -> Value {
    if let Some(why) = v.get_mut("why").and_then(Value::as_object_mut) {
        for reasons in why.values_mut() {
            if let Some(list) = reasons.as_array_mut() {
                list.sort_by_key(|r| r.as_str().unwrap_or_default().to_string());
            }
        }
    }
    v
}

/// Whether `PADDOCK_GOLDEN_BLESS=1` asks the recorded tests to rewrite their files from what the planner answers now.
pub(crate) fn bless() -> bool {
    bless_allowed(|k| std::env::var(k).ok())
}

/// The rule behind [`bless`], over an injectable environment: blessing is on only when asked for, and never in CI (a run that rewrites
/// its own reference would pass whatever the planner answered).
fn bless_allowed(env: impl Fn(&str) -> Option<String>) -> bool {
    let asked = env("PADDOCK_GOLDEN_BLESS").is_some_and(|v| v == "1");
    let ci = ["CI", "GITHUB_ACTIONS"].iter().any(|k| env(k).is_some_and(|v| v == "true"));
    assert!(
        !(asked && ci),
        "PADDOCK_GOLDEN_BLESS=1 is refused in CI: bless on a workstation, review the diff and commit it"
    );
    asked
}

#[test]
fn blessing_is_refused_in_ci_and_off_unless_asked_for() {
    let env =
        |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    assert!(bless_allowed(env(&[("PADDOCK_GOLDEN_BLESS", "1")])), "asked for, on a workstation");
    assert!(!bless_allowed(env(&[])), "not asked for");
    assert!(!bless_allowed(env(&[("CI", "true")])), "CI alone blesses nothing");
    let refused = std::panic::catch_unwind(|| bless_allowed(env(&[("PADDOCK_GOLDEN_BLESS", "1"), ("GITHUB_ACTIONS", "true")])));
    assert!(refused.is_err(), "asked for in CI is refused");
}

/// The kind of a planner error (its variant), recorded instead of a bare `true` so a different failure is a changed answer.
fn error_kind(e: &impl std::fmt::Debug) -> String {
    let d = format!("{e:?}");
    d.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_string()
}

/// What a recorded file says on a mismatch: the one command that rewrites it, to review as a diff.
const REGENERATE: &str = "to accept the planner's new answer, review it, then run `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(golden::)'` and commit the changed files under tools/paddock-dev/tests/golden";

/// Writes `value` as the recorded files are written (one space per level, a final newline).
pub(crate) fn record(path: &Path, value: &Value) {
    // serde_json indents by two spaces; the recorded files use one (structural indentation only: a string never breaks a line).
    let mut out: String = serde_json::to_string_pretty(value)
        .unwrap()
        .lines()
        .map(|l| {
            let indent = l.len() - l.trim_start().len();
            format!("{}{}\n", " ".repeat(indent / 2), l.trim_start())
        })
        .collect();
    if out.is_empty() {
        out.push('\n');
    }
    std::fs::write(path, out).unwrap();
}

// ---------------------------------------------------------------------------------------------------------------------
// Recorded cases

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// A lockfile stored in the fixture as `package-lock.fixture.json`, so the repository's own "one lockfile" check ignores it.
fn placed_name(name: &str) -> &str {
    if name == "package-lock.fixture.json" {
        "package-lock.json"
    } else {
        name
    }
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(placed_name(&entry.file_name().to_string_lossy()));
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn files_below(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if paddock_testkit::path::is_dir(&path) {
            files_below(&path, base, out);
        } else {
            out.push(path.strip_prefix(base).unwrap().to_path_buf());
        }
    }
}

pub(crate) fn git(dir: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?}");
}

/// The fixture repository: the overlay over the fixture is commit `fixture-base`, the fixture alone (overlay-only files removed) is `fixture-head`.
pub(crate) fn fixture_repo() -> (tempfile::TempDir, PathBuf) {
    // Built once per machine and recipe (rule 102, ER-20): the recipe is this file and every file the repository is made of.
    let mut recipe = String::from(include_str!("golden.rs"));
    let mut files = Vec::new();
    for sub in ["fixture", "base-overlay", "steps"] {
        files_below(&golden_dir().join(sub), &golden_dir(), &mut files);
    }
    files.sort();
    for f in &files {
        recipe.push_str(&format!("\n{}\n", f.display()));
        recipe.push_str(&String::from_utf8_lossy(&std::fs::read(golden_dir().join(f)).unwrap()));
    }
    let t = paddock_testkit::git_fixture::template("golden-fixture-repo", &recipe, |b, _| {
        let root = paddock_env::winpath::real(b).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&root);
        copy_tree(&golden_dir().join("fixture"), &root);
        copy_tree(&golden_dir().join("base-overlay"), &root);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "base"]);
        git(&root, &["tag", "fixture-base"]);
        copy_tree(&golden_dir().join("fixture"), &root);
        let mut overlay = Vec::new();
        files_below(&golden_dir().join("base-overlay"), &golden_dir().join("base-overlay"), &mut overlay);
        for rel in overlay
            .into_iter()
            .filter(|r| !golden_dir().join("fixture").join(r).try_exists().unwrap())
        {
            std::fs::remove_file(root.join(rel)).unwrap(); // overlay-only files carry no renamed names
        }
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "head"]);
        git(&root, &["tag", "fixture-head"]);
        // The steps: one commit each on a side branch, so `main` and HEAD stay at `fixture-head` for the command line cases.
        git(&root, &["checkout", "-q", "-b", "steps"]);
        let mut steps: Vec<PathBuf> = std::fs::read_dir(golden_dir().join("steps"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        steps.sort();
        for step in steps {
            copy_tree(&step, &root);
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-q", "-m", "step"]);
            git(&root, &["tag", &format!("step-{}", step.file_name().unwrap().to_string_lossy())]);
        }
        git(&root, &["checkout", "-q", "main"]);
    });
    let dir = tempfile::tempdir().unwrap();
    paddock_testkit::git_fixture::copy_tree(&t, dir.path());
    let root = paddock_env::winpath::real(dir.path()).unwrap();
    (dir, root)
}

/// Files mode compares HEAD with the working tree and refuses a committed workflow, action or traced script (its reach is read from a
/// change of its text). A case that names one models a change of it: the file is made dirty with one appended line (created when the
/// fixture has none) for the plan, and restored when the guard drops.
pub(crate) struct Touched(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Touched {
    pub(crate) fn new(root: &Path, files: &[String]) -> Touched {
        let saved = files
            .iter()
            .filter(|f| paddock_dev::plan_gitea::needs_a_commit_range(f))
            .map(|f| {
                let path = root.join(f);
                let before = std::fs::read(&path).ok();
                let mut after = before.clone().unwrap_or_default();
                after.extend_from_slice(b"\n");
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, after).unwrap();
                (path, before)
            })
            .collect();
        Touched(saved)
    }
}

impl Drop for Touched {
    fn drop(&mut self) {
        for (path, before) in self.0.drain(..) {
            match before {
                Some(bytes) => std::fs::write(path, bytes).unwrap(),
                None => std::fs::remove_file(path).unwrap(),
            }
        }
    }
}

#[test]
fn graph_recorded_plans_match_the_planners_answers_on_the_fixture_repository() {
    let (_keep, root) = fixture_repo();
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(golden_dir().join("cases.json")).unwrap()).unwrap();
    assert!(cases.len() >= 20, "the recorded cases");
    let history = GitHistory::new(&root);
    let mut failures = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let req = Request {
            files: case["files"]
                .as_array()
                .map(|f| f.iter().map(|x| x.as_str().unwrap().to_string()).collect())
                .unwrap_or_default(),
            all: case["all"].as_bool().unwrap_or(false),
            explain: true,
            root: None,
            base: case["base"].as_str().map(String::from),
            head: case["head"].as_str().unwrap_or("HEAD").to_string(),
        };
        let expected: Value =
            serde_json::from_str(&std::fs::read_to_string(golden_dir().join("expected").join(format!("{name}.json"))).unwrap()).unwrap();
        let touched = Touched::new(&root, &req.files);
        // per-item: each recorded case is its own request (a base range, a dirty tree, an error), the golden answers are per case
        let got = planned(&root, &history, &req);
        drop(touched);
        if bless() {
            let recorded = match &got {
                Ok(plan) => plan.clone(),
                Err(e) => json!({"error": true, "kind": error_kind(e)}),
            };
            record(&golden_dir().join("expected").join(format!("{name}.json")), &recorded);
            continue;
        }
        let ok = match (&got, expected.get("error").is_some()) {
            (Err(e), true) => expected["kind"].as_str().is_none_or(|k| k == error_kind(e)),
            (Ok(plan), false) => canonical(plan.clone()) == canonical(expected.clone()),
            _ => false,
        };
        if !ok {
            failures.push(format!("{name}: expected {expected}, got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}\n{REGENERATE}", failures.join("\n"));
}

/// An uncommitted edit of one ci.yml job (files mode, the working tree) has the plan of the same edit committed (a range), and it is
/// narrowed: the live narrowing tests plan commits only. Once committed, files mode refuses the file.
#[test]
fn graph_an_uncommitted_job_edit_has_the_plan_of_the_committed_one() {
    let (_keep, root) = fixture_repo();
    let history = GitHistory::new(&root);
    let ci = ".gitea/workflows/ci.yml";
    let req = |files: &[&str], base: Option<&str>| Request {
        files: files.iter().map(|f| f.to_string()).collect(),
        all: false,
        explain: true,
        root: None,
        base: base.map(String::from),
        head: "HEAD".into(),
    };
    let text = std::fs::read_to_string(root.join(ci)).unwrap();
    std::fs::write(root.join(ci), touched(&text, ci, Some("crates"))).unwrap();
    let dirty = canonical(planned(&root, &history, &req(&[ci], None)).unwrap());
    assert_eq!(dirty["all"], false, "{dirty}");
    assert_eq!(
        (&dirty["crates"], &dirty["tools"]),
        (&json!(true), &json!(false)),
        "only the edited job: {dirty}"
    );
    git(&root, &["commit", "-qam", "the same edit"]);
    let committed = canonical(planned(&root, &history, &req(&[], Some("HEAD~1"))).unwrap());
    assert_eq!(dirty, committed);
    let refused = planned(&root, &history, &req(&[ci], None)).unwrap_err();
    assert_eq!(error_kind(&refused), "CommittedPath", "{refused}");
}

/// User decision 178: every reader of a plan goes through `plan::planned`, which answers with the graph planner (`planner: "graph"`).
#[test]
fn graph_planned_answers_with_the_graph_planner_for_every_request_shape() {
    let (_keep, root) = fixture_repo();
    let history = GitHistory::new(&root);
    let req = |files: &[&str], all: bool, base: Option<&str>| Request {
        files: files.iter().map(|f| f.to_string()).collect(),
        all,
        explain: true,
        root: None,
        base: base.map(String::from),
        head: "HEAD".into(),
    };
    let graph = read_graph(&root, &history).unwrap();
    for r in [
        req(&["crates/a/src/lib.rs"], false, None),
        req(&[], true, None),
        req(&[], false, Some("fixture-base")),
    ] {
        let plan = planned_on_graph(&root, &history, &r, &graph).unwrap();
        assert_eq!(plan["planner"], "graph", "{:?}", r.files);
    }
}

#[test]
fn the_recorded_cases_cover_what_the_review_asked_for() {
    let text = std::fs::read_to_string(golden_dir().join("cases.json")).unwrap();
    for needle in [
        "tsconfig",
        "angular-json",
        "frontend-dist",
        "app-cargo-lock",
        "deletion",
        "unknown-base",
        "everything",
        "gitea-ci-yml-one-job",
        "gitea-shared-action",
        "gitea-helper-script",
        "gitea-reusable-workflow",
        "gitea-action-named-only-in-a-comment",
        "gitea-ci-yml-header",
    ] {
        assert!(text.contains(needle), "no recorded case for {needle}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The command line: `dev plan` against the recorded answers

/// What a caller of the planner sees of one run, with commit ids masked (they differ per run). Its shape is the one the first recording (made with `scripts/affected.mjs`) used.
fn run_cli(program: &mut TestCommand, root: &Path, case: &Value) -> Value {
    let dir = tempfile::tempdir().unwrap();
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let head = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "fixture-head"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    // The planner reads the workflow's environment; everything else (PATH, RUSTUP_HOME, SystemRoot, ...) stays as the runner has it.
    program.current_dir(root);
    for (k, _) in paddock_dev::process_env::vars() {
        if k.starts_with("GITHUB_")
            || k.starts_with("PLAN_")
            || ["EVENT", "REF", "BEFORE", "SHA", "BASE_REF", "INPUT_APP"].contains(&k.as_str())
        {
            program.env_remove(k);
        }
    }
    program
        .env("GITHUB_OUTPUT", dir.path().join("out"))
        .env("GITHUB_STEP_SUMMARY", dir.path().join("summary"))
        .env("GITHUB_SERVER_URL", paddock_testkit::ci_server::url());
    for (k, v) in case["env"].as_object().unwrap() {
        let v = v.as_str().unwrap();
        program.env(k, if v == "__HEAD__" { head.as_str() } else { v });
    }
    let args: Vec<&str> = case["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    let out = program.args(&args).output().unwrap();
    let mask = |t: String| -> String {
        let re = regex::Regex::new(r"\b[0-9a-f]{40}\b").unwrap();
        re.replace_all(&t, "<sha>").to_string()
    };
    let read = |f: &str| {
        std::fs::read_to_string(dir.path().join(f))
            .ok()
            .map(|t| Value::String(mask(t)))
            .unwrap_or(Value::Null)
    };
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let logs_to_stdout = args.contains(&"--ci") && !args.contains(&"--app");
    let answer = if stdout.trim_start().starts_with('{') {
        canonical(serde_json::from_str(&stdout).unwrap())
    } else {
        Value::String(mask(stdout.trim().to_string()))
    };
    let first_error_line = String::from_utf8_lossy(&out.stderr)
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches("error: ")
        .to_string();
    json!({
        "code": out.status.code(),
        "stdout": if logs_to_stdout { Value::Null } else { answer },
        "outputs": read("out"),
        "summary": read("summary"),
        "error": if out.status.success() { Value::Null } else { Value::String(first_error_line) },
    })
}

fn cli_cases() -> Vec<Value> {
    serde_json::from_str(&std::fs::read_to_string(golden_dir().join("ci-cases.json")).unwrap()).unwrap()
}

/// The fixture repository with `origin/main` at `fixture-base`, as the recording leaves it.
fn fixture_with_origin() -> (tempfile::TempDir, PathBuf) {
    let (keep, root) = fixture_repo();
    git(&root, &["update-ref", "refs/remotes/origin/main", "fixture-base"]);
    (keep, root)
}

#[test]
fn recorded_command_line_cases_match_the_planners_answers_on_the_fixture_repository() {
    let (_keep, shared_root) = fixture_with_origin();
    let mut failures = Vec::new();
    let cases = cli_cases();
    assert!(cases.len() >= 25, "the recorded command line cases");
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        // A case with an `edit` ({path: text}) runs on its own copy of the fixture with one more commit that writes those files, the
        // change of a member's branch.
        let own = case.get("edit").and_then(Value::as_object).map(|edit| {
            let (keep, root) = fixture_with_origin();
            for (path, text) in edit {
                std::fs::write(root.join(path), text.as_str().unwrap()).unwrap();
            }
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-q", "-m", "member"]);
            (keep, root)
        });
        let root = own.as_ref().map_or(&shared_root, |(_, r)| r);
        let recorded = std::fs::read_to_string(golden_dir().join("expected/cli").join(format!("{name}.json"))).ok();
        let mut program = crate::dev_bin::command();
        program.arg("plan");
        let got = run_cli(&mut program, root, case);
        if bless() {
            record(&golden_dir().join("expected/cli").join(format!("{name}.json")), &got);
            continue;
        }
        let expected: Option<Value> = recorded.map(|t| serde_json::from_str(&t).unwrap());
        if expected.as_ref() != Some(&got) {
            failures.push(format!("{name}:\n  expected {expected:?}\n  got      {got}"));
        }
    }
    assert!(failures.is_empty(), "{}\n{REGENERATE}", failures.join("\n"));
}

/// The `crates_filter` and `paddock_dev_filter` lines `./dev plan --ci` wrote for `event` with `base`, on the fixture after one more
/// commit that touches only the leaf crate `crates/b`.
fn package_filters(event: &str, base: &str, app: Option<&str>) -> (String, String, String) {
    package_filters_with(event, base, app, None)
}

/// [`package_filters`] with a `landing_base` input.
fn package_filters_with(event: &str, base: &str, app: Option<&str>, landing_base: Option<&str>) -> (String, String, String) {
    let (_keep, root) = fixture_with_origin();
    std::fs::write(root.join("crates/b/src/lib.rs"), "// a member's one change\npub fn b() {}\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "member"]);
    let mut env = serde_json::Map::new();
    env.insert("GITHUB_EVENT_NAME".into(), json!(event));
    // A push is a push to main (the ref ci.yml's reuse and full-run rules read); the others run on a branch.
    env.insert(
        "GITHUB_REF".into(),
        json!(if event == "push" { "refs/heads/main" } else { "refs/heads/topic" }),
    );
    if !base.is_empty() {
        env.insert("PLAN_BASE".into(), json!(base));
    }
    if let Some(app) = app {
        env.insert("PLAN_APP".into(), json!(app));
    }
    if let Some(b) = landing_base {
        env.insert("PLAN_LANDING_BASE".into(), json!(b));
    }
    let mut program = crate::dev_bin::command();
    program.arg("plan");
    let got = run_cli(&mut program, &root, &json!({"args": ["--ci"], "env": env}));
    assert_eq!(got["code"], 0, "{got}");
    let out = got["outputs"].as_str().unwrap_or_default().to_string();
    let line = |k: &str| out.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(str::to_string);
    (
        line("crates_filter").expect("the output crates_filter is always written"),
        line("paddock_dev_filter").expect("the output paddock_dev_filter is always written"),
        out,
    )
}

/// D-member (2026-11-21): a member run (a dispatch with a base) narrows nextest to the packages the change reaches; every full run
/// (a push to main, a tag, the nightly, a manual run with no base, an app's gates) tests the whole workspace.
#[test]
fn a_member_run_narrows_nextest_to_the_reached_packages_and_a_full_run_never_does() {
    let (crates, _, out) = package_filters("workflow_dispatch", "fixture-head", None);
    assert_eq!(crates, "package(=fx-b)", "{out}");
    // Positive control: the same change, the full runs. A missing narrowing would show here as the filter on a run that must be whole.
    // A landing run narrows nothing either: it plans the diff but tests the whole of what it reaches.
    let (crates, paddock_dev, out) = package_filters_with("workflow_dispatch", "", None, Some("fixture-head"));
    assert_eq!((crates.as_str(), paddock_dev.as_str()), ("", ""), "landing: {out}");
    for (event, base, app) in [
        ("push", "", None),
        ("schedule", "", None),
        ("workflow_dispatch", "", None),
        ("workflow_dispatch", "fixture-head", Some("x")),
    ] {
        let (crates, paddock_dev, out) = package_filters(event, base, app);
        assert_eq!((crates.as_str(), paddock_dev.as_str()), ("", ""), "{event} {base:?} {app:?}: {out}");
    }
}

/// The scope declaration `./dev plan --ci` printed (ADR 0113) for the given workflow environment, and its `GITHUB_OUTPUT`, on the
/// fixture repository.
fn declared_scope(env: &[(&str, &str)]) -> (paddock_dev::run_scope::Declared, String) {
    let (declared, out, _) = declared_scope_log(env);
    (declared, out)
}

/// [`declared_scope`] with the whole log of the plan as a third value.
fn declared_scope_log(env: &[(&str, &str)]) -> (paddock_dev::run_scope::Declared, String, String) {
    let (_keep, root) = fixture_with_origin();
    declared_scope_log_in(&root, env)
}

/// [`declared_scope_log`] in the repository at `root`.
fn declared_scope_log_in(root: &std::path::Path, env: &[(&str, &str)]) -> (paddock_dev::run_scope::Declared, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut program = crate::dev_bin::command();
    program.arg("plan").current_dir(root);
    for (k, _) in paddock_dev::process_env::vars() {
        if k.starts_with("GITHUB_") || k.starts_with("PLAN_") {
            program.env_remove(k);
        }
    }
    program
        .env("GITHUB_OUTPUT", dir.path().join("out"))
        .env("GITHUB_STEP_SUMMARY", dir.path().join("summary"))
        .env("GITHUB_SERVER_URL", paddock_testkit::ci_server::url());
    for (k, v) in env {
        program.env(k, v);
    }
    let out = program.arg("--ci").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let declared = paddock_dev::run_scope::read(&log)
        .unwrap_or_else(|| panic!("no `plan scope:` line in the log of {env:?}:\n{log}"))
        .unwrap();
    (declared, std::fs::read_to_string(dir.path().join("out")).unwrap_or_default(), log)
}

/// A full run by day tests on Windows only what the contract's `fullRun` asks for, says so in its scope line, and its commit gives the same
/// answer to the check before a tag (roadmap 2074). The scheduled nightly tests everything.
#[test]
fn a_full_run_by_day_leaves_out_on_windows_what_the_contract_says_and_the_nightly_nothing() {
    let (_keep, root) = fixture_with_origin();
    let tool = root.join("tools/paddock-dev");
    std::fs::create_dir_all(tool.join("src")).unwrap();
    let write = |file: &str, text: &str| std::fs::write(tool.join(file), text).unwrap();
    write(
        "Cargo.toml",
        "[package]\nname = \"paddock-dev\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n",
    );
    write("src/lib.rs", "mod pure;\nmod runs;\nmod system;\n");
    write("src/pure.rs", "pub fn a() {}\n");
    write("src/runs.rs", "pub fn b() {}\n");
    write("src/system.rs", "#[cfg(windows)]\npub fn c() {}\n");
    // As the real one: the tests of the Windows set-up program, in a workflow of their own.
    let ci = root.join(".gitea/workflows/ci.yml");
    let set_up = "  setup-windows-tests:\n    needs: [plan]\n    if: ${{ needs.plan.outputs.crates == 'true' && contains(fromJSON(needs.plan.outputs.setup_windows_legs || '[]'), 'windows-latest') }}\n    uses: ./.gitea/workflows/setup-windows-tests.yml\n";
    let text = std::fs::read_to_string(&ci).unwrap();
    std::fs::write(&ci, format!("{}\n{set_up}", text.trim_end())).unwrap();
    let contract = |add: &str| {
        let full = format!(r#"{{"os": "windows-latest", "add": [{add}], "reason": "no system in them"}}"#);
        write("paddock.ci.json", &format!(r#"{{"hostTests": {{"fullRun": {full}}}}}"#));
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "chore: the contract"]);
    };
    contract(r#""runs::""#);
    let by_day = "test(/^(?:runs::|system::)/)";
    let plan = |event: &'static str| {
        let mut env = vec![("GITHUB_REF", "refs/heads/topic"), ("PLAN_FULL_OS", "true")];
        env.extend((!event.is_empty()).then_some(("GITHUB_EVENT_NAME", event)));
        let (declared, out, log) = declared_scope_log_in(&root, &env);
        let legs: Vec<Value> = serde_json::from_str(output_line(&out, "paddock_dev_legs").unwrap()).unwrap();
        let of = |os: &str| -> BTreeSet<String> {
            let mine = legs.iter().filter(|l| l["os"] == os);
            mine.map(|l| l["test_filter"].as_str().unwrap().to_string()).collect()
        };
        let all = BTreeSet::from([String::new()]);
        assert_eq!((of("ubuntu-latest"), of("macos-latest")), (all.clone(), all), "{event}: {out}");
        (declared, of("windows-latest"), log)
    };
    // An event that nobody gave is not the nightly.
    for (event, said) in [("workflow_dispatch", "workflow_dispatch"), ("", "an event that is not known")] {
        // per-item: each event is a run of its own
        let (declared, windows, log) = plan(event);
        assert_eq!(windows, BTreeSet::from([by_day.to_string()]), "{log}");
        assert!(!declared.ran.os_full, "{}", declared.line());
        let [part] = declared.parts.as_slice() else {
            panic!("{}", declared.line())
        };
        assert_eq!(
            (part.job.as_str(), part.os.as_str(), part.tested.as_str()),
            ("paddock-dev", "windows-latest", by_day)
        );
        assert_eq!(part.left_out, ["pure::"]);
        let line = format!(
            "paddock-dev on windows-latest: 1 groups of tests stay out of this full run; the next nightly tests them ({said} is not the scheduled nightly): pure::"
        );
        assert!(log.contains(&line), "{log}");
        assert_eq!(declared.complete(), Ok(()), "a landing may rest on it");
        let at = |rev: &str| paddock_dev::plan_cmd::parts_at(&root, rev);
        assert_eq!(at("HEAD").unwrap(), declared.parts);
        assert_eq!(declared.complete_for_tag(&|| at("HEAD")), Ok(()));
        assert_eq!(at("HEAD~1").unwrap(), [], "a commit without the field allows nothing");
        assert!(at("no-such-commit").is_err());
    }
    let by_hand = [("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PLAN_FULL_OS", "true")];
    let summary = plan_ci_in(&root, &by_hand).1;
    assert!(
        summary.contains("\npaddock-dev on windows-latest: 1 groups of tests stay out of this full run"),
        "{summary}"
    );
    let (night, windows, _) = plan("schedule");
    assert_eq!(windows, BTreeSet::from([String::new()]));
    assert!(night.ran.os_full && night.parts.is_empty(), "{}", night.line());
    // With one group more in the contract the older run isn't enough any more.
    let (old, ..) = plan("workflow_dispatch");
    contract(r#""runs::", "pure::""#);
    let now = || paddock_dev::plan_cmd::parts_at(&root, "HEAD");
    assert!(old.complete_for_tag(&now).unwrap_err().contains("is not what its commit allows"));
}

/// The plan job saves the very line it logs: when the server loses or cuts its log, the verdict reads the run's scope from this record.
#[test]
fn ci_plan_saves_the_scope_line_that_it_logs() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("record.json");
    let (_, _, log) = declared_scope_log(&[
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_REF", "refs/heads/main"),
        ("PLAN_RECORD_FILE", file.to_str().unwrap()),
    ]);
    let record: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("the plan saved its record")).unwrap();
    let saved = record["scope"].as_str().unwrap();
    assert!(saved.starts_with("plan scope: "), "{saved}");
    assert!(log.lines().any(|l| l == saved), "the log has another line than {saved}:\n{log}");
}

/// ER-14: a push plan that was given no `GITHUB_SERVER_URL` would read the real CI server (and, with Gitea down, hold 300 s). Under a
/// test the planner refuses it at once and says how to fix the test; the same plan on the stand-in is the positive control that the
/// refusal is the server's and not another failure.
#[test]
fn a_push_plan_with_no_server_refuses_the_real_one_and_the_stand_in_is_read() {
    let run = |server: Option<&str>| {
        let (_keep, root) = fixture_with_origin();
        let dir = tempfile::tempdir().unwrap();
        let mut program = crate::dev_bin::command();
        program.arg("plan").current_dir(&root);
        for (k, _) in paddock_dev::process_env::vars() {
            if k.starts_with("GITHUB_") || k.starts_with("PLAN_") {
                program.env_remove(k);
            }
        }
        program
            .env("GITHUB_OUTPUT", dir.path().join("out"))
            .env("GITHUB_STEP_SUMMARY", dir.path().join("summary"))
            .env("GITHUB_EVENT_NAME", "push")
            .env("GITHUB_REF", "refs/heads/main");
        if let Some(url) = server {
            program.env("GITHUB_SERVER_URL", url);
        }
        let out = program.arg("--ci").output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let refused = run(None);
    assert!(refused.contains("a test reached the real CI server"), "{refused}");
    assert!(refused.contains("paddock_testkit::ci_server::url()"), "{refused}");
    let stand_in = run(Some(paddock_testkit::ci_server::url()));
    assert!(!stand_in.contains("a test reached the real CI server"), "{stand_in}");
}

/// ADR 0113: what a ci.yml plan declares for each kind of run, read back by the one reader. A push to main, a full dispatch
/// and a tag are complete; every smaller scope is not, each
/// missing one dimension (positive controls: the same tree).
#[test]
fn ci_plan_declares_a_scope_that_is_complete_only_when_it_covers_a_push_to_main() {
    let push = [("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/heads/main")];
    let dispatch = |extra: &[(&'static str, &'static str)]| {
        let mut e = vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("GITHUB_REF", "refs/heads/topic")];
        e.extend_from_slice(extra);
        declared_scope(&e).0
    };
    // Complete: a push to main, a full dispatch, a tag.
    let main = declared_scope(&push).0;
    assert_eq!(main.complete(), Ok(()), "{}", main.line());
    assert_eq!(dispatch(&[]).complete(), Ok(()), "a landing's full dispatch");
    let tag = declared_scope(&[("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/tags/v1.0.0")]).0;
    assert_eq!(tag.complete(), Ok(()));
    // No browser engine: no app has browser tests of its pages (decision 938).
    assert!(tag.ran.engines.is_empty(), "{}", tag.line());
    // One app (and its legs) missing: a dispatch with `app` is that app only.
    let app_only = dispatch(&[("PLAN_APP", "x")]);
    assert!(app_only.complete().unwrap_err().contains("apps "), "{}", app_only.line());
    // A member run (a base) covers less than the whole tree.
    let member = dispatch(&[("PLAN_BASE", "fixture-head")]);
    assert!(member.complete().is_err(), "{}", member.line());
    // A landing run (ADR 0117 WP-8): the branch's diff from main's last complete commit, no member base. It needs what a push to main
    // does for this change, so it is complete; the same diff as a member run (`base`) is not (positive control).
    let (landing, _) = declared_scope(&[
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/topic"),
        ("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing"),
        ("PLAN_LANDING_BASE", "fixture-base"),
    ]);
    assert_eq!(landing.complete(), Ok(()), "{}", landing.line());
    // It planned the diff (its need names the base it was diffed from), not everything (G1).
    assert_eq!(landing.base.as_deref(), Some("fixture-base"), "{}", landing.line());
    assert!(
        dispatch(&[("PLAN_LANDING_BASE", "fixture-base"), ("PLAN_BASE", "fixture-head")])
            .complete()
            .is_err()
    );
    // A landing whose base is behind main's newest commit says so in its own plan log, with git's count and no second search.
    let (_keep, root) = fixture_with_origin();
    git(
        &root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "newer",
        ],
    );
    git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let (_, _, stale_log) = declared_scope_log_in(
        &root,
        &[
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            ("GITHUB_REF", "refs/heads/topic"),
            ("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing"),
            ("PLAN_LANDING_BASE", "fixture-base"),
        ],
    );
    assert!(stale_log.contains("commit(s) of main behind its newest"), "{stale_log}");
    // A landing_base typed on a dispatch that declares no landing is no base: the plan is everything (decision 884 follow-up).
    let (typed, _, typed_log) = declared_scope_log(&[
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/main"),
        ("PLAN_LANDING_BASE", "fixture-base"),
    ]);
    assert_eq!(typed.base, None, "{}", typed.line());
    assert!(
        typed_log.contains("of a run that is no landing"),
        "the plan says why the typed base is ignored:\n{typed_log}"
    );
    // A reused run ran nothing; it also switches every job off.
    let (reused, outputs) = declared_scope(&[
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_REF", "refs/heads/main"),
        ("PLAN_REUSE", "true"),
    ]);
    assert!(reused.complete().is_err() && reused.ran.jobs.is_empty(), "{}", reused.line());
    assert!(outputs.lines().any(|l| l == "rerun_jobs=[]"), "{outputs}");
    // Every run names its workflow, so the reader ignores it for another.
    assert_eq!(main.workflow, "ci.yml");
}

// ---------------------------------------------------------------------------------------------------------------------
// The per-job narrowing of `.gitea/` and `conformance/ci` changes, made deterministic (the recorded cases and the history
// sample do not reach every job): uncommitted edits in a copy of this repository, the script as the oracle.

/// `plan_gitea::CI_JOBS` is the table `tests/golden/ci-jobs.json` records (it was `CI_JOBS` of `scripts/affected.mjs`): a change of
/// which projects a ci.yml job reaches is a reviewed edit of both.
#[test]
fn the_ci_jobs_table_equals_the_recorded_one() {
    let ours: serde_json::Map<String, Value> = paddock_dev::plan_gitea::CI_JOBS
        .iter()
        .map(|(job, projects)| (job.to_string(), json!(projects)))
        .collect();
    let path = golden_dir().join("ci-jobs.json");
    if bless() {
        record(&path, &Value::Object(ours));
        return;
    }
    let recorded: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(
        recorded.as_object().is_some_and(|m| m.len() >= 10),
        "a positive control: the recorded table is not empty"
    );
    assert_eq!(Value::Object(ours), recorded, "{REGENERATE}");
}

/// `text` (the file `rel`) with a comment line added (inside the job `job` of a workflow, right under its key, when one is named).
fn touched(text: &str, rel: &str, job: Option<&str>) -> String {
    match job {
        Some(job) => {
            let key = regex::Regex::new(&format!(r"(?m)^  {}:[^\n]*\n", regex::escape(job))).unwrap();
            let m = key.find(text).unwrap_or_else(|| panic!("job {job} in {rel}"));
            // A real change of the job (a comment moves no job): the job runs itself.
            format!(
                "{}    continue-on-error: false # touched by the narrowing test\n{}",
                &text[..m.end()],
                &text[m.end()..]
            )
        }
        None if rel.ends_with(".mjs") => format!("{text}\n// touched by the narrowing test\n"),
        None => format!("{text}\n# touched by the narrowing test\n"),
    }
}

/// The base and the edits of a narrowing test: a repository holding this one's files ([`copy_checked_out_files`]) and one commit per
/// edit on top of its first, so a plan of `HEAD..refs/edits/<n>` is the plan of that edit alone.
struct Edits {
    _keep: tempfile::TempDir,
    copy: PathBuf,
    graph: paddock_dev::plan::RepoGraph,
}

impl Edits {
    /// One commit per `(file, text after)`: `after` gives them from the stored (LF) text of a file.
    fn new(files: &[&str], after: impl FnOnce(&dyn Fn(&str) -> String) -> Vec<(String, String)>) -> Edits {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy");
        let started = Instant::now();
        copy_checked_out_files(&repo_root(), &copy, files);
        eprintln!("copy of the repository: {:.1} s", started.elapsed().as_secs_f64());
        let stored = |rel: &str| std::fs::read_to_string(copy.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        commit_edits(&copy, &after(&stored));
        // The edits change the text of tracked files, never which files or manifests exist: one reading of the graph serves all, and
        // it reads the checkout itself (the copy has no manifests on disk), for the files the copy holds.
        let started = Instant::now();
        let graph = read_graph(&repo_root(), &GitHistory::new(&copy)).unwrap();
        eprintln!("read_graph: {:.1} s", started.elapsed().as_secs_f64());
        Edits { _keep: dir, copy, graph }
    }

    /// The plan of edit `n` (of `rel`) alone. Edits are commits, so any number of them can be planned at once.
    fn plan(&self, n: usize, rel: &str, what: &str) -> Value {
        let history = GitHistory::new(&self.copy);
        let req = Request {
            files: Vec::new(),
            all: false,
            explain: true,
            root: None,
            base: Some("HEAD".into()),
            head: format!("refs/edits/{n}"),
        };
        assert_eq!(
            paddock_repo_graph::History::changed_files(&history, "HEAD", &req.head).unwrap(),
            [rel],
            "a positive control: edit {n} changes its file and nothing else"
        );
        let started = Instant::now();
        let got = canonical(planned_on_graph(&self.copy, &history, &req, &self.graph).unwrap());
        eprintln!("edit of {rel} ({what}): plan {:.1} s", started.elapsed().as_secs_f64());
        got
    }
}

/// Writes `refs/edits/<n>` for the n-th edit (a file and its new text), each one commit on `HEAD`, with one git process for all.
fn commit_edits(repo: &Path, edits: &[(String, String)]) {
    let head = paddock_dev::git_env::git()
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(head.status.success(), "git rev-parse: {}", String::from_utf8_lossy(&head.stderr));
    let head = String::from_utf8(head.stdout).unwrap();
    let stream: String = edits
        .iter()
        .enumerate()
        .map(|(n, (rel, text))| {
            format!(
                "commit refs/edits/{n}\ncommitter test <test@example.invalid> 0 +0000\ndata 4\nedit\nfrom {}\nM 100644 inline {rel}\ndata {}\n{text}\n",
                head.trim(),
                text.len()
            )
        })
        .collect();
    git_with_input(repo, &["fast-import", "--quiet"], stream.into_bytes());
}

/// Runs git in `dir` with `input` on its standard input.
fn git_with_input(dir: &Path, args: &[&str], input: Vec<u8>) {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = paddock_dev::git_env::git()
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The input is written from its own thread while this one drains stdout and stderr, so neither side can stall on a full pipe.
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// What the planner reads from the working tree even for a commit range: the inputs file and the CI contracts.
const PLANNER_DISK: &[&str] = &["docs/repo-graph.toml", ":(glob)**/paddock.ci.json"];

/// A fresh one-commit repository in `dst` holding the files of `src` that are present on disk, as stored (LF for text),
/// with only `checkout` and what the planner reads from disk ([`PLANNER_DISK`]) written to its working tree.
///
/// Not `git clone`: CI checks out a depth-1, blob-less, sparse clone, in which a local clone must fetch blobs from a promisor
/// remote that is not there ("lazy fetching disabled"). The files this test reads are on disk in every kind of checkout.
/// Ignore rules do not apply: the index is built from `src`'s, so tracked files that a rule matches stay in the graph, as in the
/// real repository.
///
/// Cheap by design (the live narrowing tests run it at once, on a loaded Windows host too): the copy borrows `src`'s object store
/// (`objects/info/alternates`) and takes its index entries, so no file is hashed or compressed again. The blob of every file on disk is
/// in that store, a blob-less clone's included: checking a file out fetched it. Only files edited in `src` (`ls-files -m`, none in CI)
/// are hashed, from their content on disk.
///
/// The files are not checked out: the planner reads the texts of a commit range from git. Writing about 11,000 files took 584 to 874 s
/// per copy on the Windows runner with five copies at once (nightly 11064, job 79629), past the 900 s guard.
fn copy_checked_out_files(src: &Path, dst: &Path, checkout: &[&str]) {
    let git = |dir: &Path, args: &[&str]| {
        let out = paddock_dev::git_env::git().arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    };
    let on_disk = |rel: &str| std::fs::symlink_metadata(src.join(rel)).is_ok_and(|m| m.is_file());
    // `<mode> <blob> <stage>\t<path>` per entry. Files outside a sparse checkout are listed but not on disk (and their blobs are
    // not in a blob-less clone's store); a symlink is not a regular file here (conformance C57).
    let staged = git(src, &["ls-files", "--stage", "-z"]);
    let mut entries = Vec::new();
    for entry in staged.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let text = std::str::from_utf8(entry).unwrap();
        let (_, rel) = text.split_once('\t').unwrap_or_else(|| panic!("ls-files --stage entry {text:?}"));
        if on_disk(rel) {
            entries.extend_from_slice(entry);
            entries.push(0);
        }
    }
    let common = String::from_utf8(git(src, &["rev-parse", "--git-common-dir"])).unwrap();
    let objects = paddock_env::winpath::real(&src.join(common.trim()).join("objects")).unwrap();
    std::fs::create_dir_all(dst).unwrap();
    git(dst, &["init", "-q"]);
    // One write instead of three `git config` starts (ER-20). `input` stores LF whatever the host's checkout wrote, and checkouts in
    // the copy write what is stored: LF. No automatic packing: the copy's own objects stay as written (and the mechanism test counts
    // loose and packed alike).
    {
        use std::io::Write;
        let mut config = std::fs::OpenOptions::new().append(true).open(dst.join(".git/config")).unwrap();
        config
            .write_all(b"[core]\n\tautocrlf = input\n\teol = lf\n[gc]\n\tauto = 0\n")
            .unwrap();
    }
    // `canonicalize` on Windows returns a verbatim path: `\\?\C:\...` for a drive, `\\?\UNC\server\share\...` for a share. Git
    // reads `C:/...` and `//server/share/...`.
    let objects = paddock_testkit::path::text(&objects);
    std::fs::write(dst.join(".git/objects/info/alternates"), format!("{objects}\n")).unwrap();
    git_with_input(dst, &["update-index", "-z", "--index-info"], entries);
    let edited: Vec<String> = modified_files(src).into_iter().filter(|rel| on_disk(rel)).collect();
    if !edited.is_empty() {
        for rel in &edited {
            let to = dst.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(src.join(rel), to).unwrap_or_else(|e| panic!("copy {rel}: {e}"));
        }
        let list: Vec<u8> = edited.iter().flat_map(|rel| rel.bytes().chain([0])).collect();
        git_with_input(
            dst,
            &[
                "-c",
                "core.safecrlf=false",
                "add",
                "-f",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            list,
        );
    }
    git(
        dst,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-q",
            "--no-verify",
            "-m",
            "copy",
        ],
    );
    // As stored (LF), over an edited file's own copy too.
    git(
        dst,
        &[&["checkout", "-q", "--force", "HEAD", "--"], PLANNER_DISK, checkout].concat(),
    );
}

/// Tracked files of `src` whose content on disk differs from the index (`git ls-files -m`).
fn modified_files(src: &Path) -> Vec<String> {
    let out = paddock_dev::git_env::git()
        .arg("-C")
        .arg(src)
        .args(["ls-files", "-m", "-z"])
        .output()
        .unwrap();
    assert!(out.status.success(), "git ls-files -m: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|r| String::from_utf8(r.to_vec()).unwrap())
        .collect()
}

/// Objects in `repo`'s own store, loose and packed (`count` plus `in-pack` of `git count-objects -v`; its alternates are not
/// counted). Both, because `gc --auto` may pack loose objects at any time.
fn own_objects(repo: &Path) -> usize {
    let out = paddock_dev::git_env::git()
        .arg("-C")
        .arg(repo)
        .args(["count-objects", "-v"])
        .output()
        .unwrap();
    assert!(out.status.success(), "git count-objects: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("count: ").or_else(|| l.strip_prefix("in-pack: ")))
        .map(|n| n.trim().parse::<usize>().unwrap())
        .sum()
}

/// The live narrowing tests each copy this repository, at the same time. Hashing and compressing every checked-out file into a new
/// object store (`git add -A` of the about 11,000 files of CI's lean checkout, then a full rewrite) took most of their 240 s budget on the Windows
/// host runner with the host to itself (run 7881: 183 s and 236 s) and passed it when another job shared the host (runs 7879,
/// 7893). The copy borrows the source's objects instead and hashes only files that differ from them: its own store holds the
/// trees a sparse checkout changes, the commit and those few files.
#[test]
fn tree_the_repository_copy_reuses_the_source_objects_instead_of_hashing_every_file() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("copy");
    copy_checked_out_files(&repo_root(), &copy, &[]);
    let listed = paddock_dev::git_env::git()
        .arg("-C")
        .arg(&copy)
        .args(["ls-files", "-z"])
        .output()
        .unwrap()
        .stdout;
    let files: Vec<&Path> = listed
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|r| Path::new(std::str::from_utf8(r).unwrap()))
        .collect();
    // No checkout: writing every file is what took the narrowing tests past their guard on Windows (nightly 11064).
    let mut on_disk = Vec::new();
    files_below(&copy, &copy, &mut on_disk);
    let on_disk: BTreeSet<String> = on_disk
        .iter()
        .filter(|f| !f.starts_with(".git"))
        .map(|f| f.to_str().unwrap().replace('\\', "/"))
        .collect();
    let edited: BTreeSet<String> = modified_files(&repo_root()).into_iter().collect();
    let planner: BTreeSet<String> = files
        .iter()
        .map(|f| f.to_str().unwrap())
        .filter(|f| *f == "docs/repo-graph.toml" || f.rsplit('/').next() == Some("paddock.ci.json"))
        .map(String::from)
        .collect();
    assert!(
        planner.len() > 5,
        "a positive control: the planner's files are listed ({planner:?})"
    );
    assert!(
        planner.is_subset(&on_disk),
        "the planner's files are written: {planner:?}, on disk {on_disk:?}"
    );
    let more: Vec<&String> = on_disk.iter().filter(|f| !planner.contains(*f) && !edited.contains(*f)).collect();
    assert!(
        more.is_empty(),
        "the copy wrote {} files the planner does not read from disk: {:?}",
        more.len(),
        &more[..more.len().min(5)]
    );
    let folders: std::collections::BTreeSet<&Path> = files.iter().flat_map(|f| f.ancestors().skip(1)).collect();
    assert!(
        files.len() > 1000,
        "a positive control: the copy holds the checked-out files ({})",
        files.len()
    );
    let own = own_objects(&copy);
    let budget = folders.len() + 1 + modified_files(&repo_root()).len();
    assert!(
        own <= budget,
        "the copy wrote {own} objects of its own for {} files in {} folders (at most {budget} expected): it hashed the files \
         instead of borrowing the source's objects",
        files.len(),
        folders.len()
    );
}

// ADR 0103: the plans run side by side (`run_cases`), at most four at once; one after the other they took 21 s at load 27 and 80-121 s
// on the loaded CI Mac (runs 8060, 8066, 8099, SLOW lines). The edits are commits of one copy, so they need no working tree each.
#[test]
fn graph_workflow_action_and_script_edits_narrow_the_plan() {
    // The jobs of ci.yml that CI_JOBS names; one action, one reusable workflow, one script of conformance/ci and a helper it imports.
    let jobs: Vec<&str> = paddock_dev::plan_gitea::CI_JOBS.iter().map(|(j, _)| *j).collect();
    let ci = std::fs::read_to_string(repo_root().join(".gitea/workflows/ci.yml")).unwrap();
    let mut edits: Vec<(String, Option<String>)> = jobs
        .iter()
        .filter(|j| ci.contains(&format!("\n  {j}:")))
        .map(|j| (".gitea/workflows/ci.yml".to_string(), Some(j.to_string())))
        .collect();
    assert!(edits.len() >= 10, "ci.yml has the jobs CI_JOBS names: {edits:?}");
    for rel in [
        ".gitea/actions/node-caches/action.yml",
        ".gitea/workflows/app-fuzz.yml",
        "conformance/ci/install-test-browser.mjs",
        "conformance/ci/runtime-catalogue.mjs",
        "conformance/ci/cache-report.sh",
    ] {
        edits.push((rel.to_string(), None));
    }
    let narrowed = std::sync::atomic::AtomicUsize::new(0);
    let files: BTreeSet<&str> = edits.iter().map(|(rel, _)| rel.as_str()).collect();
    let repo = Edits::new(&files.into_iter().collect::<Vec<_>>(), |stored| {
        // The workflow split reads LF text (a CRLF text cannot be split).
        assert!(
            !stored(".gitea/workflows/ci.yml").contains('\r'),
            "the copy's ci.yml has CRLF line endings: the workflow split reads LF text, so every edit would mark everything"
        );
        edits
            .iter()
            .map(|(rel, job)| (rel.clone(), touched(&stored(rel), rel, job.as_deref())))
            .collect()
    });
    let numbered: Vec<(usize, &(String, Option<String>))> = edits.iter().enumerate().collect();
    let cases = numbered
        .chunks(edits.len().div_ceil(paddock_testkit::cases::case_threads().min(4)))
        .enumerate()
        .map(|(n, chunk)| {
            let (narrowed, repo) = (&narrowed, &repo);
            paddock_testkit::case(format!("part {n} ({} edits)", chunk.len()), move || {
                for (at, (rel, job)) in chunk {
                    job_edit_is_narrowed(repo, *at, rel, job.as_deref(), narrowed);
                }
            })
        })
        .collect();
    paddock_testkit::run_cases("the workflow, action and script edits", cases);
    let narrowed = narrowed.into_inner();
    assert!(
        narrowed >= 10,
        "a positive control: most of these edits narrow the plan ({narrowed} of {})",
        edits.len()
    );
}

/// One edit of [`graph_workflow_action_and_script_edits_narrow_the_plan`], counted in `narrowed` when its plan is.
fn job_edit_is_narrowed(repo: &Edits, at: usize, rel: &str, job: Option<&str>, narrowed: &std::sync::atomic::AtomicUsize) {
    let got = repo.plan(at, rel, &format!("job {job:?}"));
    // A job edit of ci.yml is CI plumbing (docs/repo-graph.toml `[ci] plumbing_files`): it cannot alter a test, so it is never
    // everything (ADR 0117 G5/G6), and it also reaches paddock-dev (whose planner tests read ci.yml) and conformance. But an
    // edited job always runs itself: the projects the job runs for are reached (as plumbing: the app's smoke set, the whole
    // suite of a project with none). Coordinator's check of 2026-11-30: a job that did not run after its own edit is a fail-open.
    match job {
        Some(job) => {
            assert_eq!(got["all"], false, "an edit of job {job} is narrowed");
            let have: std::collections::BTreeSet<String> =
                ["crates", "kit", "conformance", "c99", "tools", "icons", "ciImage", "paddockDev"]
                    .iter()
                    .filter(|k| got[**k] == true)
                    .map(|k| {
                        if *k == "paddockDev" {
                            "paddock-dev".to_string()
                        } else {
                            k.to_string()
                        }
                    })
                    .chain(got["apps"].as_array().is_some_and(|a| !a.is_empty()).then(|| "apps".to_string()))
                    .collect();
            let runs = paddock_dev::plan_gitea::CI_JOBS.iter().find(|(j, _)| *j == job).unwrap().1;
            let mut want: std::collections::BTreeSet<String> = ["conformance", "paddock-dev"].map(String::from).into();
            want.extend(runs.iter().filter(|p| **p != "everything").map(|p| p.to_string()));
            assert!(
                have.is_superset(&want),
                "an edit of job {job} of {rel} must run what the job runs: want {want:?}, have {have:?}"
            );
        }
        None => assert_eq!(got["all"], false, "an edit of {rel} is narrowed"),
    }
    narrowed.fetch_add(usize::from(got["all"] == false), std::sync::atomic::Ordering::Relaxed);
}

#[test]
fn graph_guard_edits_mark_conformance() {
    // A new Rust test with an ignore and a comment-only edit (no mark).
    let edits: [(&str, &str, bool); 2] = [
        (
            "crates/paddock-cli/src/lib.rs",
            "\n#[test]\n#[ignore]\nfn skipped_by_the_guard_test() {}\n",
            true,
        ),
        ("crates/paddock-cli/src/lib.rs", "\n// a comment\n", false),
    ];
    let repo = Edits::new(&["crates/paddock-cli/src/lib.rs"], |stored| {
        edits
            .iter()
            .map(|(rel, add, _)| (rel.to_string(), format!("{}{add}", stored(rel))))
            .collect()
    });
    for (at, (rel, add, marks)) in edits.into_iter().enumerate() {
        let got = repo.plan(at, rel, &format!("{add:?}"));
        let reasons = got["why"]["conformance"].as_array().cloned().unwrap_or_default();
        let marked = reasons
            .iter()
            .any(|r| r.as_str().is_some_and(|r| r.starts_with("input test-guards")));
        assert_eq!(marked, marks, "the content rule on {rel} with {add:?}");
    }
}

/// `./dev plan --ci` on `root` with `env`: (GITHUB_OUTPUT, job summary, stdout, stderr); the run must succeed.
fn plan_ci_in(root: &Path, env: &[(&str, &str)]) -> (String, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut program = crate::dev_bin::command();
    program.arg("plan").current_dir(root);
    for (k, _) in paddock_dev::process_env::vars() {
        if k.starts_with("GITHUB_") || k.starts_with("PLAN_") {
            program.env_remove(k);
        }
    }
    program
        .env("GITHUB_OUTPUT", dir.path().join("out"))
        .env("GITHUB_STEP_SUMMARY", dir.path().join("summary"))
        .env("GITHUB_SERVER_URL", paddock_testkit::ci_server::url());
    for (k, v) in env {
        program.env(k, v);
    }
    let out = program.arg("--ci").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{stderr}");
    let read = |f: &str| std::fs::read_to_string(dir.path().join(f)).unwrap_or_default();
    (
        read("out"),
        read("summary"),
        String::from_utf8_lossy(&out.stdout).to_string(),
        stderr,
    )
}

/// The app legs (`app@os`) of a plan's `apps` output.
fn app_legs(outputs: &str) -> BTreeSet<String> {
    let apps = outputs.lines().find_map(|l| l.strip_prefix("apps=")).expect("the apps output");
    let legs: Vec<Value> = serde_json::from_str(apps).unwrap();
    legs.iter()
        .map(|l| format!("{}@{}", l["app"].as_str().unwrap(), l["os"].as_str().unwrap()))
        .collect()
}

/// The line `name=` of a plan's `GITHUB_OUTPUT`.
fn output_line<'a>(out: &'a str, name: &str) -> Option<&'a str> {
    out.lines().find_map(|l| l.strip_prefix(&format!("{name}=")[..]))
}

/// No job tests the icons since roadmap 1706, so a run that reaches them says so where a person sees it: as a notice of
/// the run, not only in the log.
#[test]
fn a_run_that_reaches_the_icons_says_in_a_notice_that_nothing_tests_them() {
    let (_keep, root) = fixture_with_origin();
    let nightly = [("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_REF", "refs/heads/main")];
    let (_, _, stdout, _) = plan_ci_in(&root, &nightly);
    let notice = "::notice::icons: NOT MEASURED, no job tests it since roadmap 1706";
    assert!(stdout.lines().any(|l| l == notice), "{stdout}");
}

/// The whole-tree test class (rule 132, `plan_whole_tree`) is the landing run's alone. A change to one app's
/// file reaches no paddock-dev file: as a landing (a landing base, no member base) the plan switches paddock-dev on with two Linux legs,
/// the class filter and no lint steps; as a trial (a member base) and as a dispatch with no base at all (everything, whole legs) it adds
/// no class leg. Positive control: this is red when the plan is given `landing = false`.
#[test]
fn a_landing_run_alone_adds_the_whole_tree_class_as_two_linux_legs() {
    let (_keep, root) = fixture_with_origin();
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let base = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    std::fs::write(root.join("apps/x/app/src/main.ts"), "export const changed = 1;\n").unwrap();
    git(&root, &["commit", "-qam", "touch x"]);
    let env = |extra: &[(&'static str, String)]| {
        let mut e: Vec<(&str, String)> = vec![
            ("GITHUB_EVENT_NAME", "workflow_dispatch".into()),
            ("GITHUB_REF", "refs/heads/topic".into()),
        ];
        e.extend(extra.iter().cloned());
        let refs: Vec<(&str, &str)> = e.iter().map(|(k, v)| (*k, v.as_str())).collect();
        plan_ci_in(&root, &refs).0
    };
    let class = paddock_dev::plan_whole_tree::class_filter();
    let landing = env(&[
        ("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing".into()),
        ("PLAN_LANDING_BASE", base.clone()),
    ]);
    assert_eq!(
        output_line(&landing, "paddock_dev"),
        Some("true"),
        "the landing run switches paddock-dev on: {landing}"
    );
    let legs: Vec<Value> = serde_json::from_str(output_line(&landing, "paddock_dev_legs").unwrap()).unwrap();
    let names: Vec<String> = legs
        .iter()
        .map(|l| format!("paddock-dev ({}{})", l["os"].as_str().unwrap(), l["part_label"].as_str().unwrap()))
        .collect();
    assert_eq!(names, ["paddock-dev (ubuntu-latest, 1/2)", "paddock-dev (ubuntu-latest, 2/2)"]);
    for l in &legs {
        assert_eq!(l["test_filter"].as_str(), Some(class.as_str()), "{l}");
        assert_eq!(l["part_extra"], "false", "no lint steps on a class-only leg: {l}");
    }
    // A trial (a member base) adds nothing: paddock-dev is not reached.
    let trial = env(&[("PLAN_BASE", base.clone())]);
    assert_eq!(output_line(&trial, "paddock_dev"), Some("false"), "{trial}");
    // No base at all plans everything: whole legs, never the class-only ones.
    let everything = env(&[]);
    let legs: Vec<Value> = serde_json::from_str(output_line(&everything, "paddock_dev_legs").unwrap()).unwrap();
    assert!(
        legs.iter().all(|l| l.get("whole_tree_class").is_none() && l["test_filter"] == ""),
        "{everything}"
    );
}

/// A landing run switches on the inactive apps the branch reaches (user decision 382, 2026-12-11; rule 54 (a3)): the counting
/// run then tests them on the exact commit that lands, so rule 54 builds only their installers. An app the branch does not reach stays
/// inactive, and a run that is not a landing run (a topic ref, or no landing base) switches nothing on (ER-33 positive controls).
#[test]
fn a_landing_run_tests_the_inactive_apps_the_branch_reaches_and_no_other_run_does() {
    let (_keep, root) = fixture_with_origin();
    let file = root.join("docs/ci-active-apps.toml");
    let all = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, all.replace("active = [\"x\", \"y\", \"z\"]", "active = [\"z\"]")).unwrap();
    git(&root, &["commit", "-qam", "x and y inactive"]);
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let base = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    // The branch changes app x only.
    std::fs::write(root.join("apps/x/app/src/main.ts"), "export const changed = 1;\n").unwrap();
    git(&root, &["commit", "-qam", "touch x"]);
    let landing = |git_ref: &'static str, landing_base: &'static str| {
        let base = base.clone();
        let mut env = vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("GITHUB_REF", git_ref)];
        // Only the token makes a run a landing, never the name of its branch.
        if git_ref != "refs/heads/topic" {
            env.push(("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing"));
        }
        if !landing_base.is_empty() {
            env.push(("PLAN_LANDING_BASE", Box::leak(base.into_boxed_str())));
        }
        plan_ci_in(&root, &env)
    };
    let (out, _, _, stderr) = landing("refs/heads/feat/t", "base");
    let legs = app_legs(&out);
    assert!(
        legs.iter().any(|l| l.starts_with("x@")),
        "the landing run tests the reached inactive app: {legs:?}"
    );
    assert!(
        !legs.iter().any(|l| l.starts_with("y@")),
        "an inactive app the branch does not reach stays off: {legs:?}"
    );
    assert!(stderr.contains("landing run: x is switched on"), "{stderr}");
    let scope = paddock_dev::run_scope::read(&stderr).unwrap().unwrap();
    assert_eq!(scope.inactive, ["y".to_string()].into(), "{}", scope.line());
    assert!(scope.covers_app("x").is_ok(), "the scope holds x's legs: {}", scope.line());
    // Not a landing run: a topic ref with the same base, and a landing with no landing base.
    let (out, _, _, _) = landing("refs/heads/topic", "base");
    assert!(
        !app_legs(&out).iter().any(|l| l.starts_with("x@")),
        "a topic run switches nothing on"
    );
    let (out, _, _, _) = landing("refs/heads/feat/t", "");
    assert!(
        !app_legs(&out).iter().any(|l| l.starts_with("x@")),
        "no landing base: nothing is switched on"
    );
}

/// User decision 508 (2026-12-17): while the foundation phase of `docs/ci-rule54.toml` is set (decision 431's one switch), a landing's
/// landing run switches on only the phase's apps among the inactive apps it reaches; the products stay the nightly's. The
/// active apps still plan, the nightly plans the active apps only (decision 892 of 2026-12-22), and removing the phase brings decision 382's switch back.
#[test]
fn a_foundation_phase_landing_run_switches_on_only_the_phase_apps_it_reaches() {
    let (_keep, root) = fixture_with_origin();
    let active = root.join("docs/ci-active-apps.toml");
    let all = std::fs::read_to_string(&active).unwrap();
    std::fs::write(&active, all.replace("active = [\"x\", \"y\", \"z\"]", "active = [\"y\"]")).unwrap();
    // The phase register, as the repository's own (its phase apps).
    let phase = "policy = \"shrink-only\"\nlast = [\"z\"]\nphase = \"foundation\"\nphase_apps = [\"z\"]\nphase_decision = 431\nphase_decided = \"2026-12-16\"\n";
    std::fs::write(root.join("docs/ci-rule54.toml"), phase).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "x and y inactive, foundation phase"]);
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let head = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = String::from_utf8(head.stdout).unwrap().trim().to_string();
    // The branch changes apps x (a product) and z (a phase app).
    std::fs::write(root.join("apps/x/app/src/main.ts"), "export const changed = 1;\n").unwrap();
    std::fs::write(root.join("apps/z/app/src-tauri/src/main.rs"), "fn main() {}\n// changed\n").unwrap();
    git(&root, &["commit", "-qam", "touch x and z"]);
    let run = |env: &[(&str, &str)]| plan_ci_in(&root, env);
    let landing = [
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/feat/t"),
        ("PADDOCK_DISPATCH_ID", "0123456789abcdef.full.landing"),
        ("PLAN_LANDING_BASE", base.as_str()),
    ];
    let (out, _, _, stderr) = run(&landing);
    let legs = app_legs(&out);
    assert!(
        legs.iter().any(|l| l.starts_with("z@")),
        "the phase app the branch reaches runs: {legs:?}\n{stderr}"
    );
    assert!(
        !legs.iter().any(|l| l.starts_with("x@")),
        "a product the branch reaches stays the nightly's: {legs:?}\n{stderr}"
    );
    assert!(stderr.contains("landing run: z is switched on"), "{stderr}");
    assert!(
        stderr.contains("landing run: x is not switched on")
            && stderr.contains("508")
            && stderr.contains("this app is tested by the weekly run"),
        "the left-out product is named with its reason: {stderr}"
    );
    let scope = paddock_dev::run_scope::read(&stderr).unwrap().unwrap();
    assert!(
        scope.inactive.contains("x") && !scope.inactive.contains("y") && !scope.inactive.contains("z"),
        "{}",
        scope.line()
    );
    // The nightly plans the active app y and no inactive app, the phase's app z neither; the weekly run asks for x by name.
    let nightly = [("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_REF", "refs/heads/main")];
    let (out, _, _, stderr) = run(&nightly);
    let legs = app_legs(&out);
    assert!(
        legs.is_empty(),
        "the active app y is no leg of ci.yml, so the nightly has no app leg: {legs:?}"
    );
    for foundation in ["crates=true", "tools=true", "conformance=true"] {
        assert!(out.lines().any(|l| l == foundation), "the foundation stays, {foundation}: {out}");
    }
    let scope = paddock_dev::run_scope::read(&stderr).unwrap().unwrap();
    assert_eq!(scope.inactive, ["x", "z"].map(String::from).into(), "{}", scope.line());
    assert!(
        scope.covers_app("x").is_err() && scope.covers_app("z").is_err(),
        "a nightly is never an inactive app's run"
    );
    let mut weekly = nightly.to_vec();
    weekly.push(("PLAN_APP", "x"));
    let (out, _, _, _) = run(&weekly);
    assert!(
        app_legs(&out).iter().any(|l| l.starts_with("x@")),
        "the weekly call asks for x by name"
    );
    // Positive control: without the phase, decision 382's switch is back and the landing run tests x.
    std::fs::write(root.join("docs/ci-rule54.toml"), "policy = \"shrink-only\"\nlast = [\"z\"]\n").unwrap();
    git(&root, &["commit", "-qam", "phase ends"]);
    let (out, _, _, stderr) = run(&landing);
    assert!(
        app_legs(&out).iter().any(|l| l.starts_with("x@")),
        "no phase: 382 switches x on\n{stderr}"
    );
    // The end of the phase does not bring the inactive apps back into the nightly.
    let (out, _, _, _) = run(&nightly);
    assert!(
        app_legs(&out).is_empty(),
        "no phase: the nightly still plans no inactive app: {out}"
    );
}

/// The active apps (active_apps, user 2026-11-24): an app the set does not name plans no leg and is named in the log, the summary and
/// the declared scope (which stays complete for the rest); naming it again plans it (ER-33 positive control), in full when the run's
/// base did not have it active.
#[test]
fn an_inactive_app_plans_no_leg_is_named_and_comes_back_in_full_when_made_active() {
    let (_keep, root) = fixture_with_origin();
    let file = root.join("docs/ci-active-apps.toml");
    let all = std::fs::read_to_string(&file).unwrap();
    assert!(all.contains("active = [\"x\", \"y\", \"z\"]"), "the fixture plans every app: {all}");
    std::fs::write(&file, all.replace("active = [\"x\", \"y\", \"z\"]", "active = [\"y\", \"z\"]")).unwrap();
    git(&root, &["commit", "-qam", "x inactive"]);
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let inactive_at = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let full = [("GITHUB_EVENT_NAME", "workflow_dispatch"), ("GITHUB_REF", "refs/heads/topic")];
    let (out, summary, stdout, stderr) = plan_ci_in(&root, &full);
    let legs = app_legs(&out);
    assert!(!legs.iter().any(|l| l.starts_with("x@")), "no leg of the inactive app: {legs:?}");
    assert!(
        legs.iter().any(|l| l.starts_with("z@")),
        "a positive control: an active app still plans: {legs:?}"
    );
    assert!(
        stdout.contains("::notice::inactive: x (docs/ci-active-apps.toml does not name them"),
        "{stdout}"
    );
    assert!(
        summary.contains("Inactive (not in docs/ci-active-apps.toml; no job runs, not green), tested: x by the weekly run"),
        "{summary}"
    );
    let scope = paddock_dev::run_scope::read(&stderr).unwrap().unwrap();
    assert_eq!(scope.inactive, ["x".to_string()].into());
    assert!(
        !scope.need.apps.iter().any(|a| a.starts_with("x@")),
        "a landing never claims the app: {:?}",
        scope.need.apps
    );
    assert_eq!(scope.complete(), Ok(()), "complete for the rest: {}", scope.line());
    assert!(scope.covers_app("x").is_err() && scope.covers_app("z").is_ok());
    // The nightly reads the set too (decision 892 of 2026-12-22): no leg of the inactive app, named inactive, with no phase in the tree either;
    // the active app z is planned.
    let (out, _, _, stderr) = plan_ci_in(&root, &[("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_REF", "refs/heads/main")]);
    let legs = app_legs(&out);
    assert!(
        !legs.iter().any(|l| l.starts_with("x@")) && legs.iter().any(|l| l.starts_with("z@")),
        "no phase: {legs:?}"
    );
    assert_eq!(
        paddock_dev::run_scope::read(&stderr).unwrap().unwrap().inactive,
        ["x".to_string()].into()
    );

    // Made active again: one line. The whole tree plans x (ER-33: the switch is seen) ...
    std::fs::write(&file, &all).unwrap();
    git(&root, &["commit", "-qam", "x active"]);
    let (out, _, _, stderr) = plan_ci_in(&root, &full);
    let legs = app_legs(&out);
    for leg in ["x@ubuntu-latest", "x@macos-latest"] {
        assert!(legs.contains(leg), "{leg}: {legs:?}");
    }
    assert!(paddock_dev::run_scope::read(&stderr).unwrap().unwrap().inactive.is_empty());
    // ... and a run diffed from a base where it was inactive plans it in full: its first full run (the change touches no file of x).
    let member = [
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/topic"),
        ("PLAN_BASE", inactive_at.as_str()),
    ];
    let (out, _, _, stderr) = plan_ci_in(&root, &member);
    let legs = app_legs(&out);
    assert!(stderr.contains("resumed: x is active here and was not at the base"), "{stderr}");
    for leg in ["x@ubuntu-latest", "x@macos-latest"] {
        assert!(legs.contains(leg), "{leg}: {legs:?}");
    }
}
