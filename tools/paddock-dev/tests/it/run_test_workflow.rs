//! `run-test.yml` takes exactly the inputs `./dev ci run-test` sends (`run_test::INPUTS`, plus the dispatch token), and each one is wired:
//! read by the job through `env:` (never spliced into a script), the count and the filter reach `cargo nextest run --stress-count .. -E ..`
//! under the `ci` profile with no retry, and the artifact has the name the report looks for. Read through the YAML parser, not text
//! matching (ER-42).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::ci_runs::run_test::{ARTIFACT, INPUTS, WORKFLOW};
use yaml_rust2::{Yaml, YamlLoader};

fn workflow() -> String {
    crate::workflow_steps::workflows()
        .into_iter()
        .find(|(name, _)| name == WORKFLOW)
        .unwrap_or_else(|| panic!("{WORKFLOW} is not in .gitea/workflows"))
        .1
}

/// Every string under `y`.
fn strings(y: &Yaml, out: &mut Vec<String>) {
    match y {
        Yaml::String(s) => out.push(s.clone()),
        Yaml::Array(a) => a.iter().for_each(|i| strings(i, out)),
        Yaml::Hash(h) => h.iter().for_each(|(k, v)| {
            strings(k, out);
            strings(v, out);
        }),
        _ => {}
    }
}

/// The job only reads the code, and its credentials reach no foreign code (the check every workflow passes: `job_credentials.rs`).
fn credential_problems(doc: &Yaml) -> Vec<String> {
    let mut p = Vec::new();
    let allowed: Vec<(Option<&str>, Option<&str>)> = doc["permissions"]
        .as_hash()
        .map(|h| h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect())
        .unwrap_or_default();
    if allowed != [(Some("contents"), Some("read"))] {
        p.push(format!(
            "the job token's permissions are {allowed:?}; the job only reads the code (contents: read)"
        ));
    }
    let found = crate::job_credentials::problems(doc, &crate::job_credentials::Shared::of_the_tree());
    if found.jobs.len() != 1 {
        p.push(format!(
            "the credential check judged the jobs {:?}, not the one of this workflow",
            found.jobs
        ));
    }
    p.extend(found.problems);
    p
}

/// What is wrong with the wiring of `text`; empty when it is right.
fn problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut p = credential_problems(doc);
    let declared: Vec<String> = doc["on"]["workflow_dispatch"]["inputs"]
        .as_hash()
        .map(|h| h.keys().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut want: Vec<String> = INPUTS.iter().map(|s| s.to_string()).chain(["dispatch_id".to_string()]).collect();
    want.sort();
    let mut got = declared.clone();
    got.sort();
    if got != want {
        p.push(format!("declared inputs {got:?}, the tool sends {want:?}"));
    }
    if !doc["run-name"].as_str().is_some_and(|r| r.contains("inputs.dispatch_id")) {
        p.push("run-name does not show the dispatch_id (the tool finds its run by it)".into());
    }
    let jobs = doc["jobs"].as_hash().cloned().unwrap_or_default();
    if jobs.len() != 1 {
        p.push(format!("{} jobs; the report reads exactly one", jobs.len()));
    }
    for (_, job) in jobs {
        let mut all = Vec::new();
        strings(&job, &mut all);
        let env = &job["env"];
        for (input, var) in [
            ("workspace", "WORKSPACE"),
            ("filter", "FILTER"),
            ("stress", "STRESS"),
            ("load", "LOAD"),
            ("app", "APP"),
            ("spec", "SPEC"),
            ("project", "PROJECT"),
        ] {
            if env[var].as_str() != Some(&format!("${{{{ inputs.{input} }}}}")) {
                p.push(format!("job env {var} is not the input {input}"));
            }
        }
        if !all.iter().any(|s| s.contains("inputs.os")) {
            p.push("the input os chooses no runner".into());
        }
        let steps = job["steps"].as_vec().cloned().unwrap_or_default();
        for s in &steps {
            if let Some(run) = s["run"].as_str()
                && run.contains("${{")
            {
                p.push(format!(
                    "step {:?} splices an expression into its script; pass it through env:",
                    s["name"].as_str().unwrap_or("?")
                ));
            }
        }
        for s in steps.iter().filter(|s| s["uses"].as_str() == Some("./.gitea/actions/setup-rust")) {
            let browser = s["if"].as_str() != Some("inputs.app == ''");
            let mut with = Vec::new();
            strings(&s["with"], &mut with);
            if browser && (s["with"]["sccache-backend"].as_str() != Some("local") || with.iter().any(|w| w.contains("s3"))) {
                p.push("a browser run sets up the shared compile cache: use sccache-backend: local and pass no key of the store".into());
            }
        }
        let nextest: Vec<&str> = steps
            .iter()
            .filter_map(|s| s["run"].as_str())
            .flat_map(str::lines)
            .filter(|l| !l.trim_start().starts_with('#') && l.contains("ci stress-load"))
            .collect();
        match nextest.as_slice() {
            [line] => {
                let step = steps.iter().find(|s| s["run"].as_str().is_some_and(|r| r.contains(line)));
                if step.is_none_or(|s| s["env"]["ACTIONS_RUNTIME_TOKEN"].as_str() != Some("")) {
                    p.push("the tests see the runner's cache token: set ACTIONS_RUNTIME_TOKEN: '' in the step's env".into());
                }
                // The nextest flags themselves (--profile ci, --retries 0, --no-tests=fail, --stress-count) are the command's, checked by its
                // own tests (`stress_load::tests`); here the line must hand it every input.
                for want in [
                    "--workspace \"$WORKSPACE\"",
                    "--filter \"$FILTER\"",
                    "--stress \"$STRESS\"",
                    "--load \"$LOAD\"",
                ] {
                    if !line.contains(want) {
                        p.push(format!("the nextest line lacks {want}"));
                    }
                }
            }
            other => p.push(format!("{} nextest lines; one runs the stress", other.len())),
        }
        let browser: Vec<(&str, &str)> = steps
            .iter()
            .filter_map(|s| Some((s["if"].as_str().unwrap_or_default(), s["run"].as_str()?)))
            .flat_map(|(cond, run)| run.lines().map(move |l| (cond, l)))
            .filter(|(_, l)| l.contains("ci browser-repeat"))
            .collect();
        match browser.as_slice() {
            [(cond, line)] => {
                for want in [
                    "--app \"$APP\"",
                    "--spec \"$SPEC\"",
                    "--project \"$PROJECT\"",
                    "--repeats \"$STRESS\"",
                ] {
                    if !line.contains(want) {
                        p.push(format!("the browser-repeat line lacks {want}"));
                    }
                }
                if !cond.contains("success()") || !cond.contains("inputs.app != ''") {
                    p.push(format!("the browser step's condition {cond:?} is not a checked browser request"));
                }
            }
            other => p.push(format!("{} browser-repeat lines; one repeats the browser test", other.len())),
        }
        let uploads: Vec<&Yaml> = steps
            .iter()
            .filter(|s| s["uses"].as_str().is_some_and(|u| u.contains("upload-artifact")))
            .collect();
        if !uploads.iter().any(|s| s["with"]["name"].as_str() == Some(ARTIFACT)) {
            p.push(format!("no step uploads the artifact {ARTIFACT}"));
        }
    }
    p
}

#[test]
fn the_workflow_takes_and_wires_exactly_the_inputs_the_tool_sends() {
    assert_eq!(problems(&workflow()), Vec::<String>::new());
}

#[test]
fn a_missing_input_an_unwired_one_a_spliced_one_and_a_retry_are_found() {
    let real = workflow();
    // Positive controls (ER-33): each break of the real file is seen.
    let cases = [
        (real.replacen("      stress:\n", "      count:\n", 1), "declared inputs"),
        (
            real.replacen("FILTER: ${{ inputs.filter }}", "FILTER: test(=x)", 1),
            "job env FILTER",
        ),
        (real.replacen("--load \"$LOAD\"", "--load 0", 1), "--load"),
        (
            real.replacen("--filter \"$FILTER\"", "--filter \"${{ inputs.filter }}\"", 1),
            "splices an expression",
        ),
        (real.replacen("SPEC: ${{ inputs.spec }}", "SPEC: x", 1), "job env SPEC"),
        (
            real.replacen("--repeats \"$STRESS\"", "--repeats 1", 1),
            "the browser-repeat line lacks",
        ),
        (
            real.replacen(&format!("name: {ARTIFACT}"), "name: results", 1),
            "uploads the artifact",
        ),
        (real.replacen("\npermissions:\n  contents: read\n", "\n", 1), "permissions are"),
        (
            real.replacen("\npermissions:\n  contents: read\n", "\npermissions:\n  contents: write\n", 1),
            "permissions are",
        ),
        (
            real.replacen(
                "      CARGO_TERM_COLOR: never\n",
                "      PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n      CARGO_TERM_COLOR: never\n",
                1,
            ),
            "every step sees BUILD_INPUTS_TOKEN",
        ),
        (
            real.replacen(
                "          ACTIONS_RUNTIME_TOKEN: ''\n        run: npm ci",
                "          ACTIONS_RUNTIME_TOKEN: ''\n          PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n        run: npm ci",
                1,
            ),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (
            real.replacen(
                "          ACTIONS_RUNTIME_TOKEN: ''\n        run: npm ci",
                "          X: ''\n        run: npm ci",
                1,
            ),
            "\"Install\" runs package code or comes after it and sees the runner's cache token",
        ),
        (
            real.replacen("          ACTIONS_RUNTIME_TOKEN: ''\n        run: |", "          X: ''\n        run: |", 1),
            "the tests see the runner's cache token",
        ),
        (
            real.replacen("          sccache-backend: local\n", "          sccache-backend: s3\n", 1),
            "a browser run sets up the shared compile cache",
        ),
        (
            real.replacen(
                "      - uses: ./.gitea/actions/setup-rust\n        if: inputs.app == ''\n        env:\n          PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n",
                "      - uses: ./.gitea/actions/setup-rust\n        if: inputs.app == ''\n",
                1,
            ),
            "setup-rust makes ./dev without its download credential",
        ),
        (
            real.replacen(
                "      - uses: ./.gitea/actions/setup-rust\n        if: inputs.app != ''\n        env:\n          PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n",
                "      - uses: ./.gitea/actions/setup-rust\n        if: inputs.app != ''\n",
                1,
            ),
            "setup-rust makes ./dev without its download credential",
        ),
    ];
    for (text, want) in cases {
        assert_ne!(text, real, "the break for {want:?} changed nothing: the file moved on");
        let found = problems(&text);
        assert!(found.iter().any(|f| f.contains(want)), "{want:?} not found in {found:?}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// ER-62, ER-22: run-test builds a workspace's tests as CI's leg of that workspace does. Run-test run 10955 (job 78227) built `crates`
// without `--all-features`, which ci.yml's crates leg passes, and failed to compile a test that needs the `test-seams` feature. The
// build flags of a workspace's tests live once, in its contract (`nextestArgs`, read by `contract::nextest_args`), and every leg that
// runs those tests, and run-test, splices `./dev ci nextest-args --workspace <ws>`: none names a build flag of its own.

/// One leg that runs a workspace's tests: the file, the job (`None` for a composite action), the step's name and the `--workspace`
/// value its `ci nextest-args` call names.
const LEGS: [(&str, Option<&str>, &str, &str); 4] = [
    (
        ".gitea/workflows/ci.yml",
        Some("crate"),
        "Tests (workspace, every feature)",
        "crates",
    ),
    (".gitea/workflows/ci.yml", Some("paddock-dev"), "Tests", "tools/paddock-dev"),
    (
        ".gitea/actions/app-gates/action.yml",
        None,
        "Rust (${{ inputs.app }}; fmt, clippy, tests on the mock runtime, deny)",
        "\"$CARGO_DIR\"",
    ),
    (
        ".gitea/workflows/run-test.yml",
        Some("run-test"),
        "Tests (stress)",
        "\"$WORKSPACE\"",
    ),
];

/// Cargo flags that change what a test build compiles: only the contract's `nextestArgs` may carry them.
const BUILD_FLAGS: [&str; 7] = [
    "--all-features",
    "--features",
    "--no-default-features",
    "--target",
    "--release",
    "--cargo-profile",
    "-F",
];

fn repo_root() -> std::path::PathBuf {
    crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The `run` script of the step `step` of `job` (or of the composite action's `runs`) in the YAML `text`.
fn step_script(text: &str, job: Option<&str>, step: &str) -> Option<String> {
    let doc = &YamlLoader::load_from_str(text).ok()?[0];
    let steps = match job {
        Some(j) => doc["jobs"][j]["steps"].as_vec()?.clone(),
        None => doc["runs"]["steps"].as_vec()?.clone(),
    };
    steps
        .iter()
        .find(|s| s["name"].as_str() == Some(step))
        .and_then(|s| s["run"].as_str().map(str::to_string))
}

/// What is wrong with one leg's script; empty when it takes its build flags from the contract and names none of its own.
fn leg_problems(script: &str, workspace: &str, with_config: bool) -> Vec<String> {
    let mut p = Vec::new();
    let call = format!("ci nextest-args --workspace {workspace}");
    let calls: Vec<&str> = script.lines().filter(|l| l.contains("ci nextest-args")).collect();
    match calls.as_slice() {
        [line] if line.contains(&call) => {
            if line.contains("--with-config") != with_config {
                p.push(format!(
                    "its call {} --with-config: {line}",
                    if with_config { "lacks" } else { "has" }
                ));
            }
        }
        [line] => p.push(format!("its `ci nextest-args` names another workspace than {workspace}: {line}")),
        other => p.push(format!(
            "{} `ci nextest-args` calls; one gives the leg its build flags",
            other.len()
        )),
    }
    if !script.contains("\"${nextest_args[@]}\"") {
        p.push("the flags `ci nextest-args` printed (nextest_args) reach no cargo command".into());
    }
    // The nextest commands only: another tool's flags (`cargo deny --all-features`) are not a test build.
    let words: Vec<&str> = script
        .lines()
        .filter(|l| l.contains("cargo nextest") && !l.trim_start().starts_with('#'))
        .flat_map(|l| l.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '"' || c == '\''))
        .collect();
    for flag in BUILD_FLAGS {
        if words.iter().any(|w| *w == flag || w.starts_with(&format!("{flag}="))) {
            p.push(format!(
                "it names the build flag {flag} itself; it belongs in the workspace's nextestArgs"
            ));
        }
    }
    for line in script.lines().filter(|l| l.contains("cargo nextest run")) {
        if !line.contains("--profile ci") {
            p.push(format!("a nextest run without --profile ci: {}", line.trim()));
        }
    }
    p
}

fn all_leg_problems(read: impl Fn(&str) -> String) -> Vec<String> {
    let mut out = Vec::new();
    for (file, job, step, ws) in LEGS {
        let Some(script) = step_script(&read(file), job, step) else {
            out.push(format!("{file}: no step {step:?}"));
            continue;
        };
        let run_test = file.ends_with(WORKFLOW);
        if run_test {
            // run-test's leg is `./dev ci stress-load` (decision 851): it builds and runs the selection itself, with the workspace
            // contract's flags and config read in-process (`stress_load::flags`, its own tests) and the job's credentials dropped from
            // every cargo it starts. The workflow must name the workspace; the rest is the command's.
            let line = script
                .lines()
                .find(|l| !l.trim_start().starts_with('#') && l.contains("ci stress-load"))
                .unwrap_or_default();
            if !line.contains("--workspace \"$WORKSPACE\"") {
                out.push(format!(
                    "{file}: its stress-load call does not take --workspace \"$WORKSPACE\": {line}"
                ));
            }
            if script
                .lines()
                .any(|l| !l.trim_start().starts_with('#') && l.contains("cargo nextest"))
            {
                out.push(format!(
                    "{file}: it starts cargo nextest itself; the stress-load command runs every nextest of the leg"
                ));
            }
            continue;
        }
        for p in leg_problems(&script, ws, run_test) {
            out.push(format!("{file} {step:?}: {p}"));
        }
    }
    out
}

fn read_real(file: &str) -> String {
    std::fs::read_to_string(repo_root().join(file)).unwrap().replace("\r\n", "\n")
}

#[test]
fn run_test_and_every_ci_test_leg_take_the_build_flags_from_the_workspace_contract() {
    assert_eq!(all_leg_problems(read_real), Vec::<String>::new());
}

#[test]
fn a_leg_with_a_flag_of_its_own_or_without_the_contract_s_flags_is_found() {
    // Positive controls (ER-33): each break of the real files is seen.
    let cases: [(&str, &str, &str, &str); 3] = [
        // run-test starts its own cargo again, outside the command that reads the contract (the defect of run 10955).
        (
            ".gitea/workflows/run-test.yml",
            "ci stress-load --workspace \"$WORKSPACE\"",
            "ci stress-load --workspace crates",
            "does not take --workspace",
        ),
        // A CI leg that names a feature flag itself again.
        (
            ".gitea/workflows/ci.yml",
            "cargo nextest run \"${sel[@]}\"",
            "cargo nextest run \"${sel[@]}\" --all-features",
            "--all-features",
        ),
        // A leg that asks for another workspace's flags.
        (
            ".gitea/workflows/ci.yml",
            "--workspace tools/paddock-dev",
            "--workspace crates",
            "another workspace",
        ),
    ];
    for (file, from, to, want) in cases {
        let real = read_real(file);
        let broken = real.replacen(from, to, 1);
        assert_ne!(broken, real, "the break for {want:?} changed nothing: the file moved on");
        let found = all_leg_problems(|f| if f == file { broken.clone() } else { read_real(f) });
        assert!(found.iter().any(|f| f.contains(want)), "{want:?} not found in {found:?}");
    }
}

#[test]
fn the_contract_gives_each_workspace_its_build_flags() {
    use paddock_dev::ci_run::contract::nextest_args;
    let root = repo_root();
    assert_eq!(nextest_args(&root, "crates", false).unwrap(), ["--all-features"]);
    assert_eq!(nextest_args(&root, "tools/paddock-dev", false).unwrap(), Vec::<String>::new());
    // No contract names tools/throttle's workspace (ci.yml's quick job runs it plainly): no flags.
    assert_eq!(nextest_args(&root, "tools/throttle", false).unwrap(), Vec::<String>::new());
    // A demo's tests run under the shared nextest configuration its contract names, relative to its workspace folder.
    assert_eq!(
        nextest_args(&root, "apps/shell-demo/src-tauri", true).unwrap(),
        ["--config-file", "../../../crates/.config/nextest-demos.toml"]
    );
    assert_eq!(
        nextest_args(&root, "apps/shell-demo/src-tauri", false).unwrap(),
        Vec::<String>::new()
    );
    assert!(nextest_args(&root, "../outside", false).is_err());
}

/// The crate-coverage query (C37's member-tested half) reads the workflow text: a leg that splices the contract's flags reads with them in
/// place, so moving `--all-features` into `crates/paddock.ci.json` leaves every member covered.
#[test]
fn a_reader_of_the_workflow_text_sees_the_contract_s_flags_in_place() {
    use paddock_dev::ci_run::contract::{NEXTEST_ARGS_SPLICE, expand_nextest_args};
    let root = repo_root();
    let line = format!("cargo nextest run \"${{sel[@]}}\" {NEXTEST_ARGS_SPLICE} --profile ci");
    assert_eq!(
        expand_nextest_args(&root, "crates", &line).unwrap(),
        "cargo nextest run \"${sel[@]}\" --all-features --profile ci"
    );
    assert_eq!(
        expand_nextest_args(&root, "tools/paddock-dev", &line).unwrap(),
        "cargo nextest run \"${sel[@]}\" --profile ci"
    );
    // The real crates leg splices exactly this text (else the query would read it without its flags).
    let ci = read_real(".gitea/workflows/ci.yml");
    let leg = step_script(&ci, Some("crate"), "Tests (workspace, every feature)").unwrap();
    assert!(
        leg.lines()
            .any(|l| l.contains("cargo nextest run") && l.contains(NEXTEST_ARGS_SPLICE))
    );
}

/// nextest writes its store under `<workspace>/target/nextest` whatever `build.target-dir` says (docs/lessons.md): the step that collects the
/// results reads that folder through the one reader, never a path of the build folder's (four green Windows runs logged "no JUnit report"),
/// and the test step removes an earlier report first.
#[test]
fn the_results_step_reads_the_workspaces_nextest_folder_and_the_test_step_removes_the_old_report() {
    let collect = step_script(&workflow(), Some("run-test"), "Collect the results").unwrap();
    // The reader looks in the workspace's own folder (`--discover <workspace>`, where nextest writes) and, as a second place, in the build
    // folder; it is the one reader (`ci test-results collect`), so no step names a report path of the build folder itself.
    assert!(
        collect.contains("ci test-results collect --discover") && collect.contains("/$WORKSPACE"),
        "{collect}"
    );
    assert!(
        !collect.contains("PADDOCK_BUILD_FOLDER/nextest") && !collect.contains("target/nextest/ci/junit.xml"),
        "{collect}"
    );
    // The report of an earlier run is removed by the command itself (`stress_load::STALE_REPORT`, its own test), not by shell here.
    let tests = step_script(&workflow(), Some("run-test"), "Tests (stress)").unwrap();
    assert!(tests.contains("ci stress-load --workspace"), "{tests}");
    assert!(!tests.contains("rm -f"), "no inline shell removes the report: {tests}");
}

/// The workflow's own check of its inputs (a run can be started by hand), run as the job runs it, against the tool's: both take and refuse
/// the same browser requests.
#[cfg(unix)]
#[test]
fn the_workflows_input_check_takes_and_refuses_the_browser_requests_the_tool_does() {
    use paddock_dev::ci_runs::run_test::browser;
    let script = step_script(&workflow(), Some("run-test"), "Check the inputs").unwrap();
    let dir = tempfile::tempdir().unwrap();
    // per-item: each request is one start of the script under test
    let taken = |os: &str, ws: &str, app: &str, spec: &str, project: &str, count: &str| {
        let mut cmd = paddock_testkit::TestCommand::new("bash");
        cmd.args(["-eo", "pipefail", "-c", &script]).current_dir(dir.path()).envs([
            ("OS", os),
            ("WORKSPACE", ws),
            ("FILTER", ""),
            ("APP", app),
            ("SPEC", spec),
            ("PROJECT", project),
            ("STRESS", count),
            ("LOAD", "1"),
        ]);
        let out = cmd.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.success(),
            !said.contains("::error::"),
            "a refusal says why: {said} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.status.success()
    };
    let good = ("dyno", "e2e/flows.spec.ts:743", "webkit");
    assert!(taken("linux", "", good.0, good.1, good.2, "100"));
    let requests = [
        good,
        ("shell-demo", "a.mjs:1", "gallery-webkit"),
        ("", good.1, good.2),
        ("../dyno", good.1, good.2),
        ("-dyno", good.1, good.2),
        ("dy/no", good.1, good.2),
        ("dyno;id", good.1, good.2),
        (good.0, "", good.2),
        (good.0, "e2e/flows.spec.ts", good.2),
        (good.0, "e2e/flows.spec.ts:", good.2),
        (good.0, "e2e/flows.spec.ts:0", good.2),
        (good.0, "e2e/flows.spec.ts:07", good.2),
        (good.0, "e2e/flows.spec.ts:7x", good.2),
        (good.0, "e2e/flows.spec.ts:7:8", good.2),
        (good.0, "e2e/flows.md:7", good.2),
        (good.0, "/e2e/flows.spec.ts:7", good.2),
        (good.0, "e2e/../flows.spec.ts:7", good.2),
        (good.0, "e2e//flows.spec.ts:7", good.2),
        (good.0, "e2e/.x/flows.spec.ts:7", good.2),
        (good.0, "e2e/-x.spec.ts:7", good.2),
        (good.0, "--config=x.ts:7", good.2),
        (good.0, "e2e/$(id).spec.ts:7", good.2),
        (good.0, "e2e/a b.spec.ts:7", good.2),
        (good.0, "e2e/a\nb.spec.ts:7", good.2),
        (good.0, good.1, ""),
        (good.0, good.1, "web kit"),
        (good.0, good.1, "-x"),
        (good.0, good.1, "*"),
    ];
    for (app, spec, project) in requests {
        assert_eq!(
            taken("linux", "", app, spec, project, "3"),
            browser::parse(app, spec, project).is_ok(),
            "{app:?} {spec:?} {project:?}"
        );
    }
    let most = browser::MAX_REPEATS;
    for (count, ok) in [
        (most.to_string(), true),
        ((most + 1).to_string(), false),
        ("0".into(), false),
        ("-1".into(), false),
        ("3x".into(), false),
        ("99999999999999999999".into(), false),
    ] {
        assert_eq!(taken("linux", "", good.0, good.1, good.2, &count), ok, "{count}");
    }
    assert!(!taken("macos", "", good.0, good.1, good.2, "3"), "no Playwright browser there");
    assert!(!taken("linux", "crates", good.0, good.1, good.2, "3"), "both kinds at once");
}

/// What is wrong with the step that collects the nextest report for the artifact: it must go through `ci test-results collect --discover` (the one
/// reader of where reports lie, `results_find`; nextest writes under the workspace's own `target/nextest` whatever the build folder is, run 11378),
/// ask for a warning when the tests ran, and run only after the input check passed.
fn collect_problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let Some(step) = steps.iter().find(|s| s["name"].as_str() == Some("Collect the results")) else {
        return vec!["no step `Collect the results`".into()];
    };
    let (run, cond) = (step["run"].as_str().unwrap_or(""), step["if"].as_str().unwrap_or(""));
    let mut out = Vec::new();
    if !run.contains("ci test-results collect --discover") {
        out.push("the step does not call `ci test-results collect --discover`".into());
    }
    if !run.contains("--expect-report") {
        out.push("the step does not ask for a warning when the tests ran and no report is found".into());
    }
    if !cond.contains("steps.inputs.outcome == 'success'") {
        out.push("the step may run after a failed input check".into());
    }
    if run.contains("nextest/ci/junit.xml") {
        out.push("the step names a nextest report path itself".into());
    }
    // The flag expands from `TESTS_RAN`, which reads the outcome of the step with `id: tests`: lose either and `--expect-report` never expands.
    if !steps
        .iter()
        .any(|s| s["id"].as_str() == Some("tests") && s["name"].as_str() == Some("Tests (stress)"))
    {
        out.push("`Tests (stress)` has no `id: tests`".into());
    }
    if step["env"]["TESTS_RAN"].as_str() != Some("${{ steps.tests.outcome != 'skipped' && 'yes' || '' }}") {
        out.push("the step's `TESTS_RAN` is not the outcome of `steps.tests`".into());
    }
    if !run.contains("${TESTS_RAN:+--expect-report}") {
        out.push("`--expect-report` does not expand from `TESTS_RAN`".into());
    }
    if !steps
        .iter()
        .any(|s| s["id"].as_str() == Some("inputs") && s["name"].as_str() == Some("Check the inputs"))
    {
        out.push("`Check the inputs` has no `id: inputs`".into());
    }
    out
}

#[test]
fn the_collect_step_goes_through_the_one_reader_after_the_input_check() {
    assert_eq!(collect_problems(&workflow()), Vec::<String>::new());
    // Positive control: the build-folder-only copy the step had before run 11378, ungated.
    let old = workflow()
        .replace(
            "ci test-results collect --discover",
            "cp \"$PADDOCK_BUILD_FOLDER/nextest/ci/junit.xml\" --discover",
        )
        .replace("--expect-report", "")
        .replace("steps.inputs.outcome == 'success' && ", "");
    let found = collect_problems(&old);
    assert_eq!(found.len(), 5, "{found:?}");
    // Each way the flag can silently never expand is found alone.
    let w = workflow();
    for (what, broken) in [
        ("the step id", w.replace("id: tests", "id: testz")),
        (
            "the env expression",
            w.replace("steps.tests.outcome != 'skipped'", "steps.tests.outcome == 'x'"),
        ),
        ("the expansion", w.replace("${TESTS_RAN:+--expect-report}", "--expect-report-never")),
    ] {
        assert!(!collect_problems(&broken).is_empty(), "a broken {what} is not found");
    }
}

/// Two systems of one branch run side by side (`ci run-test --new` dispatches Linux and Windows for one ref): the concurrency group names the
/// system input, so the Linux run does not wait behind the Windows run (runs 11261 behind 11260), and a queued run is never cancelled for
/// another. The command finds its run by the `dispatch_id` token it sent, not by the ref, so one run per ref is not assumed (ER-51).
#[test]
fn the_concurrency_group_names_the_system_and_never_cancels_a_run() {
    let docs = YamlLoader::load_from_str(&workflow()).unwrap();
    let c = &docs[0]["concurrency"];
    let group = c["group"].as_str().expect("a concurrency group");
    assert!(group.contains("github.ref"), "{group}");
    assert!(group.contains("inputs.os"), "the system is in the group: {group}");
    assert_eq!(c["cancel-in-progress"].as_bool(), Some(false));
}

/// The preparation steps that decide what a test sees (not checks: Format, Clippy, "Lockfile is current" and `old-versions` stay out), each one
/// action used by ci.yml's `paddock-dev` job and by this workflow with the same inputs, so a short run prepares what the full run does
/// (ER-22). Run 11270 was red on `generators::a_tool_lockfile_entry_marks_the_manifest_of_every_shared_crate_the_tool_depends_on`
/// ("no matching package named `utf_types`") because only ci.yml fetched `tools/throttle`'s dependencies before its tests.
const PREPARATION: [&str; 1] = ["./.gitea/actions/fetch-tool-deps"];

#[test]
fn run_test_prepares_what_the_full_run_prepares_before_its_tests() {
    let get = |file: &str| -> Yaml {
        let text = crate::workflow_steps::workflows()
            .into_iter()
            .find(|(n, _)| n == file)
            .unwrap_or_else(|| panic!("{file} is not in .gitea/workflows"))
            .1;
        YamlLoader::load_from_str(&text).unwrap().remove(0)
    };
    let used = |doc: &Yaml, job: &str, action: &str| -> Vec<Yaml> {
        doc["jobs"][job]["steps"]
            .as_vec()
            .into_iter()
            .flatten()
            .filter(|s| s["uses"].as_str() == Some(action))
            .cloned()
            .collect()
    };
    let (ci, rt) = (get("ci.yml"), get(WORKFLOW));
    // The condition of the step in this workflow names a workspace folder that exists and has a Cargo.toml (a step whose condition names a
    // folder that is gone would never run, and nothing would say so).
    let guard = used(&rt, "run-test", "./.gitea/actions/fetch-tool-deps")[0]["if"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let folder = guard
        .split("inputs.workspace == '")
        .nth(1)
        .and_then(|r| r.split('\'').next())
        .unwrap_or_else(|| panic!("the condition names a workspace: {guard}"));
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    assert!(
        root.join(folder).join("Cargo.toml").is_file(),
        "{folder} is a Cargo workspace folder"
    );
    // The tests this step serves are the tool's own, and the whole condition is the one the step is meant to have: it runs only while the
    // job is healthy, never for an app's run, and for that one workspace (a changed folder or a dropped clause would be red here).
    assert_eq!(folder, "tools/paddock-dev", "the step prepares the tool's own workspace");
    assert_eq!(
        guard, "${{ success() && env.PADDOCK_JOB_ABORTED != '1' && inputs.app == '' && inputs.workspace == 'tools/paddock-dev' }}",
        "the whole condition of the step"
    );
    for action in PREPARATION {
        let (full, short) = (used(&ci, "paddock-dev", action), used(&rt, "run-test", action));
        assert_eq!(full.len(), 1, "ci.yml's paddock-dev job uses {action} once");
        assert_eq!(short.len(), 1, "{WORKFLOW} uses {action} once, as ci.yml's paddock-dev job does");
        assert_eq!(full[0]["with"], short[0]["with"], "{action} gets the same inputs in both");
        // The step runs before the tests in both workflows.
        for (doc, job, tests) in [(&ci, "paddock-dev", "Tests"), (&rt, "run-test", "Tests (stress)")] {
            let steps = doc["jobs"][job]["steps"].as_vec().unwrap();
            let at = |pred: &dyn Fn(&Yaml) -> bool| steps.iter().position(pred).unwrap();
            let prepare = at(&|s| s["uses"].as_str() == Some(action));
            let test = at(&|s| s["name"].as_str() == Some(tests));
            assert!(prepare < test, "{action} comes before `{tests}` in {job}");
        }
    }
}

/// The one default of the load: the tool's `DEFAULT_LOAD` (the `--load` default, and what a request sends) and the workflow's input default.
#[test]
fn the_workflows_load_default_and_its_check_are_the_tools() {
    let wf = workflow();
    let default = wf
        .lines()
        .skip_while(|l| l.trim() != "load:")
        .find(|l| l.trim_start().starts_with("default:"))
        .unwrap();
    assert_eq!(
        default.trim().trim_start_matches("default:").trim().trim_matches('"'),
        paddock_dev::ci_runs::run_test::DEFAULT_LOAD.to_string()
    );
    let check = step_script(&wf, Some("run-test"), "Check the inputs").unwrap();
    assert!(check.contains("case \"$LOAD\" in 0|1|2)"), "the input check reads LOAD: {check}");
    // The range it allows is the tool's.
    assert_eq!(paddock_dev::ci_runs::stress_load::MAX_COPIES, 2);
}
