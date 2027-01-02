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
    x["checks"] = json!(["cd apps/x/app", "npx ng test --watch=false --coverage"]);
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
    // input marks the job of `tools`.
    let inputs = root.join("docs/repo-graph.toml");
    let mut text = std::fs::read_to_string(&inputs).unwrap();
    text.push_str(
        "\n[[input]]\nname = \"another-projects-input\"\nfiles = [\"icons/tools/publish/**\"]\nreaches = [\"project:tools\"]\nadds = true\n",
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
    plan_job_with(edit, &[]).0
}

/// The same with more variables of the plan step, and all that it said.
fn plan_job_with(edit: &[(&str, &str)], more: &[(&str, &str)]) -> (Value, String) {
    let (_keep, root) = fixture();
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
        .env("GITHUB_REF", "refs/heads/topic");
    program.env("PLAN_BASE", "HEAD~1").envs(more.iter().copied());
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
    (json!({"code": out.status.code(), "log": lines, "outputs": outputs}), log)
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
        out("a-declared-input-owned-by-another-project-marks-its-job", "tools").as_deref(),
        Some("true"),
        "{}",
        got["a-declared-input-owned-by-another-project-marks-its-job"]
    );
    assert_eq!(
        out("a-file-of-the-owner-outside-the-declared-input-does-not", "tools").as_deref(),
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

/// A tag asks for real Windows (roadmap 2144). This fixture has no `hostTests`, so nothing narrows the Mac: only the missing Windows jobs say that
/// a whole run by hand isn't full.
#[test]
fn a_whole_run_without_windows_is_complete_but_not_full_for_a_tag() {
    let scope = |more: &[(&str, &str)]| {
        let more = [&[("PLAN_BASE", "")], more].concat();
        let (got, said) = plan_job_with(&[("docs/readme.md", "# readme, edited\n")], &more);
        let declared = paddock_dev::run_scope::read(&said).expect(&said).unwrap();
        let windows = got["outputs"]["crate_legs"].as_str().unwrap().contains("windows-latest");
        assert!(declared.need_whole && declared.complete().is_ok(), "{said}");
        (windows, declared.ran.os_full)
    };
    assert_eq!(scope(&[]), (false, false), "by day");
    assert_eq!(scope(&[("PLAN_FULL_OS", "true")]), (true, true), "the same run with every system");
}

/// The run on real Windows after a landing (roadmap 2144) has legs there only, and its line names Windows: nobody takes it for a complete run. The
/// server knows no run of main yet, so the run tests everything on it.
#[test]
fn a_run_after_a_landing_has_windows_only_and_is_never_complete() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        crate::ci_dispatch_landing::serve(listener, |_, _| {
            ("200 OK", json!({"total_count": 0, "workflow_runs": []}).to_string())
        });
    });
    let more = [
        ("PLAN_BASE", ""),
        ("PLAN_WINDOWS", "true"),
        ("PLAN_TOKEN", "none"),
        ("GITHUB_SERVER_URL", &server),
        ("GITHUB_REPOSITORY", "t/r"),
    ];
    let (got, said) = plan_job_with(&[("docs/readme.md", "# readme, edited\n")], &more);
    let declared = paddock_dev::run_scope::read(&said).expect(&said).unwrap();
    assert_eq!(declared.os.as_deref(), Some("windows"), "{said}");
    let refused = declared.complete().unwrap_err();
    assert!(refused.contains("(windows)") && declared.lands().is_err(), "{said}");
    assert!(!declared.ran.os_full && !declared.need.os_full, "{said}");
    let legs: Vec<Value> = serde_json::from_str(got["outputs"]["crate_legs"].as_str().unwrap()).unwrap();
    assert!(!legs.is_empty() && legs.iter().all(|l| l["os"] == "windows-latest"), "{legs:?}");
    assert_eq!(got["outputs"]["rerun_jobs"], r#"["crate","paddock-dev"]"#, "{said}");
    assert!(
        said.contains("no green run on real Windows among main's newest runs: everything"),
        "{said}"
    );
}

/// The plan job itself reads which tests failed in the run that it is given, and a leg gets them in a field of its own (roadmap 1994). All else
/// is as without that run, the declared scope too: a run is judged by the whole leg, never by what went first.
#[test]
fn the_plan_job_puts_the_tests_that_failed_last_into_their_leg_and_changes_nothing_else() {
    let edit = [("apps/x/app/src/main.ts", "export const changed = 1;\n")];
    let plain = plan_job(&edit);
    // The log of a real app job whose test failed, as the server gave it.
    let log = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs/trial-stopped-after-a-flaky-test/log-70921.txt"),
    )
    .unwrap();
    let run = json!({"id": 41, "path": "ci.yml@refs/heads/topic", "head_branch": "topic", "head_sha": "a".repeat(40), "status": "completed",
        "conclusion": "failure", "event": "workflow_dispatch"});
    let job = |id: u64, name: &str, ended: &str| {
        json!({"id": id, "run_id": 41, "name": name, "status": "completed", "conclusion": ended,
            "steps": [{"name": "Run ./.gitea/actions/app-gates", "conclusion": ended}]})
    };
    let jobs =
        json!({"total_count": 2, "jobs": [job(1, "plan (affected projects)", "success"), job(2, "app x (ubuntu-latest)", "failure")]});
    let scope = plain["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|l| l.starts_with("plan scope:"))
        .unwrap();
    // The fixture's app job has no name of its own; ci.yml's names the app and the machine.
    let mut scope: Value = serde_json::from_str(scope.trim_start_matches("plan scope:")).unwrap();
    scope["expected"]["app x (ubuntu-latest)"] = json!({"job": "app", "leg": {"app": "x", "os": "ubuntu-latest"}, "projects": ["apps"]});
    let plan = format!("2026-12-31T00:59:00.0000000Z Job: plan\n2026-12-31T00:59:01.0000000Z plan scope: {scope}\n");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        crate::ci_dispatch_landing::serve(listener, |first, _| match first {
            f if f.contains("/jobs/2/logs") => ("200 OK", log.clone()),
            f if f.contains("/jobs/1/logs") => ("200 OK", plan.to_string()),
            f if f.contains("/runs/41/jobs") => ("200 OK", jobs.to_string()),
            f if f.contains("/runs/41") => ("200 OK", run.to_string()),
            _ => ("404 Not Found", "{}".to_string()),
        });
    });
    let with = |run: &str| {
        plan_job_with(
            &edit,
            &[
                ("PLAN_FAILED_FIRST", run),
                ("PLAN_TOKEN", "none"),
                ("GITHUB_SERVER_URL", &server),
                ("GITHUB_REPOSITORY", "t/r"),
            ],
        )
    };
    let legs = |got: &Value| -> Vec<Value> { serde_json::from_str(got["outputs"]["apps"].as_str().unwrap()).unwrap() };
    let (mut got, said) = with("41");
    let mut apps = legs(&got);
    let first: Vec<Value> = apps
        .iter_mut()
        .map(|l| l.as_object_mut().unwrap().remove("first").unwrap_or(Value::Null))
        .collect();
    let linux = apps.iter().position(|l| l["os"] == "ubuntu-latest").unwrap();
    for (i, first) in first.iter().enumerate() {
        let want = if i == linux {
            json!("(binary_id(=pitcrew-service) & test(=process::tests::stops_a_tool_that_hangs))")
        } else {
            Value::Null
        };
        assert_eq!(*first, want, "leg {i}: {said}");
    }
    got["outputs"]["apps"] = json!(serde_json::to_string(&apps).unwrap());
    let mut want = plain.clone();
    want["outputs"]["apps"] = json!(serde_json::to_string(&legs(&plain)).unwrap());
    assert_eq!(got, want);

    // A run that can't be read is said, and the plan is what it is without one.
    let (lost, _) = with("40");
    assert_eq!((&lost["code"], &lost["outputs"]), (&json!(0), &plain["outputs"]));
    let said = lost["log"].to_string();
    assert!(said.contains("which tests failed last is not known"), "{said}");
}

/// A project or an app that no job tests made the run green and "complete". The plan job refuses it now and names it, also when it can't
/// read the graph and plans everything.
#[test]
fn the_plan_job_is_red_for_a_project_or_an_app_that_nobody_tests() {
    let inputs =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/rules/extra/docs/repo-graph.toml")).unwrap();
    let more = |line: &str| format!("{inputs}\n[[project]]\nid = \"pictures\"\n{line}\n");
    let (silent, said, half) = (
        more("folder = \"pictures\""),
        more("folder = \"pictures\"\nno_job = \"nobody builds them\""),
        more(""),
    );
    let declared = |text: &'static str| ("docs/repo-graph.toml", text);
    let (silent, said, half) = (leak(silent), leak(said), leak(half));
    // An unknown field of `graph`: the contract is read, the graph of the repository is not.
    let no_graph = (
        "apps/x/paddock.ci.json",
        r#"{"cargo": ".", "checks": ["true"], "graph": {"wrong": 1}}"#,
    );
    let bare = ("apps/y/paddock.ci.json", r#"{"$comment": "docs only"}"#);
    let both = ("apps/y/paddock.ci.json", r#"{"noJob": "docs only", "checks": ["true"]}"#);
    for (what, edit, word) in [
        (
            "a project",
            vec![declared(silent)],
            Some("the project pictures of docs/repo-graph.toml has no CI job"),
        ),
        ("a project with its reason", vec![declared(said)], None),
        (
            "a project, and no graph",
            vec![declared(silent), no_graph],
            Some("the project pictures of docs/repo-graph.toml has no CI job"),
        ),
        ("no graph", vec![no_graph], None),
        (
            "projects that can't be read",
            vec![declared(half)],
            Some("docs/repo-graph.toml: project \"pictures\" has no folder"),
        ),
        (
            "a ci.yml that can't be read",
            vec![(".gitea/workflows/ci.yml", "jobs:\n")],
            Some("which projects a CI job tests is not known"),
        ),
        ("an app with a comment only", vec![bare], Some("the app y gives CI nothing to run")),
        ("an app with a reason and with CI", vec![both], Some("the app y has CI, so noJob")),
    ] {
        let (got, all) = plan_job_with(&edit, &[]);
        assert_eq!(got["code"] == json!(0), word.is_none(), "{what}: {all}");
        assert!(all.contains(word.unwrap_or("planner: graph")), "{what}: {all}");
        if edit.contains(&no_graph) && word.is_none() {
            assert!(all.contains("the repository graph could not be read"), "{what}: {all}");
        }
    }
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// The push of a branch is planned with main's tool, which doesn't know a job that the branch adds: that plan stays as it is.
#[test]
fn the_plan_of_a_push_says_nothing_of_a_project_without_a_job() {
    let (_keep, root) = fixture();
    let inputs = root.join("docs/repo-graph.toml");
    let text = std::fs::read_to_string(&inputs).unwrap();
    std::fs::write(&inputs, format!("{text}\n[[project]]\nid = \"pictures\"\nfolder = \"pictures\"\n")).unwrap();
    crate::golden::git(&root, &["commit", "-qam", "a project that this tool doesn't know"]);
    let mut program = crate::dev_bin::command();
    let out = program.args(["plan", "HEAD~1"]).current_dir(&root).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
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
    assert_eq!(plain_plan("icons/tools/publish/x.mjs")["tools"], true);
    assert_eq!(plain_plan("icons/tools/make.mjs")["tools"], false);
}
