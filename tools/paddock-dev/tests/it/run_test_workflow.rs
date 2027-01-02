//! `run-test.yml` takes exactly the inputs `./dev ci run-test` sends (`run_test::INPUTS`, plus the dispatch token), and each one is wired:
//! read by the job through `env:` (never spliced into a script), the count and the filter reach `cargo nextest run --stress-count .. -E ..`
//! under the `ci` profile with no retry, and the artifact has the name the report looks for. Read through the YAML parser, not text
//! matching (ER-42).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::ci_runs::run_test::{
    ARTIFACT, INPUTS, TEST_JOB, WORKFLOW,
    clippy::{LOOKS, LOOKS_LEFT_OUT, MEMBERS},
};
use std::sync::LazyLock;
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
    p.extend(crate::job_credentials::problems(doc, &crate::job_credentials::Shared::of_the_tree()).problems);
    // The job runs no npm (the shared check no longer judges it), so the download credential is held to its own steps here.
    let mut wide = Vec::new();
    strings(&doc["env"], &mut wide);
    for (_, job) in doc["jobs"].as_hash().cloned().unwrap_or_default() {
        strings(&job["env"], &mut wide);
    }
    if wide.iter().any(|s| s.contains("BUILD_INPUTS_TOKEN")) {
        p.push("every step sees BUILD_INPUTS_TOKEN".into());
    }
    p
}

fn page_job() -> Yaml {
    Yaml::String("run-page".into())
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
    // `run-test.yml linux [dispatch ...]`: `dispatch_queue` counts the runs on Linux by this word.
    let named = "format('{0} {1} [dispatch {2}]', github.workflow, github.event.inputs.os, github.event.inputs.dispatch_id)";
    if !doc["run-name"].as_str().is_some_and(|r| r.contains(named)) {
        p.push("run-name does not name the system".into());
    }
    let mut jobs = doc["jobs"].as_hash().cloned().unwrap_or_default();
    // The job that makes the run's page calls a workflow of its own (workflow_steps.rs holds its form); the report leaves it out by its name.
    if jobs.remove(&page_job()).is_none() {
        p.push("no job makes the run's page".into());
    }
    if jobs.len() != 1 {
        p.push(format!("{} jobs; the report reads exactly one", jobs.len()));
    }
    for (_, job) in jobs {
        let mut all = Vec::new();
        strings(&job, &mut all);
        if !job["name"].as_str().is_some_and(|n| n.starts_with(TEST_JOB)) {
            p.push(format!(
                "the name of the test job does not begin with {TEST_JOB:?}, by which the report asks for it"
            ));
        }
        let env = &job["env"];
        for (input, var) in [
            ("workspace", "WORKSPACE"),
            ("filter", "FILTER"),
            ("stress", "STRESS"),
            ("clippy", "CLIPPY"),
            ("package", "PACKAGE"),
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
        let nextest: Vec<&str> = steps
            .iter()
            .filter_map(|s| s["run"].as_str())
            .flat_map(str::lines)
            .filter(|l| l.contains("cargo nextest run"))
            .collect();
        match nextest.as_slice() {
            [line] => {
                let step = steps.iter().find(|s| s["run"].as_str().is_some_and(|r| r.contains(line)));
                if step.is_none_or(|s| s["env"]["ACTIONS_RUNTIME_TOKEN"].as_str() != Some("")) {
                    p.push("the tests see the runner's cache token: set ACTIONS_RUNTIME_TOKEN: '' in the step's env".into());
                }
                for want in [
                    "--profile ci",
                    "--retries 0",
                    "--stress-count \"$STRESS\"",
                    "-E \"$FILTER\"",
                    "--no-tests=fail",
                ] {
                    if !line.contains(want) {
                        p.push(format!("the nextest line lacks {want}"));
                    }
                }
            }
            other => p.push(format!("{} nextest lines; one runs the stress", other.len())),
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
        (real.replacen("--locked --retries 0 ", "--locked ", 1), "--retries 0"),
        (
            real.replacen("-E \"$FILTER\"", "-E \"${{ inputs.filter }}\"", 1),
            "splices an expression",
        ),
        (
            real.replacen(&format!("name: {ARTIFACT}"), "name: results", 1),
            "uploads the artifact",
        ),
        (
            real.replacen("name: run-test (${{", "name: tests (${{", 1),
            "the name of the test job does not begin",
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
            real.replace(
                "          ACTIONS_RUNTIME_TOKEN: ''\n        run: |",
                "          X: ''\n        run: |",
            ),
            "the tests see the runner's cache token",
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

/// The step of `app-gates` that runs an app's Rust checks and tests.
const APP_TESTS: &str = "Rust (${{ inputs.app }}; fmt, clippy, tests on the mock runtime, deny)";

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
    (".gitea/actions/app-gates/action.yml", None, APP_TESTS, "\"$CARGO_DIR\""),
    (".gitea/workflows/run-test.yml", Some("run-test"), "Tests", "\"$WORKSPACE\""),
];

/// Roadmap 1784: Debrief's tests find in run-test what its own CI gives them. Without the step they linked the image's DuckDB, another
/// one than Debrief pins (run 12409: `async_threads` is unknown to it), and on Windows none (run 12410).
#[test]
fn debriefs_tests_get_its_own_duckdb_display_and_browser_opt_in() {
    let doc = &YamlLoader::load_from_str(&workflow()).unwrap()[0];
    let job = &doc["jobs"]["run-test"];
    for name in ["PADDOCK_BROWSER_NO_SANDBOX", "DEBRIEF_BROWSER_NO_SANDBOX"] {
        assert_eq!(job["env"][name].as_str(), Some("1"), "{name}");
    }
    let steps = job["steps"].as_vec().unwrap();
    let at = |what: &str| steps.iter().position(|s| s["run"].as_str().is_some_and(|r| r.contains(what)));
    // The one place that knows the version, as debrief.yml calls it.
    let (library, tests) = (at("scripts/ci/libduckdb-env.sh"), at("cargo nextest run").unwrap());
    let library = library.expect("no step puts Debrief's libduckdb on the paths");
    assert!(library < tests, "the library comes before the tests");
    let when = steps[library]["if"].as_str().unwrap_or_default();
    assert!(when.contains("inputs.workspace == 'apps/debrief'"), "{when}");
    let own = read_real(".gitea/workflows/debrief.yml");
    let theirs = step_script(&own, Some("rust-test"), "libduckdb").unwrap();
    assert_eq!(
        steps[library]["run"].as_str(),
        Some(theirs.as_str()),
        "the same command as Debrief's own CI"
    );
    let script = steps[tests]["run"].as_str().unwrap();
    assert!(
        script.contains("apps/debrief:Linux) wrap=(xvfb-run -a)"),
        "a display, as in debrief.yml: {script}"
    );
    assert!(
        script.contains("-- ${wrap[@]+\"${wrap[@]}\"} cargo nextest run "),
        "the display is around the tests: {script}"
    );
    assert_eq!(
        steps[library]["env"]["ACTIONS_RUNTIME_TOKEN"].as_str(),
        Some(""),
        "the step that runs the branch's script does not see the job's token"
    );
}

/// On Linux the tests take the browser of the CI image. Is it the build that is pinned? That is asked in the job itself, before the tests, wherever
/// they run: no change of a pin starts a test that compares the two texts.
#[test]
fn tests_start_only_with_the_browser_that_is_pinned() {
    let debrief = "../../conformance/ci/install-test-browser.mjs --installed \"${CHROMIUM_TEST_PATH:-}\" --rust-source app/src-tauri/src/browser/runtime.rs";
    let shared = " conformance/ci/install-test-browser.mjs --installed \"${CHROMIUM_TEST_PATH:-}\" --catalogue crates/paddock-chromium/src/chromium.toml";
    let asked = |text: &str, job: &str, question: &str| {
        let doc = &YamlLoader::load_from_str(text).unwrap()[0];
        let steps = doc["jobs"][job]["steps"].as_vec().unwrap();
        let run = |s: &Yaml| s["run"].as_str().unwrap_or_default().to_string();
        let starts_tests = |s: &Yaml| {
            s["uses"].as_str() == Some("./.gitea/actions/app-gates")
                || ["cargo nextest run", "ci run crates coverage"].iter().any(|t| run(s).contains(t))
        };
        let tests = steps.iter().position(starts_tests).expect("no step runs the tests");
        steps[..tests].iter().any(|s| run(s).contains(question))
    };
    for (file, job, question) in [
        ("ci.yml", "app", debrief),
        ("debrief.yml", "rust-test", debrief),
        ("run-test.yml", "run-test", debrief),
        ("ci.yml", "crate", shared),
        ("ci.yml", "crates", shared),
    ] {
        let text = read_real(&format!(".gitea/workflows/{file}"));
        assert!(
            asked(&text, job, question),
            "{file}, job {job}: no step before the tests asks `{question}`"
        );
        let planted = text.replace(question, "true");
        assert!(!asked(&planted, job, question), "{file}: a missing question is not seen");
    }
}

/// What is wrong with how the workflow asks which tests could not look (`paddock_env::not_measured`): the tests step makes the file empty and
/// names it to the tests, and the step after it hands the same file to the one reader, whenever the tests ran.
fn not_measured_problems(text: &str) -> Vec<String> {
    let of = |step: &str| step_script(text, Some("run-test"), step).unwrap_or_default();
    let (tests, collect) = (of("Tests"), of("Collect the results"));
    let file = format!("\"$RUNNER_TEMP/run-test-results/{}\"", paddock_env::not_measured::FILE_NAME);
    let mut p = Vec::new();
    let named = tests.find(&format!("export {}={file}", paddock_env::not_measured::VAR));
    let made = tests.find(&format!(": > \"${}\"", paddock_env::not_measured::VAR));
    let run = tests.find("cargo nextest run");
    if !(named.is_some() && named < made && made < run) {
        p.push("the tests step does not name the file and empty it before the tests".into());
    }
    if !collect.contains(&format!("${{TESTS_RAN:+--not-measured {file}}}")) {
        p.push("the step after the tests does not read the file".into());
    }
    p
}

/// The tests of an installer and a package look only when the tools that make them are there. Which steps may hold the key that fetches them:
/// `job_credentials.rs`.
#[test]
fn the_shared_crates_get_the_packing_tools_before_the_first_build() {
    let step = "./dev bundle tools \"$RUNNER_TEMP/packing-tools\"";
    let w = workflow();
    let doc = &YamlLoader::load_from_str(&w).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let at = |text: &str| steps.iter().position(|s| s["run"].as_str().is_some_and(|run| run.contains(text)));
    let fetch = at(step).expect("no step fetches them");
    let when = steps[fetch]["if"].as_str().unwrap();
    assert!(
        when.contains("inputs.workspace == 'crates'") && when.contains("runner.os != 'macOS'"),
        "{when}"
    );
    assert!(fetch < at("cargo nextest list").unwrap());
    assert!(
        std::fs::read_to_string(repo_root().join(".gitea/workflows/ci.yml"))
            .unwrap()
            .contains(step),
        "ci.yml fetches them another way"
    );
}

/// A store without one tool takes away only the tests that need it. Any other failed step before the tests still keeps them from starting.
#[test]
fn a_packing_tool_that_cannot_be_had_stops_no_other_test() {
    use paddock_ci_config::expr::{Tri, Val, condition};
    let doc = &YamlLoader::load_from_str(&workflow()).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let named = |name: &str| steps.iter().find(|s| s["name"].as_str() == Some(name)).unwrap();
    let fetch = named("Fetch the packing tools");
    assert_eq!(fetch["id"].as_str(), Some("packing"));
    assert!(fetch["continue-on-error"].is_badvalue(), "a tool that is missing would not be seen");
    // The reader takes every job for one where nothing failed, so the two functions become values here.
    let when = named("Tests")["if"].as_str().unwrap();
    let when = when
        .replace("success()", "(env.GOOD == '1')")
        .replace("failure()", "(env.BAD == '1')");
    let runs = |good: &str, bad: &str, packing: &str, clippy: &str| {
        let value = |name: &str| match name {
            "env.GOOD" => Val::Str(good.into()),
            "env.BAD" => Val::Str(bad.into()),
            "steps.packing.outcome" => Val::Str(packing.into()),
            "inputs.clippy" => Val::Str(clippy.into()),
            "env.PADDOCK_JOB_ABORTED" => Val::Str(String::new()),
            _ => Val::Unknown,
        };
        condition(&when, &value).0
    };
    assert_eq!(runs("1", "", "success", ""), Tri::Yes);
    assert_eq!(runs("", "1", "failure", ""), Tri::Yes, "the fetch failed");
    assert_eq!(runs("", "1", "skipped", ""), Tri::No, "a step before it failed");
    assert_eq!(runs("", "1", "success", ""), Tri::No, "a step after it failed");
    assert_eq!(runs("", "", "failure", ""), Tri::No, "the run was cancelled");
    assert_eq!(runs("1", "", "skipped", "kit"), Tri::No, "a run of Clippy");
}

#[test]
fn a_test_that_could_not_look_is_asked_for_and_read() {
    let w = workflow();
    assert_eq!(not_measured_problems(&w), Vec::<String>::new());
    for (what, broken) in [
        (
            "the name",
            w.replace("export PADDOCK_NOT_MEASURED_FILE", "PADDOCK_NOT_MEASURED_FILE"),
        ),
        ("the empty file", w.replace(": > \"$PADDOCK_NOT_MEASURED_FILE\"", "")),
        ("the reader", w.replace("--not-measured", "--not-read")),
    ] {
        assert_eq!(not_measured_problems(&broken).len(), 1, "without {what}");
    }
}

/// What is wrong with the step that looks with Clippy (roadmap 2086).
fn clippy_problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let of = |name: &str| {
        steps
            .iter()
            .find(|s| s["name"].as_str() == Some(name))
            .expect("a step of that name")
    };
    let (look, tests, collect) = (of("Clippy"), of("Tests"), of("Collect the results"));
    let script = look["run"].as_str().unwrap();
    let when = |s: &Yaml| s["if"].as_str().unwrap_or_default().to_string();
    let wanted = [
        (
            "its looks are not the push check's",
            script.contains("ci clippy-args --workspace \"$WORKSPACE\" --packages \"$CLIPPY\""),
        ),
        (
            "the packages are not where the command reads them",
            script.contains(&format!(
                "cargo metadata --locked --no-deps --format-version 1 > \"$results/{MEMBERS}\" || exit 1"
            )),
        ),
        (
            "the looks are not where the command reads them",
            script.contains(&format!("> \"$results/{LOOKS}\" || exit 1")),
        ),
        (
            "an answer is not where the command reads it",
            script.contains("> \"$results/$look.json\" < /dev/null || red=1"),
        ),
        (
            "the results are not in the artifact's folder",
            script.contains("results=\"$RUNNER_TEMP/run-test-results\""),
        ),
        (
            "why Windows is left out is not where the command reads it",
            script.contains(&format!("> \"$results/{LOOKS_LEFT_OUT}\"")),
        ),
        (
            "a look for Windows without Microsoft's files is not red",
            script.contains("clippy-windows*) red=1; continue ;;"),
        ),
        ("a red look ends green", script.trim_end().ends_with("exit \"$red\"")),
        (
            "a build script sees a credential",
            look["env"]["ACTIONS_RUNTIME_TOKEN"].as_str() == Some("")
                && script.contains("env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN \"$dev\" ci step "),
        ),
        ("it runs for tests too", when(look).contains("success() && inputs.clippy != ''")),
        (
            "the tests run for it too",
            when(tests).contains("inputs.clippy == ''") && when(collect).contains("inputs.clippy == ''"),
        ),
    ];
    wanted
        .iter()
        .filter(|(_, right)| !right)
        .map(|(what, _)| what.to_string())
        .collect()
}

#[test]
fn clippy_runs_with_the_push_checks_arguments_and_its_findings_go_to_the_command() {
    let w = workflow();
    assert_eq!(clippy_problems(&w), Vec::<String>::new());
    for (part, without) in [
        ("ci clippy-args --workspace", "ci other-args --workspace"),
        (LOOKS, "x.txt"),
        (MEMBERS, "x.json"),
        (LOOKS_LEFT_OUT, "x-left-out.txt"),
        ("clippy-windows*) red=1; continue ;;", "clippy-windows*) continue ;;"),
        ("$look.json\" < /dev/null || red=1", "$look.json\" < /dev/null"),
        ("exit \"$red\"", "exit 0"),
        ("\"$dev\" ci step --name \"Clippy", "X=1 \"$dev\" ci step --name \"Clippy"),
        ("success() && inputs.clippy != ''", "success()"),
        (") && inputs.clippy == '' && env", ") && env"),
    ] {
        assert!(w.contains(part), "{part}: the file moved on");
        assert_eq!(clippy_problems(&w.replace(part, without)).len(), 1, "{part}");
    }
    let check = step_script(&w, Some("run-test"), "Check the inputs").unwrap();
    assert!(check.contains("Clippy runs on linux, not on $OS"), "{check}");
}

/// The part of the step "Tests" that turns the named packages into what cargo builds, run for real: nothing named is the whole workspace, as before.
#[cfg(unix)]
#[test]
fn a_named_package_is_all_that_the_tests_build() {
    let script = step_script(&workflow(), Some("run-test"), "Tests").unwrap();
    let begin = script.find("only=").expect("the step chooses what is built");
    let end = script[begin..]
        .find("# what is built: chosen")
        .expect("and says where the choice ends")
        + begin;
    let chosen = |packages: &str| {
        let asked = format!("{}\nprintf '%s ' \"${{scope[@]}}\"; printf '|%s' \"$only\"", &script[begin..end]);
        let out = paddock_testkit::TestCommand::new("bash")
            .args(["-eu", "-c", &asked])
            .env("PACKAGE", packages)
            .env("WORKSPACE", "crates")
            .output()
            .unwrap();
        assert!(out.status.success(), "{packages:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(chosen(""), "--workspace |");
    for (packages, scope) in [
        ("paddock-proc", "-p paddock-proc |"),
        ("paddock-proc paddock-env", "-p paddock-proc -p paddock-env |"),
    ] {
        let got = chosen(packages);
        let said = got.strip_prefix(scope).unwrap_or_else(|| panic!("{packages:?}: {got}"));
        assert!(said.contains(packages) && said.contains("crates"), "{got}");
    }
    // Both starts of cargo take the same choice, and the run says it before the first of them.
    let starts: Vec<&str> = script.lines().filter(|l| l.contains(" cargo nextest ")).collect();
    assert_eq!(starts.len(), 2, "{starts:?}");
    for line in starts {
        assert!(line.contains(SCOPE) && !line.contains("--workspace "), "{line}");
    }
    let said = script.find("::notice::run-test: $only").expect("the run says what was built");
    assert!(end < said && said < script.find("cargo nextest list").unwrap());
}

/// A complete run of paddock-dev is green only when every test looked. The Mac's toolchain lacks llvm-tools, so there one can't.
#[test]
fn paddock_devs_tests_must_look_on_linux_and_windows_and_get_what_they_need() {
    let ci = read_real(".gitea/workflows/ci.yml");
    let tests = step_script(&ci, Some("paddock-dev"), "Tests").unwrap();
    assert!(
        tests.contains("must=(--must-look); if [ \"$RUNNER_OS\" = macOS ]; then must=(); fi"),
        "{tests}"
    );
    assert!(
        tests.contains("--kind test --obey-file-rights ${must[@]+\"${must[@]}\"} -- "),
        "{tests}"
    );
    let (_, job) = ci.split_once("\n  paddock-dev:\n").unwrap();
    for text in [job, &workflow()] {
        let components = text.lines().find(|l| l.trim_start().starts_with("components:")).unwrap();
        assert!(
            components.contains("runner.os == 'Windows' && ") && components.contains("llvm-tools' || '"),
            "{components}"
        );
    }
}

/// In these places the tests of paddock-dev, the shared crates and the apps run without root's right to pass over file rights. Whether the
/// system then refuses is for the tests to find out (`paddock_testkit::file_rights_hold`).
#[test]
fn the_tests_of_a_lost_right_can_look_in_every_place() {
    let ci = |job: &str, step: &str| step_script(&read_real(".gitea/workflows/ci.yml"), Some(job), step).unwrap();
    for script in [ci("paddock-dev", "Tests"), ci("crate", "Tests (workspace, every feature)")] {
        assert!(script.contains("--kind test --obey-file-rights "), "{script}");
    }
    let app = step_script(&read_real(".gitea/actions/app-gates/action.yml"), None, APP_TESTS).unwrap();
    assert!(
        app.contains("if [ \"$kind\" = test ]; then rights=(--obey-file-rights); fi")
            && app.contains("--kind \"$kind\" ${rights[@]+\"${rights[@]}\"} -- "),
        "{app}"
    );
    let coverage = ci("crates", "Coverage (>= 90 % lines; 99 % security target report-only)");
    assert!(
        coverage.contains("./dev ci run crates coverage --kind test --obey-file-rights"),
        "{coverage}"
    );
    let stress = step_script(&workflow(), Some("run-test"), "Tests").unwrap();
    assert!(
        stress.contains("tools/paddock-dev:*|crates:*) rights=(--obey-file-rights);;"),
        "{stress}"
    );
    assert!(stress.contains("--kind test ${rights[@]+\"${rights[@]}\"} -- "), "{stress}");
}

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
fn leg_problems(script: &str, workspace: &str) -> Vec<String> {
    let mut p = Vec::new();
    let call = format!("ci nextest-args --workspace {workspace}");
    let calls: Vec<&str> = script.lines().filter(|l| l.contains("ci nextest-args")).collect();
    match calls.as_slice() {
        [line] if line.contains(&call) => {}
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
        for p in leg_problems(&script, ws) {
            out.push(format!("{file} {step:?}: {p}"));
        }
        if run_test {
            // The run, and the list that is made before it: nextest starts the test programs for both.
            for line in script
                .lines()
                .filter(|l| l.contains("cargo nextest ") && !l.trim_start().starts_with('#'))
            {
                // CI runs a named selection over the whole workspace (the crates leg's and app-gates' rerun paths), so run-test does too while
                // nobody names a package (`a_named_package_is_all_that_the_tests_build` runs the choice itself).
                if !line.contains(SCOPE) || !script.contains("scope=(--workspace)") {
                    out.push(format!(
                        "{file}: its nextest command does not cover the whole workspace (--workspace), as CI's selections do"
                    ));
                }
                if !line.contains("\"${nextest_args[@]}\"") {
                    out.push(format!(
                        "{file}: the workspace's flags (nextest_args) reach no cargo command here: {}",
                        line.trim()
                    ));
                }
                // It prints passing tests' output and uploads it, so the tests must not see the credential `./dev` downloads with. The
                // runner's cache token, which is in every step, is emptied in the step's env ([`problems`]).
                for name in paddock_dev::ci_run::JOB_ENV_DROPPED
                    .into_iter()
                    .filter(|n| *n != "ACTIONS_RUNTIME_TOKEN")
                {
                    if !line.contains(&format!(" -u {name} ")) {
                        out.push(format!("{file}: its tests see {name}; run nextest through `env -u {name}`"));
                    }
                }
            }
        }
    }
    out
}

/// What both starts of nextest build, as the step chose it.
const SCOPE: &str = "\"${scope[@]}\" ";

fn read_real(file: &str) -> String {
    std::fs::read_to_string(repo_root().join(file)).unwrap().replace("\r\n", "\n")
}

/// What is wrong with the list that `ci run-test --new` reads ([`paddock_dev::nextest_list`]): it is made before the tests run, of the same
/// workspace, flags, profile and filter, into the file that the tool looks for, and a list that fails ends the step.
fn list_problems(text: &str) -> Vec<&'static str> {
    let tests = step_script(text, Some("run-test"), "Tests").unwrap();
    let lines: Vec<&str> = tests.lines().collect();
    let at = |what: &str| lines.iter().position(|l| l.contains(what) && !l.trim_start().starts_with('#'));
    let (Some(list), Some(run)) = (at("cargo nextest list"), at("cargo nextest run")) else {
        return vec!["no list, or no run"];
    };
    let to = format!(
        "> \"$RUNNER_TEMP/run-test-results/{}\" || {{",
        paddock_dev::ci_runs::run_test::LISTED
    );
    let mut out = Vec::new();
    for (what, good) in [
        ("the list is made after the run", list < run),
        (
            "another file, or a failure goes on",
            lines[list].contains(&to) && lines[list].contains("exit 1; }"),
        ),
        ("not JSON", lines[list].contains("--message-format json")),
    ] {
        if !good {
            out.push(what);
        }
    }
    for same in [
        SCOPE,
        "${nextest_args[@]+\"${nextest_args[@]}\"}",
        "--profile ci",
        "--locked",
        "-E \"$FILTER\"",
        "-u PADDOCK_DEV_TOKEN",
        "-u BUILD_INPUTS_TOKEN",
    ] {
        if !lines[list].contains(same) || !lines[run].contains(same) {
            out.push("the list and the run differ");
        }
    }
    // Between them the run, and only the run, is held to what may run on the user's own Mac.
    let join = r#"[ -z "$MAY_RUN" ] || FILTER="($FILTER) & ($MAY_RUN)""#;
    if !(list + 1..run).any(|i| lines[i].trim() == join) {
        out.push("the run is not held to what may run");
    }
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let step = steps.iter().find(|s| s["name"].as_str() == Some("Tests")).unwrap();
    if step["env"]["MAY_RUN"].as_str() != Some("${{ inputs.may_run }}") {
        out.push("MAY_RUN is not the input");
    }
    out
}

#[test]
fn the_list_of_what_a_system_built_is_made_as_the_run_is() {
    let w = workflow();
    assert_eq!(list_problems(&w), Vec::<&str>::new());
    let line = w.lines().find(|l| l.contains("cargo nextest list")).unwrap();
    for (from, to, want) in [
        ("listed.json", "tests.json", "another file, or a failure goes on"),
        ("exit 1; }", "true; }", "another file, or a failure goes on"),
        (" --message-format json", "", "not JSON"),
        (" --profile ci", "", "the list and the run differ"),
        ("-E \"$FILTER\"", "", "the list and the run differ"),
    ] {
        let broken = w.replace(line, &line.replace(from, to));
        assert_ne!(broken, w, "{from}");
        assert_eq!(list_problems(&broken), [want], "{from}");
    }
    assert_eq!(list_problems(&w.replace(line, "")), ["no list, or no run"]);
    let join = w.lines().find(|l| l.contains("FILTER=\"($FILTER)")).unwrap();
    for broken in [
        w.replace(join, ""),
        w.replace(join, "").replacen(line, &format!("{join}\n{line}"), 1),
    ] {
        assert_eq!(list_problems(&broken), ["the run is not held to what may run"]);
    }
    let wired = "MAY_RUN: ${{ inputs.may_run }}\n          ACTIONS_RUNTIME_TOKEN";
    let unwired = w.replace(wired, "OTHER: ''\n          ACTIONS_RUNTIME_TOKEN");
    assert_eq!(list_problems(&unwired), ["MAY_RUN is not the input"]);
}

/// The step whose failure alone lets a run be "not green only because tests could not look" is one that the job has, and the only one that
/// reads which could not.
#[test]
fn the_step_that_goes_red_for_a_blind_test_has_the_name_that_the_tool_looks_for() {
    let step = step_script(&workflow(), Some("run-test"), paddock_dev::ci_runs::run_test::COLLECT_STEP).unwrap();
    assert!(step.contains("--not-measured"), "{step}");
}

#[test]
fn run_test_and_every_ci_test_leg_take_the_build_flags_from_the_workspace_contract() {
    assert_eq!(all_leg_problems(read_real), Vec::<String>::new());
}

#[test]
fn a_leg_with_a_flag_of_its_own_or_without_the_contract_s_flags_is_found() {
    // Positive controls (ER-33): each break of the real files is seen.
    let cases: [(&str, &str, &str, &str); 5] = [
        // The defect of run 10955: run-test builds without the contract's flags.
        (
            ".gitea/workflows/run-test.yml",
            " ${nextest_args[@]+\"${nextest_args[@]}\"}",
            "",
            "reach no cargo command",
        ),
        // A CI leg that names a feature flag itself again.
        (
            ".gitea/workflows/ci.yml",
            "cargo nextest run --locked \"${sel[@]}\"",
            "cargo nextest run --locked \"${sel[@]}\" --all-features",
            "--all-features",
        ),
        // A leg that asks for another workspace's flags.
        (
            ".gitea/workflows/ci.yml",
            "nextest-args --workspace tools/paddock-dev",
            "nextest-args --workspace crates",
            "another workspace",
        ),
        // run-test's tests see the download credential.
        (
            ".gitea/workflows/run-test.yml",
            "-u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN \"${PADDOCK_WORKSPACE",
            "-u BUILD_INPUTS_TOKEN \"${PADDOCK_WORKSPACE",
            "its tests see PADDOCK_DEV_TOKEN",
        ),
        // run-test builds one package although nobody named one.
        (
            ".gitea/workflows/run-test.yml",
            "scope=(--workspace)",
            "scope=(-p paddock-dev)",
            "does not cover the whole workspace",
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

/// What is wrong with the step "Failed last time" of the jobs that test (roadmap 1994): it stands before their checks and tests, asks for the
/// tests of its own workspace, and nothing else of a job looks at which tests go first, so a leg always runs whole.
fn first_step_problems(read: impl Fn(&str) -> String) -> Vec<String> {
    let ci = &YamlLoader::load_from_str(&read(".gitea/workflows/ci.yml")).unwrap()[0];
    let gates = &YamlLoader::load_from_str(&read(".gitea/actions/app-gates/action.yml")).unwrap()[0];
    let places = [
        (
            "paddock-dev",
            &ci["jobs"]["paddock-dev"]["steps"],
            "tools/paddock-dev",
            "matrix.first",
        ),
        ("crate", &ci["jobs"]["crate"]["steps"], "crates", "matrix.first"),
        ("kit", &ci["jobs"]["kit"]["steps"], "kit", "matrix.first"),
        ("app-gates", &gates["runs"]["steps"], "\"$CARGO_DIR\"", "inputs.first"),
    ];
    let mut p = Vec::new();
    for (job, steps, workspace, field) in places {
        let steps = steps.as_vec().unwrap();
        let run = |s: &Yaml| s["run"].as_str().unwrap_or_default().to_string();
        let mine: Vec<usize> = (0..steps.len()).filter(|i| run(&steps[*i]).contains("ci failed-first ")).collect();
        let [first] = mine[..] else {
            p.push(format!("{job}: {} steps run what failed last", mine.len()));
            continue;
        };
        let name = steps[first]["name"].as_str().unwrap_or_default();
        if !name.starts_with(paddock_dev::plan_since::FIRST_STEP) {
            p.push(format!("{job}: the readers of a red job do not know the step {name:?}"));
        }
        if !steps[first]["if"].as_str().unwrap_or_default().contains(field) {
            p.push(format!("{job}: the step does not ask {field}"));
        }
        if !run(&steps[first]).contains(&format!("ci failed-first --workspace {workspace} --first \"$FIRST\" ")) {
            p.push(format!("{job}: the step asks for the tests of another workspace"));
        }
        let check = |s: &Yaml| {
            ["-- cargo clippy ", "cargo nextest", "ci run "].iter().any(|w| run(s).contains(w)) && s["id"].as_str() != Some("prepare")
        };
        if steps[..first].iter().any(|s| check(s) && !run(s).contains("kit fmt")) {
            p.push(format!("{job}: a check stands before it"));
        }
        // It can be red and let the job go on (a flaky test): without these words the server leaves the steps after it out.
        for step in &steps[first + 1..] {
            let when = step["if"].as_str().unwrap_or_default();
            let says_on = ["!cancelled()", "always()", "failure()"].iter().any(|w| when.contains(w));
            if !says_on {
                let name = step["name"].as_str().or(step["uses"].as_str()).unwrap_or_default();
                p.push(format!("{job}: the step {name:?} does not run after a red that ends nothing"));
            }
        }
        for (_, step) in steps.iter().enumerate().filter(|(i, _)| *i != first) {
            let mut all = Vec::new();
            strings(step, &mut all);
            if all.iter().any(|s| s.contains(field)) {
                p.push(format!("{job}: another step looks at which tests go first"));
            }
        }
    }
    p
}

#[test]
fn what_failed_last_runs_first_in_each_job_that_tests_and_nothing_else_asks_for_it() {
    assert_eq!(first_step_problems(read_real), Vec::<String>::new());
    let (ci, gates) = (".gitea/workflows/ci.yml", ".gitea/actions/app-gates/action.yml");
    for (file, from, to, want) in [
        (
            ci,
            "failed-first --workspace crates",
            "failed-first --workspace kit",
            "crate: the step asks for the tests of another workspace",
        ),
        (
            ci,
            "if: ${{ matrix.first }}",
            "if: ${{ matrix.filter }}",
            "paddock-dev: the step does not ask matrix.first",
        ),
        (
            ci,
            "if: ${{ !matrix.filter &&",
            "if: ${{ !matrix.first &&",
            "paddock-dev: another step looks at which tests go first",
        ),
        (
            ci,
            "- name: Failed last time",
            "- name: Tests that failed",
            "paddock-dev: the readers of a red job do not know the step \"Tests that failed\"",
        ),
        (
            gates,
            "ci failed-first --workspace",
            "ci rerun --workspace",
            "app-gates: 0 steps run what failed last",
        ),
        (
            gates,
            "if: ${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' && steps.prepare.outcome != 'failure' && inputs.checks",
            "if: ${{ inputs.checks",
            "app-gates: the step \"Checks (${{ inputs.app }})\" does not run after a red that ends nothing",
        ),
    ] {
        let real = read_real(file);
        let broken = real.replacen(from, to, 1);
        assert_ne!(broken, real, "{from}");
        let found = first_step_problems(|f| if f == file { broken.clone() } else { read_real(f) });
        assert_eq!(found, [want], "{from}");
    }
}

#[test]
fn the_contract_gives_each_workspace_its_build_flags() {
    use paddock_dev::ci_run::contract::nextest_args;
    let root = repo_root();
    assert_eq!(nextest_args(&root, "crates").unwrap(), ["--all-features"]);
    assert_eq!(nextest_args(&root, "tools/paddock-dev").unwrap(), Vec::<String>::new());
    assert!(nextest_args(&root, "../outside").is_err());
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
    let tests = step_script(&workflow(), Some("run-test"), "Tests").unwrap();
    let (rm, run) = (tests.find("rm -f target/nextest/ci/junit.xml"), tests.find("cargo nextest run"));
    assert!(rm.is_some() && run.is_some() && rm < run, "{tests}");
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
        .any(|s| s["id"].as_str() == Some("tests") && s["name"].as_str() == Some("Tests"))
    {
        out.push("`Tests` has no `id: tests`".into());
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
        .replace(" && steps.inputs.outcome == 'success'", "");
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

/// Runs of one branch stand side by side (`ci run-test --new` starts several for one ref): the concurrency group names the system and the
/// run's own token, so no run waits behind another (runs 11261 behind 11260) and a queued one is never dropped for a later one. A run from the
/// web page has no token: it shares the group of its branch and system. The command finds its run by the `dispatch_id` token it sent, not by the ref, so one run per ref is not assumed (ER-51).
#[test]
fn the_concurrency_group_names_the_system_and_the_run_and_never_cancels_a_run() {
    let docs = YamlLoader::load_from_str(&workflow()).unwrap();
    let c = &docs[0]["concurrency"];
    let group = c["group"].as_str().expect("a concurrency group");
    assert_eq!(
        group,
        "${{ github.workflow }}-${{ github.ref }}-${{ inputs.os }}-${{ inputs.dispatch_id }}"
    );
    assert_eq!(c["cancel-in-progress"].as_bool(), Some(false));
}

// ---- the rehearsal of the release path ----

/// The secrets of the repository this job may name: the read-only download token and the compile cache's keys.
const SECRETS: [&str; 3] = [
    "BUILD_INPUTS_TOKEN",
    "PADDOCK_SCCACHE_S3_ACCESS_KEY_ID",
    "PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY",
];

/// Every use of `secrets` in `text` that is not one of [`SECRETS`] by its name: another name, `secrets['X']`, `toJSON(secrets)`, `inherit`.
fn other_secrets(text: &str) -> Vec<String> {
    static WORD: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bsecrets\b(\.\w+)?").unwrap());
    let name = |m: regex::Match| m.as_str().split_once('.').map(|(_, n)| n.to_string());
    WORD.find_iter(text)
        .filter(|m| !name(*m).is_some_and(|n| SECRETS.contains(&n.as_str())))
        .map(|m| m.as_str().to_string())
        .collect()
}

/// What of a rehearsal's wiring is missing in `text`; empty when all of it is there.
fn rehearsal_problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let job = &doc["jobs"]["run-test"];
    let mut p = Vec::new();
    let mut want = |ok: bool, what: &str| {
        if !ok {
            p.push(what.to_string());
        }
    };
    let input = &doc["on"]["workflow_dispatch"]["inputs"]["rehearsal"];
    want(input["default"].as_bool() == Some(false), "the input is off by default");
    want(
        job["env"]["PADDOCK_TAG_REHEARSAL"].as_str() == Some("${{ inputs.rehearsal == true && '1' || '' }}"),
        "the job says that it is a rehearsal",
    );
    let steps = job["steps"].as_vec().cloned().unwrap_or_default();
    for s in &steps {
        if let Some(t) = s["env"]["PADDOCK_DEV_TOKEN"].as_str() {
            want(
                t == "${{ secrets.BUILD_INPUTS_TOKEN }}",
                "every step that makes ./dev may ask main's store, as a release's does",
            );
        }
        if s["uses"].as_str().is_some_and(|u| u.ends_with("/kept-clone")) {
            want(
                s["with"]["fresh"].as_str().is_some_and(|f| f.contains("inputs.rehearsal == true")),
                "the kept clone is made anew",
            );
        }
    }
    let proof = steps.iter().find(|s| s["name"].as_str() == Some("The release path was taken"));
    want(
        proof.is_some_and(|s| {
            s["if"].as_str() == Some("${{ success() && inputs.rehearsal == true }}") && s["continue-on-error"].is_badvalue()
        }),
        "the proof runs in every rehearsal",
    );
    let (mut all, mut page) = (Vec::new(), Vec::new());
    let mut rest = doc.as_hash().cloned().unwrap_or_default();
    if let Some(Yaml::Hash(jobs)) = rest.get_mut(&Yaml::String("jobs".into())) {
        strings(&jobs.remove(&page_job()).unwrap_or(Yaml::BadValue)["secrets"], &mut page);
    }
    strings(&Yaml::Hash(rest), &mut all);
    let others: Vec<String> = all.iter().chain(&page).flat_map(|s| other_secrets(s)).collect();
    want(
        others.is_empty(),
        &format!("only the job's three secrets are named, not {others:?}"),
    );
    p
}

#[test]
fn a_rehearsal_takes_the_release_path_and_has_no_credential_to_publish() {
    let real = workflow();
    assert_eq!(rehearsal_problems(&real), Vec::<String>::new());
    // Positive controls: each part taken out is named.
    let cases = [
        ("        default: false\n", "        default: true\n", "off by default"),
        ("inputs.rehearsal == true && '1' || ''", "''", "says that it is"),
        (
            "PADDOCK_DEV_TOKEN: ${{ secrets.",
            "PADDOCK_DEV_TOKEN: ${{ inputs.rehearsal != true && secrets.",
            "ask main's store",
        ),
        ("          fresh: ", "          stale: ", "made anew"),
        (
            "success() && inputs.rehearsal == true }}\n        env:",
            "false }}\n        env:",
            "the proof runs",
        ),
        (
            "CARGO_TERM_COLOR: never",
            "K: ${{ secrets.DEV_TOOL_PUBLISH_TOKEN }}",
            "DEV_TOOL_PUBLISH_TOKEN",
        ),
        (
            "CARGO_TERM_COLOR: never",
            "K: ${{ secrets.DEV_TOOL_CI_PUBLISH_TOKEN }}",
            "DEV_TOOL_CI_PUBLISH_TOKEN",
        ),
        ("CARGO_TERM_COLOR: never", "K: ${{ secrets.DOCKER_PASSWORD }}", "DOCKER_PASSWORD"),
        (
            "CARGO_TERM_COLOR: never",
            "K: ${{ secrets['RELEASE_TOKEN'] }}",
            "only the job's three secrets",
        ),
        (
            "CARGO_TERM_COLOR: never",
            "K: ${{ toJSON(secrets) }}",
            "only the job's three secrets",
        ),
    ];
    for (from, to, want) in cases {
        let broken = real.replacen(from, to, 1);
        assert_ne!(broken, real, "the break for {want:?} changed nothing: the file moved on");
        let found = rehearsal_problems(&broken);
        assert!(found.iter().any(|f| f.contains(want)), "{want:?} not found in {found:?}");
    }
}

/// Runs the script of the step `step` with only `env` set, in a folder whose `./dev` names `tool`; whether it passed, and what it printed.
#[cfg(unix)]
fn run_step(step: &str, tool: &str, env: &[(&str, &str)]) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    run_step_in(dir.path(), step, &format!("echo '{tool}'"), env)
}

/// As [`run_step`], in the folder `dir`, where `./dev` is the shell script `dev`.
#[cfg(unix)]
fn run_step_in(dir: &std::path::Path, step: &str, dev: &str, env: &[(&str, &str)]) -> (bool, String) {
    paddock_testkit::exe::write_program(dir.join("dev"), format!("#!/bin/sh\n{dev}\n")).unwrap();
    let mut c = paddock_testkit::TestCommand::new("bash");
    c.args(["-e", "-c", &step_script(&workflow(), Some("run-test"), step).unwrap()])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(env.iter().copied())
        .current_dir(dir);
    let out = c.output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Roadmap 1982: an app's tests find in run-test what its leg of ci.yml prepares. Without it Dyno's test that reads the packages of macOS was
/// red or green by what the machine happened to have.
#[test]
fn an_app_is_prepared_before_its_tests_as_in_its_own_leg() {
    let doc = &YamlLoader::load_from_str(&workflow()).unwrap()[0];
    let steps = doc["jobs"]["run-test"]["steps"].as_vec().unwrap();
    let at = |name: &str| steps.iter().position(|s| s["name"].as_str() == Some(name));
    let prepare = at("Prepare the app").expect("no step prepares the app");
    assert!(at("Check the inputs").unwrap() < prepare && prepare < at("Tests").unwrap());
    // After a step that failed it doesn't run, and when it fails the tests don't.
    assert_eq!(
        steps[prepare]["if"].as_str(),
        Some("${{ success() && runner.os == 'Linux' && startsWith(inputs.workspace, 'apps/') }}")
    );
    assert!(steps[prepare]["continue-on-error"].is_badvalue());
    let env: Vec<_> = steps[prepare]["env"].as_hash().unwrap().iter().collect();
    assert_eq!(
        env,
        [(&Yaml::String("ACTIONS_RUNTIME_TOKEN".into()), &Yaml::String(String::new()))],
        "no credential"
    );
}

/// What the step asks `./dev` for, by what the app's contract says.
#[cfg(unix)]
#[test]
fn the_step_prepares_what_the_contract_declares_and_says_when_it_cannot_know() {
    let run = |workspace: &str, contract: Option<&str>, dev: &str| {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("apps/demo");
        std::fs::create_dir_all(&app).unwrap();
        if let Some(text) = contract {
            std::fs::write(app.join("paddock.ci.json"), text).unwrap();
        }
        run_step_in(dir.path(), "Prepare the app", dev, &[("WORKSPACE", workspace)])
    };
    let (says, declares) = ("echo \"dev $*\"", Some(r#"{"prepare": ["cargo fetch"]}"#));
    for workspace in ["apps/demo", "apps/demo/tools/x"] {
        assert_eq!(
            run(workspace, declares, says),
            (true, "dev ci run demo prepare --kind setup\n".into()),
            "{workspace}"
        );
    }
    assert_eq!(
        run("apps/demo", Some(r#"{"cargo": "."}"#), says),
        (true, "demo declares nothing to prepare\n".into())
    );
    assert!(!run("apps/demo", declares, "exit 3").0, "a command that fails");
    for contract in [None, Some("{\"prepare\": [")] {
        let (ok, said) = run("apps/demo", contract, says);
        assert!(
            !ok && said.contains("::error::") && said.contains("not known"),
            "{contract:?}: {said}"
        );
    }
}

/// The step that proves a rehearsal goes red on each way the job can have run as a branch does.
#[cfg(unix)]
#[test]
fn the_proof_step_refuses_a_job_that_ran_as_a_branch_does() {
    let step = "The release path was taken";
    let source = "/h/bin-release/ab/paddock-dev";
    let linux = [("RUNNER_OS", "Linux"), ("PADDOCK_BUILD_FOLDER", "/t/build-run-test")];
    let with = |more: &[(&'static str, &'static str)]| [&linux[..], more].concat();
    let (ok, said) = run_step(step, source, &linux);
    assert!(
        ok && said.contains("release path taken on Linux") && said.contains("cache is on"),
        "{said}"
    );
    let (ok, said) = run_step(step, source, &with(&[("PADDOCK_SCCACHE_STATE", "off:start-failed-twice")]));
    assert!(ok && said.contains("cache is off:start-failed-twice"), "{said}");
    let host = |tool| with(&[("RUNNER_OS", "Windows"), ("PADDOCK_DEV", tool)]);
    let own = host("D:\\ci\\tools\\release-7-run-test.aB1\\bin-release\\ab\\paddock-dev.exe");
    assert!(run_step(step, "unused", &own).0);
    let shared = host("D:\\ci\\tools\\paddock-dev\\bin-release\\ab\\paddock-dev.exe");
    for (tool, env, want) in [
        ("/h/bin/ab/paddock-dev", with(&[]), "not one of a release alone"),
        (
            source,
            with(&[("PADDOCK_DEV", "/h/bin/ab/paddock-dev")]),
            "not one of a release alone",
        ),
        ("unused", shared, "that other jobs write to"),
        (
            source,
            with(&[("PADDOCK_BUILD_FOLDER", "/ci/target-run-test-s1")]),
            "not build-run-test",
        ),
    ] {
        let (ok, said) = run_step(step, tool, &env);
        assert!(!ok && said.contains("::error::") && said.contains(want), "{want}: {said}");
    }
}

/// `ci run-test` asks the store for the files that `dev` downloads and main's CI writes.
#[test]
fn the_store_is_the_one_that_dev_reads_and_mains_ci_writes() {
    use paddock_dev::ci_runs::run_test::{Os, TOOL_STORE};
    let text = |p: &str| std::fs::read_to_string(repo_root().join(p)).unwrap();
    let store = TOOL_STORE.strip_suffix("/paddock-dev").unwrap();
    let line = format!("_main=${{PADDOCK_DEV_PACKAGES:-{}/{store}}}", paddock_dev::ci_server::REAL);
    assert!(text("dev").contains(&line), "{line}");
    for os in [Os::Linux, Os::Macos, Os::Windows] {
        let file = format!("{}:{}", os.input(), os.tool_file());
        assert!(text("conformance/ci/dev-tool-publish.sh").contains(&file), "{file}");
    }
}

/// Main's tool reaches every `./dev` of the job. A measurement branch without it stops here, and `dev` itself refuses it in every step.
#[cfg(unix)]
#[test]
fn a_measurement_branch_without_mains_tool_stops_at_the_input_check() {
    let real = workflow();
    let doc = &YamlLoader::load_from_str(&real).unwrap()[0];
    let env = &doc["jobs"]["run-test"]["env"];
    assert_eq!(env["PADDOCK_DEV_EXACT_HASH"].as_str(), Some("${{ inputs.tool_hash }}"));
    assert_eq!(env["OWN_TOOL"].as_str(), Some("${{ inputs.own_tool }}"));
    let check = |git_ref: &str, hash: &str| {
        run_step(
            "Check the inputs",
            "unused",
            &[
                ("OS", "linux"),
                ("WORKSPACE", "crates"),
                ("STRESS", "1"),
                ("FILTER", "test(=a)"),
                ("GITHUB_REF", git_ref),
                ("PADDOCK_DEV_EXACT_HASH", hash),
            ],
        )
    };
    let (ok, said) = check("refs/heads/measure/x", "");
    assert!(!ok && said.contains("runs only with main's tool"), "{said}");
    assert!(check("refs/heads/measure/x", "ab12").0);
    assert!(check("refs/heads/fix/x", "").0);
}

/// What starts on the user's own Mac is decided by the machine, not by how the input is spelled, before anything of the branch is there.
#[cfg(unix)]
#[test]
fn the_first_step_decides_what_may_start_on_the_mac() {
    let steps = YamlLoader::load_from_str(&workflow()).unwrap()[0]["jobs"]["run-test"]["steps"].clone();
    assert_eq!(steps[0]["name"].as_str(), Some("Check the machine"));
    // Only on Windows is it left out, and by the runner, not by the input.
    assert_eq!(steps[0]["if"].as_str(), Some("runner.os != 'Windows'"));
    let good = [
        ("OS", "macos"),
        ("RUNNER_OS", "macOS"),
        ("GITHUB_REF", "refs/heads/fix/x"),
        ("GITHUB_SHA", "ab12"),
        ("MAY_RUN", "none()"),
        ("MAY_RUN_AT", "ab12"),
    ];
    let with = |changes: &[(&'static str, &'static str)]| {
        let mut env = good.to_vec();
        for (k, v) in changes {
            env.retain(|(name, _)| name != k);
            env.push((k, v));
        }
        run_step("Check the machine", "unused", &env)
    };
    assert_eq!(with(&[]), (true, String::new()));
    let refused = |changes: &[(&'static str, &'static str)], want: &str| {
        let (ok, said) = with(changes);
        assert!(!ok && said.contains(want) && said.contains("Next: "), "{changes:?}: {said}");
    };
    // The three words and no other spelling, on every machine; a machine that says nothing about itself counts as the Mac.
    for machine in ["macOS", "Linux", ""] {
        for os in ["macOS", "MACOS", "macos ", "", "Linux", "ubuntu-latest"] {
            refused(&[("RUNNER_OS", machine), ("OS", os)], "written exactly so");
        }
    }
    for (machine, os) in [("macOS", "linux"), ("macOS", "windows"), ("", "linux")] {
        refused(&[("RUNNER_OS", machine), ("OS", os)], "the run is for");
    }
    for git_ref in ["refs/heads/measure/x", "refs/heads/trial/measure/x"] {
        refused(&[("GITHUB_REF", git_ref)], "the item's own branch");
        refused(&[("GITHUB_REF", git_ref), ("RUNNER_OS", "")], "user's own Mac");
        assert!(with(&[("GITHUB_REF", git_ref), ("RUNNER_OS", "Linux"), ("OS", "linux")]).0);
    }
    refused(&[("MAY_RUN", "")], "'ci run-test --os macos'");
    // The list is of one commit, and the run is of the branch as it is when the job starts.
    for at in ["", "cd34"] {
        refused(&[("MAY_RUN_AT", at)], "git fetch origin");
    }
    refused(&[("MAY_RUN_AT", ""), ("GITHUB_SHA", "")], "read at commit");
    for (machine, os) in [("Linux", "linux"), ("Windows", "windows")] {
        assert!(with(&[("RUNNER_OS", machine), ("OS", os), ("MAY_RUN", ""), ("MAY_RUN_AT", "")]).0);
    }
}

/// The check that Windows has too, where the first step doesn't run.
#[cfg(unix)]
#[test]
fn the_input_check_takes_the_three_systems_as_they_are_written() {
    let check = |os: &str| {
        let env = [
            ("OS", os),
            ("WORKSPACE", "crates"),
            ("STRESS", "1"),
            ("FILTER", "test(=a)"),
            ("GITHUB_REF", "refs/heads/fix/x"),
        ];
        run_step("Check the inputs", "unused", &env)
    };
    for os in ["linux", "macos", "windows"] {
        assert!(check(os).0, "{os}");
    }
    for os in ["Windows", "WINDOWS", "windows ", "macOS", ""] {
        let (ok, said) = check(os);
        assert!(!ok && said.contains("written exactly so"), "{os}: {said}");
    }
}

/// A rehearsal that was asked for and did not reach the job's environment, or runs on a real tag, stops before anything else.
#[cfg(unix)]
#[test]
fn the_input_check_refuses_a_rehearsal_that_is_none_and_one_on_a_tag() {
    let base = [
        ("OS", "linux"),
        ("WORKSPACE", "crates"),
        ("STRESS", "1"),
        ("FILTER", "test(=a)"),
        ("GITHUB_REF", "refs/heads/x"),
    ];
    let with = |more: &[(&'static str, &'static str)]| [&base[..], more].concat();
    let on = [("REHEARSAL", "true"), ("PADDOCK_TAG_REHEARSAL", "1")];
    let check = |env: &[(&str, &str)]| run_step("Check the inputs", "unused", env);
    assert!(check(&base).0);
    assert!(check(&with(&[("REHEARSAL", "false")])).0);
    let (ok, said) = check(&with(&on));
    assert!(ok && said.contains("REHEARSAL"), "{said}");
    for (more, want) in [
        (vec![on[0]], "not a release's"),
        ([&on[..], &[("GITHUB_REF", "refs/tags/v1.0.0")]].concat(), "real tag"),
    ] {
        let (ok, said) = check(&with(&more));
        assert!(!ok && said.contains(want), "{want}: {said}");
    }
}
