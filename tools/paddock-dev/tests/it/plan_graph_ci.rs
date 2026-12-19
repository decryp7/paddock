//! The plan job under the graph planner, end to end (ADR 0117 §5 and §6, the wiring): `./dev plan --ci` on the rule goldens'
//! fixture (its inputs file has no `[planner]` table, so the graph decides), one commit per kind of change, and what the job logs
//! (the planner line and the declared scope, ADR 0113 v2) and writes to `GITHUB_OUTPUT`, recorded in
//! `tests/golden/expected/cli-graph.json`. The controls of the brief are its cases: a plumbing change plans the smoke set, a
//! test-only change only the affected files, a docs change no app, an app's code that app in full, an unowned file everything.
//!
//! Bless with `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(plan_graph_ci::)'` (never in CI), review the diff, commit it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/expected/cli-graph.json")
}

/// The fixture with the app's declarations committed: a smoke set and its test files.
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let (keep, root) = crate::repo_graph_net::graph_fixture();
    let path = root.join("apps/x/paddock.ci.json");
    let mut x: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    x["graph"] = json!({"tests": {"vitest": ["app/src/**/*.spec.ts"]}, "smoke": {"phases": ["checks"], "nextest": "package(=x-core)"}});
    // A test runner line `./dev ci run` can give files to (an unknown one runs the phase whole).
    x["ui"] = json!(["cd apps/x/app", "npx ng test --watch=false --coverage"]);
    std::fs::write(&path, serde_json::to_string_pretty(&x).unwrap()).unwrap();
    // The app job's gates use a setup-only action (`node-caches`, declared in the fixture's inputs file): a change to it is plumbing.
    std::fs::write(
        root.join(".gitea/actions/app-gates/action.yml"),
        "name: app-gates\nruns:\n  using: composite\n  steps:\n    - uses: ./.gitea/actions/node-caches\n    - run: echo app-gates\n      shell: bash\n",
    )
    .unwrap();
    // The app job runs the apps the plan names (its `if` reads `any_app`, as ci.yml's does).
    let ci = root.join(".gitea/workflows/ci.yml");
    std::fs::write(&ci, app_job_reads_any_app(&std::fs::read_to_string(&ci).unwrap())).unwrap();
    // A declared input owned by another project (user decision 161, 2026-11-29): the icons project owns `icons/tools/publish/`, and the
    // input marks ui's job (as tools/paddock-dev/src/packages/** marks ui's publish dry run).
    let inputs = root.join("docs/repo-graph.toml");
    let mut text = std::fs::read_to_string(&inputs).unwrap();
    text.push_str(
        "\n[[input]]\nname = \"ui-publish-dry-run\"\nfiles = [\"icons/tools/publish/**\"]\nreaches = [\"project:ui\"]\nadds = true\n",
    );
    std::fs::write(&inputs, text).unwrap();
    std::fs::create_dir_all(root.join("apps/x/app/src")).unwrap();
    std::fs::write(root.join("apps/x/app/src/main.spec.ts"), "it('runs', () => {});\n").unwrap();
    crate::golden::git(&root, &["add", "-A"]);
    crate::golden::git(&root, &["commit", "-q", "-m", "declarations"]);
    (keep, root)
}

/// The fixture's ci.yml with its app job's `if` reading `any_app`, written with LF whatever line endings the checkout gave it (the
/// planner reads YAML, so the line endings of the temporary repository do not matter).
fn app_job_reads_any_app(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace(
        "  app:\n    needs: [plan]\n",
        "  app:\n    needs: [plan]\n    if: ${{ needs.plan.outputs.any_app == 'true' }}\n",
    );
    assert!(text.contains("outputs.any_app"), "the fixture's app job");
    text
}

/// Run 9021 (nightly 1812), Windows: the checkout gives the fixture's ci.yml CRLF line endings (`* text=auto`), so an edit written
/// with `\n` found no app job. The edit holds for both line endings.
#[test]
fn the_app_job_edit_holds_for_a_crlf_checkout() {
    let lf = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/fixture/.gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    for text in [lf, crlf] {
        assert!(app_job_reads_any_app(&text).contains("    if: ${{ needs.plan.outputs.any_app == 'true' }}"));
    }
}

/// What the plan job of a dispatch with the parent as its base logs and writes, after one commit that writes `edit`.
fn plan_job(edit: &[(&str, &str)]) -> Value {
    plan_job_with(edit, &[], &[])
}

/// [`plan_job`] with files committed into the fixture before the change (`base`) and environment given the run (`env`, after the defaults).
fn plan_job_with(edit: &[(&str, &str)], base: &[(&str, String)], env: &[(&str, &str)]) -> Value {
    let (_keep, root) = fixture();
    if !base.is_empty() {
        for (path, text) in base {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        }
        crate::golden::git(&root, &["add", "-A"]);
        crate::golden::git(&root, &["commit", "-q", "-m", "base files"]);
    }
    for (path, text) in edit {
        std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        std::fs::write(root.join(path), text).unwrap();
    }
    crate::golden::git(&root, &["add", "-A"]);
    crate::golden::git(&root, &["commit", "-q", "-m", "change"]);
    let dir = tempfile::tempdir().unwrap();
    let mut program = crate::dev_bin::command();
    program.arg("plan").arg("--ci").current_dir(&root);
    for (k, _) in paddock_dev::process_env::vars() {
        if k.starts_with("GITHUB_") || k.starts_with("PLAN_") || k == "PADDOCK_PLAN_SELECTION" {
            program.env_remove(k);
        }
    }
    program
        .env("GITHUB_OUTPUT", dir.path().join("out"))
        .env("GITHUB_EVENT_NAME", "workflow_dispatch")
        .env("GITHUB_REF", "refs/heads/topic")
        .env("PLAN_BASE", "HEAD~1");
    for (k, v) in env {
        program.env(k, v);
    }
    let out = program.output().unwrap();
    let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let sha = regex::Regex::new(r"\b[0-9a-f]{40}\b").unwrap();
    let mask = |t: &str| sha.replace_all(t, "<sha>").to_string();
    let lines: Vec<String> = log
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("planner:") || l.starts_with("plan scope:") || l.starts_with("::warning::") || l.starts_with("::error::"))
        .map(mask)
        .collect();
    let outputs: serde_json::Map<String, Value> = std::fs::read_to_string(dir.path().join("out"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), json!(mask(v))))
        .collect();
    json!({"code": out.status.code(), "log": lines, "outputs": outputs})
}

#[test]
fn the_plan_job_log_and_outputs_under_the_graph_planner() {
    let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "plumbing-only-plans-the-smoke-set",
            vec![(
                ".gitea/actions/node-caches/action.yml",
                "name: node-caches\nruns:\n  using: composite\n  steps: []\n",
            )],
        ),
        (
            "test-only-passes-the-affected-spec",
            vec![("apps/x/app/src/main.spec.ts", "it('runs again', () => {});\n")],
        ),
        ("docs-only-plans-no-app", vec![("docs/readme.md", "# readme, edited\n")]),
        (
            "a-declared-input-owned-by-another-project-marks-its-job",
            vec![("icons/tools/publish/x.mjs", "export const x = 1;\n")],
        ),
        (
            "a-file-of-the-owner-outside-the-declared-input-does-not",
            vec![("icons/tools/make.mjs", "export const y = 1;\n")],
        ),
        (
            "app-code-plans-the-app-in-full",
            vec![("apps/x/app/src/main.ts", "export const changed = 1;\n")],
        ),
        ("unowned-plans-everything", vec![("Mystery", "an unowned file, edited\n")]),
    ];
    let mut got = serde_json::Map::new();
    for (name, edit) in &cases {
        got.insert(name.to_string(), plan_job(edit));
    }
    let got = Value::Object(got);
    // Checks that hold whatever is recorded (the golden cannot bless them away).
    let scope_of = |case: &str| -> paddock_dev::run_scope::Declared {
        let line = got[case]["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .find(|l| l.starts_with("plan scope:"))
            .unwrap()
            .to_string();
        paddock_dev::run_scope::read(&line).unwrap().unwrap()
    };
    let out = |case: &str, k: &str| got[case]["outputs"][k].as_str().map(str::to_string);
    for (case, _) in &cases {
        assert_eq!(got[case]["code"], 0, "{case}: {}", got[case]);
        assert!(
            got[case]["log"].as_array().unwrap().iter().any(|l| l == "planner: graph"),
            "{case}: {}",
            got[case]["log"]
        );
    }
    assert!(
        scope_of("plumbing-only-plans-the-smoke-set").ran.smoke.contains("app:x"),
        "{}",
        got["plumbing-only-plans-the-smoke-set"]
    );
    assert!(scope_of("test-only-passes-the-affected-spec").ran.affected.contains("app:x"));
    assert!(
        scope_of("test-only-passes-the-affected-spec").complete().is_err(),
        "an affected run is never complete"
    );
    assert_eq!(out("test-only-passes-the-affected-spec", "partial").as_deref(), Some("true"));
    assert!(out("docs-only-plans-no-app", "any_app").as_deref() == Some("false"));
    // Decision 161: a declared input that names a path another project owns marks the job of the declaring side; the positive
    // control is a file of the owner outside the input, which does not.
    assert_eq!(
        out("a-declared-input-owned-by-another-project-marks-its-job", "ui").as_deref(),
        Some("true"),
        "{}",
        got["a-declared-input-owned-by-another-project-marks-its-job"]
    );
    assert_eq!(
        out("a-file-of-the-owner-outside-the-declared-input-does-not", "ui").as_deref(),
        Some("false"),
        "{}",
        got["a-file-of-the-owner-outside-the-declared-input-does-not"]
    );
    assert_eq!(out("app-code-plans-the-app-in-full", "partial").as_deref(), Some("false"));
    assert!(scope_of("unowned-plans-everything").ran.smoke.is_empty() && scope_of("unowned-plans-everything").ran.affected.is_empty());
    if crate::golden::bless() {
        crate::golden::record(&golden(), &got);
        return;
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(golden()).unwrap_or_else(|_| "null".into())).unwrap();
    assert!(
        want == got,
        "{} changed; review, then run `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(plan_graph_ci::)'` and commit it:\n{}",
        golden().display(),
        serde_json::to_string_pretty(&got).unwrap()
    );
}

/// What `./dev plan --files <file>` (the plain plan, not the plan job) answers for one uncommitted new file of the fixture.
fn plain_plan(file: &str) -> Value {
    let (_keep, root) = fixture();
    std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
    std::fs::write(root.join(file), "export const x = 1;\n").unwrap();
    let mut program = crate::dev_bin::command();
    program.args(["plan", "--files", file]).current_dir(&root);
    let out = program.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str(text.lines().rev().find(|l| l.starts_with('{')).unwrap()).unwrap()
}

/// User decision 161 (2026-11-29): the plain `./dev plan --files` answers as the plan job does, so a declared input that names a
/// path another project owns marks the job of the declaring side there too (it answered `ui: false` from the rule tables, which read no
/// declared input but the markdown ones). The positive control is a file of the owner outside the input.
#[test]
fn the_plain_plan_marks_the_job_of_a_declared_input_owned_by_another_project() {
    assert_eq!(plain_plan("icons/tools/publish/x.mjs")["ui"], true);
    assert_eq!(plain_plan("icons/tools/make.mjs")["ui"], false);
}

/// The real tree's declaration (user decision 161, 2026-11-29): the publisher (`./dev packages publish`, `src/packages/`) is an input of
/// ui's publish dry run, read through the inputs accessor (ER-42). The positive control is another file of paddock-dev, which is not.
#[test]
fn the_real_tree_declares_the_publisher_as_an_input_of_uis_publish_dry_run() {
    use paddock_repo_graph::model::inputs::Target;
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let inputs = paddock_dev::repo_inputs::load(&root).unwrap();
    let reaches_ui = |f: &str| {
        inputs
            .inputs_of(f)
            .iter()
            .any(|i| i.reaches.iter().any(|t| *t == Target::Project("ui".to_string())))
    };
    assert!(reaches_ui("tools/paddock-dev/src/packages/x.rs"));
    assert!(
        !reaches_ui("tools/paddock-dev/src/plan.rs"),
        "a control: another file of paddock-dev is not an input of ui"
    );
}

/// The tier's registers as the repository has them, committed into the fixture: the audits' profile and the register.
fn tier_files() -> Vec<(&'static str, String)> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    ["docs/nightly-tier.toml", "tools/paddock-dev/.config/nextest.toml"]
        .iter()
        .map(|f| (*f, std::fs::read_to_string(repo.join(f)).unwrap()))
        .collect()
}

/// A landing's plan job (its token declares the landing, the base is the parent): what the paddock-dev legs and the output carry.
fn landing_tier(edit: &[(&str, &str)]) -> (Vec<Value>, String) {
    let got = plan_job_with(
        edit,
        &tier_files(),
        &[
            ("PADDOCK_DISPATCH_ID", "0345e2da38202bb6.full.landing"),
            ("PLAN_LANDING_BASE", "HEAD~1"),
            ("PLAN_BASE", ""),
        ],
    );
    let out = &got["outputs"];
    let legs: Vec<Value> = serde_json::from_str(out["paddock_dev_legs"].as_str().expect("the plan emits paddock-dev legs")).unwrap();
    (legs, out["tier_skip_checks"].as_str().unwrap_or_default().to_string())
}

#[test]
fn a_landing_of_prose_leaves_the_audits_and_the_scanning_checks_to_the_nightly_and_names_them_in_its_scope_line() {
    let (legs, checks) = landing_tier(&[("docs/readme.md", "# readme, edited again\n")]);
    assert!(!legs.is_empty());
    for leg in &legs {
        let skip = leg["tier_skip"].as_str().unwrap();
        assert!(skip.starts_with("not (") && skip.contains("check_c"), "{leg}");
    }
    assert_eq!(checks, "C30,C36,C37,C54,C71,C115");
    // The scope line names what was left out, so a tag refuses the run.
    let got = plan_job_with(
        &[("docs/readme.md", "# readme, edited again\n")],
        &tier_files(),
        &[
            ("PADDOCK_DISPATCH_ID", "0345e2da38202bb6.full.landing"),
            ("PLAN_LANDING_BASE", "HEAD~1"),
            ("PLAN_BASE", ""),
        ],
    );
    let scope = got["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|l| l.starts_with("plan scope:"))
        .unwrap()
        .to_string();
    assert!(
        scope.contains("\"tiered\":[") && scope.contains("dev-tool-audits") && scope.contains("conformance:C30"),
        "{scope}"
    );
}

#[test]
fn a_landing_of_source_or_a_new_file_runs_the_audits_and_the_checks() {
    // A source file: the audits stay out (no input), the checks run.
    let (legs, checks) = landing_tier(&[("apps/x/app/src/main.ts", "export const changed = 2;\n")]);
    assert!(legs.iter().all(|l| l["tier_skip"].as_str().unwrap().starts_with("not (")));
    assert_eq!(checks, "");
    // A new file, even a doc: the audits run (a new file can break an ownership audit), the prose checks are still left out.
    let (legs, checks) = landing_tier(&[("docs/new-register.toml", "x = 1\n")]);
    assert!(
        legs.iter().all(|l| l["tier_skip"] == ""),
        "a new file and a docs/*.toml input run the audits: {legs:?}"
    );
    assert_eq!(checks, "");
}
