//! The repository contracts the retired `scripts/affected.test.mjs` also held, moved so the script can be retired (ADR 0022 R4): the
//! apps' CI contracts (`paddock.ci.json`) and the host-cleanup process patterns they hand to `dev ci isolation`, the markdown
//! that code reads (declared doc inputs), CODEOWNERS, Renovate and the one npm workspace.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn tracked() -> Vec<String> {
    let out = paddock_proc::command("git")
        .current_dir(root())
        .args(["ls-files"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

fn read(path: &str) -> String {
    // A Windows checkout may turn line ends into CRLF; the contracts are about the text.
    std::fs::read_to_string(root().join(path)).unwrap().replace("\r\n", "\n")
}

fn json(path: &str) -> Value {
    serde_json::from_str(&read(path)).unwrap()
}

/// Every app's `paddock.ci.json` (with its `dir`, as the planner reads it), straight from the tracked files: no `cargo metadata`,
/// which on a loaded host runner took most of the 60 s budget by itself.
fn configs() -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for f in tracked() {
        let Some(app) = f.strip_prefix("apps/").and_then(|r| r.strip_suffix("/paddock.ci.json")) else {
            continue;
        };
        if app.contains('/') {
            continue;
        }
        let mut config = json(&f);
        config["dir"] = Value::String(format!("apps/{app}"));
        out.push((app.to_string(), config));
    }
    out
}

/// Dyno's contract as it was on main from 2026-11-09 to 2026-12-20: `rustChecks` on lines 22 and 40 (conformance/test/core.test.mjs
/// holds the JavaScript readers to the same file).
const KEY_TWICE: &str = "conformance/test/fixtures/contract-key-twice.json";

#[test]
fn the_readers_refuse_a_contract_that_holds_a_key_twice_with_the_file_the_key_and_the_line() {
    use paddock_dev::ci_run::contract;
    let old = read(KEY_TWICE);
    let says = |why: &str| {
        ["line 40", "`rustChecks`", "line 22"]
            .iter()
            .all(|w| why.replace('"', "`").contains(w))
    };

    // What runs the commands of a phase.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("apps/dyno")).unwrap();
    std::fs::write(dir.path().join("apps/dyno/paddock.ci.json"), &old).unwrap();
    for why in [
        contract::load(dir.path(), "dyno").unwrap_err(),
        contract::of_workspace(dir.path(), "apps/dyno").unwrap_err(),
    ] {
        assert!(why.starts_with("apps/dyno/paddock.ci.json") && says(&why), "{why}");
    }
    // The CI model, which the push and CI read for every contract.
    let mut src = paddock_dev::gates::ci::Sources::default();
    src.contracts.insert("dyno".into(), old.clone());
    src.root_contracts.insert("crates".into(), old);
    let problems = paddock_dev::gates::ci::build(&src).problems;
    for file in ["apps/dyno/paddock.ci.json", "crates/paddock.ci.json"] {
        assert!(problems.iter().any(|(f, why)| f == file && says(why)), "{file}: {problems:?}");
    }
}

/// The table `parseContract` is held to as well (conformance/test/core.test.mjs).
const KEY_CASES: &str = "conformance/contract-key-cases.json";

#[test]
fn the_shared_case_table_gives_the_same_answers_as_the_javascript_reader() {
    use paddock_dev::ci_run::contract::parse_text;
    let table = json(KEY_CASES);
    let cases = |list: &str| {
        let cases = table[list].as_array().unwrap_or_else(|| panic!("{KEY_CASES} has no {list}"));
        assert!(!cases.is_empty(), "{list}");
        cases.clone()
    };
    for case in cases("refused") {
        let text = case["text"].as_str().unwrap();
        let says = format!(
            "line {}: the key {} is already on line {} of the same object",
            case["line"],
            case["key"].as_str().unwrap(),
            case["first"]
        );
        let why = parse_text(text).unwrap_err();
        assert!(why.starts_with(&says), "{text}: {why}");
    }
    for case in cases("accepted") {
        let text = case.as_str().unwrap();
        assert_eq!(parse_text(text).unwrap(), serde_json::from_str::<Value>(text).unwrap(), "{text}");
    }
    for case in cases("invalid") {
        assert!(
            parse_text(case.as_str().unwrap()).unwrap_err().starts_with("not valid JSON"),
            "{case}"
        );
    }
}

#[test]
fn live_no_contract_holds_a_key_twice_and_dynos_two_lists_are_one() {
    let contracts: Vec<String> = tracked().into_iter().filter(|f| f.ends_with("paddock.ci.json")).collect();
    assert!(contracts.contains(&"apps/dyno/paddock.ci.json".to_string()), "{contracts:?}");
    for f in contracts {
        paddock_dev::ci_run::contract::parse(&f, &read(&f)).unwrap_or_else(|why| panic!("{why}"));
    }
    // Both lists of the old file.
    let old = read(KEY_TWICE);
    let lists: Vec<Value> = old
        .split("\"rustChecks\": ")
        .skip(1)
        .map(|rest| {
            serde_json::Deserializer::from_str(rest)
                .into_iter::<Value>()
                .next()
                .unwrap()
                .unwrap()
        })
        .collect();
    let both: Vec<Value> = lists.iter().flat_map(|l| l.as_array().unwrap().clone()).collect();
    assert_eq!((lists.len(), both.len()), (2, 4));
    // Nothing of them is lost: its check of four packages is one line for each package now.
    let now = json("apps/dyno/paddock.ci.json");
    for line in both.iter().map(|l| l.as_str().unwrap()) {
        let mut parts = line.split(" -p ");
        let command = parts.next().unwrap();
        let packages: Vec<&str> = parts.collect();
        let wanted = match packages.len() {
            0 | 1 => vec![line.to_string()],
            _ => packages.iter().map(|p| format!("{command} -p {p}")).collect(),
        };
        for line in wanted {
            assert!(
                now["rustChecks"].as_array().unwrap().contains(&Value::String(line.clone())),
                "{line}"
            );
        }
    }
}

#[test]
fn every_folder_under_apps_has_a_ci_contract_whose_cargo_workspace_and_commands_exist() {
    let tracked = tracked();
    let have: BTreeSet<String> = configs().into_iter().map(|(a, _)| a).collect();
    let cfg = configs();
    for entry in std::fs::read_dir(root().join("apps"))
        .unwrap()
        .flatten()
        .filter(|e| paddock_testkit::path::is_dir(e.path()))
    {
        let name = entry.file_name().to_string_lossy().to_string();
        if !tracked.iter().any(|f| f.starts_with(&format!("apps/{name}/"))) {
            continue;
        }
        assert!(
            have.contains(&name),
            "apps/{name}/paddock.ci.json is missing (the CI contract of its matrix leg)"
        );
        let app = &cfg.iter().find(|(a, _)| *a == name).unwrap().1;
        if let Some(c) = app["cargo"].as_str().filter(|c| !c.is_empty()) {
            assert!(
                root().join("apps").join(&name).join(c).join("Cargo.toml").try_exists().unwrap(),
                "{name}: cargo folder {c} has no Cargo.toml"
            );
        }
        for k in ["prepare", "checks"] {
            assert!(app.get(k).is_none_or(Value::is_array), "{name}: {k} is a list of commands");
        }
    }
}

/// What in a workflow builds or publishes an installer: a tag that starts it, a job named `bundle` (the name every `releaseProof` counts
/// on), and a job that can write or publish.
fn release_signs(workflow: &str) -> Vec<String> {
    let doc = &yaml_rust2::YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut signs = Vec::new();
    if !doc["on"]["push"]["tags"].is_badvalue() {
        signs.push("a tag starts it".to_string());
    }
    let jobs = doc["jobs"].as_hash().expect("a workflow has jobs");
    for (id, job) in jobs {
        let id = id.as_str().unwrap();
        if id.starts_with("bundle") || job["name"].as_str().is_some_and(|n| n.starts_with("bundle")) {
            signs.push(format!("the job {id} builds an installer"));
        }
        if crate::write_jobs::can_publish(doc, job) {
            signs.push(format!("the job {id} can publish"));
        }
    }
    signs
}

#[test]
fn an_app_that_releases_nothing_has_no_workflow_that_builds_or_publishes_an_installer() {
    let tests = "on:\n  push:\n    branches: [main]\njobs:\n  rust-test:\n    name: rust tests\n    steps:\n      - run: cargo test\n";
    assert_eq!(release_signs(tests), Vec::<String>::new());
    for (more, sign) in [
        (tests.replace("    branches: [main]\n", "    tags: [\"a-v*\"]\n"), "a tag starts it"),
        (format!("{tests}  bundle:\n    steps: []\n"), "the job bundle builds an installer"),
        (
            format!("{tests}  mac:\n    name: bundle (macos)\n    steps: []\n"),
            "the job mac builds an installer",
        ),
        (
            format!("{tests}  release:\n    permissions:\n      contents: write\n    steps: []\n"),
            "the job release can publish",
        ),
    ] {
        assert_eq!(release_signs(&more), [sign], "{more}");
    }
    // The real workflow that publishes shows two of them; an app that releases something says so in its contract (the test below).
    assert_eq!(
        release_signs(&read(".gitea/workflows/publish.yml")),
        ["a tag starts it", "the job publish can publish"]
    );
}

/// User decision 307 (2026-12-07): the workflow of an app that has a release workflow declares what a pass of it must show
/// (`releaseProof`: the gates' jobs and legs, the bundle jobs, or `none` with the reason when it releases nothing), and `./dev ci rule54` and
/// `landing-held` judge a run by it (ER-22: the one declaration). An app with no release workflow declares none; a declaration the reader
/// refuses (an unknown key, an empty stage) fails here, and so does a declared job that no workflow of the run has.
#[test]
fn every_app_with_a_release_workflow_declares_what_a_pass_must_show_and_the_others_declare_none() {
    use paddock_dev::ci_runs::rule54::Declared;
    let tracked = tracked();
    let (mut with, mut releases_nothing) = (Vec::new(), Vec::new());
    for (name, app) in configs() {
        let declared = app["workflow"].as_str().filter(|w| !w.is_empty());
        let own = format!(".gitea/workflows/{name}-release.yml");
        let has_release = declared.is_some() || tracked.contains(&own);
        if !has_release {
            assert!(
                app.get("releaseProof").is_none(),
                "{name} has no release workflow, so its releaseProof describes nothing"
            );
            continue;
        }
        let workflow = declared.map_or(own, |w| format!(".gitea/workflows/{w}"));
        let proof = match Declared::parse(&app, &name).unwrap_or_else(|e| panic!("{e}")) {
            Declared::Shows(proof) => proof,
            Declared::Nothing(why) => {
                let found = release_signs(&read(&workflow));
                assert!(
                    found.is_empty(),
                    "{name} says that it releases nothing ({why}), but {workflow}: {found:?}. Say in releaseProof what a pass must show."
                );
                releases_nothing.push(name);
                continue;
            }
        };
        let jobs = |wf: &str| -> Vec<String> {
            paddock_ci_config::jobs::runner_jobs(&read(wf))
                .unwrap_or_else(|p| panic!("{wf}: {p:?}"))
                .into_iter()
                .map(|j| j.name.replace("${{ matrix.app }}", &name))
                .collect()
        };
        let mut names = jobs(&workflow);
        names.extend(jobs(".gitea/workflows/app-release.yml"));
        names.extend(jobs(".gitea/workflows/ci.yml"));
        for job in &proof.gates_jobs {
            assert!(
                names.contains(job),
                "{name}: releaseProof names the job {job:?}, which none of its workflows has"
            );
        }
        for leg in proof.gates_legs.iter().chain(&proof.bundle_legs) {
            assert!(
                names.iter().any(|n| n.starts_with(leg.as_str())),
                "{name}: releaseProof names a leg {leg:?} that no job of its workflows starts with"
            );
        }
        with.push(name);
    }
    // An app releases nothing before its GPUI version (roadmap 1706).
    assert!(with.contains(&"dyno".to_string()), "{with:?}");
    assert!(
        releases_nothing.is_empty(),
        "no app's workflow says that it releases nothing: {releases_nothing:?}"
    );
}

/// `dev ci isolation pattern <pattern>`, the command the host-cleanup step runs for each pattern. Run 7724's log showed a `[^/\\]` class
/// reaching the old shell script as `[^/\]` through a Windows command line; the tool reads its arguments as given.
fn pattern_command(pattern: &str, env: &[(&str, String)]) -> std::process::Output {
    let mut cmd = crate::dev_bin::command();
    cmd.args(["ci", "isolation", "pattern"]).arg(pattern).env("PATH", "/usr/bin:/bin");
    if let Ok(v) = std::env::var("SYSTEMROOT") {
        cmd.env("SYSTEMROOT", v);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

const JOB_TMP: &str = "/Users/x/gitea-runner/work/0123456789abcdef/tmp";
const OTHER_TMP: &str = "/Users/x/gitea-runner/work/fedcba9876543210/tmp";

/// A paddock.ci.json process pattern as host-cleanup runs it: `{tmp}`, `{build}` and `{slot}` filled in by the real
/// `dev ci isolation pattern` for a sample job (slot s1, its runner folder, its build folder), as a regular expression;
/// `None` when the tool refuses it (not anchored on a folder of the job).
fn scoped(pattern: &str, app: &str, os: &str) -> Option<Regex> {
    let win = if os == "Windows" { "C:" } else { "" };
    let out = pattern_command(
        pattern,
        &[
            ("RUNNER_OS", os.to_string()),
            ("PADDOCK_CI_SLOT", "s1".to_string()),
            ("PADDOCK_JOB_TEMP", format!("{win}{JOB_TMP}")),
            ("PADDOCK_BUILD_FOLDER", format!("{win}/Users/x/.paddock-ci/target-{app}-app-s1")),
        ],
    );
    if !out.status.success() {
        // Shown with a failing test: why the tool refused this pattern on this host.
        eprintln!(
            "dev ci isolation pattern refused {pattern:?} ({os}): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    out.status
        .success()
        .then(|| Regex::new(String::from_utf8_lossy(&out.stdout).trim()).unwrap())
}

fn scoped_all(app: &str, patterns: &[&str]) -> Vec<Option<Regex>> {
    patterns
        .iter()
        .flat_map(|p| [scoped(p, app, "macOS"), scoped(p, app, "Windows")])
        .collect()
}

fn patterns_of(app: &Value) -> Vec<&str> {
    app["processPatterns"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

#[test]
fn an_apps_host_cleanup_patterns_match_its_own_paths_and_never_the_real_runner_or_another_job() {
    let real = [
        "gitea-runner daemon",
        "/usr/local/bin/gitea-runner daemon",
        "/Users/x/runners/main/bin/gitea-runner daemon",
        "/opt/act_runner/act_runner daemon",
        "C:\\runner\\act_runner.exe daemon",
        "/Users/x/actions-runner/Runner.Listener run",
    ];
    let ours: Vec<(&str, Vec<String>)> = vec![
        (
            "dyno",
            vec![
                "/Users/x/.paddock-ci/target-dyno-app-s1/debug/dyno-test-plugin echo".into(),
                "C:\\Users\\x\\.paddock-ci\\target-dyno-app-s1\\debug\\dyno-test-plugin.exe".into(),
                format!("{JOB_TMP}/dyno-it-plugins-Xk3a9Q/p1/plugin"),
            ],
        ),
        (
            "pitwall",
            vec!["/Users/x/.paddock-ci/target-pitwall-app-s1/debug/pitwall-fake-engine --port 4455".into()],
        ),
        (
            "pitcrew",
            vec![
                format!("{JOB_TMP}/pitcrew-it-stop-4242/runner/bin/gitea-runner daemon"),
                "C:\\Users\\x\\gitea-runner\\work\\0123456789abcdef\\tmp\\pitcrew-it-stop-7\\runner\\bin\\gitea-runner.exe daemon".into(),
                "/Users/x/.paddock-ci/target-pitcrew-app-s1/debug/examples/fake_runner --exit-after 5".into(),
            ],
        ),
        (
            "spotter",
            vec![
                "/Users/x/.paddock-ci/test-browser-spotter-s1/chrome-mac/Google Chrome for Testing --headless".into(),
                "C:\\Users\\x\\.paddock-ci\\test-browser-spotter-s1\\chrome-win64\\chrome.exe --headless".into(),
            ],
        ),
    ];
    let other_job: Vec<(&str, Vec<String>)> = vec![
        (
            "dyno",
            vec![
                "/Users/x/.paddock-ci/target-dyno-app-s2/debug/dyno-test-plugin echo".into(),
                format!("{OTHER_TMP}/dyno-it-plugins-Xk3a9Q/p1/plugin"),
            ],
        ),
        (
            "pitwall",
            vec!["/Users/x/.paddock-ci/target-pitwall-app-s2/debug/pitwall-fake-engine".into()],
        ),
        (
            "pitcrew",
            vec![
                format!("{OTHER_TMP}/pitcrew-it-stop-4242/runner/bin/gitea-runner daemon"),
                "/Users/x/.paddock-ci/target-pitcrew-app-s2/debug/examples/fake_runner".into(),
            ],
        ),
        (
            "spotter",
            vec![
                "/Users/x/.paddock-ci/test-browser-spotter-s2/chrome-mac/Google Chrome for Testing".into(),
                "/Users/x/.paddock-ci/test-browser-spotter-s12/chrome-mac/Google Chrome for Testing".into(),
                "C:\\Users\\x\\.paddock-ci\\test-browser-spotter-s2\\chrome.exe".into(),
            ],
        ),
    ];
    let mut checked = 0;
    let anchored = Regex::new(r"\{(tmp|build|slot)\}").unwrap();
    for (name, app) in configs() {
        let pats = patterns_of(&app);
        if pats.is_empty() {
            continue;
        }
        let mine = &ours
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name} has process patterns: list its own and another job's command lines here"))
            .1;
        let theirs = &other_job.iter().find(|(n, _)| *n == name).unwrap().1;
        let res = scoped_all(&name, &pats);
        assert!(
            res.iter().all(Option::is_some),
            "{name}: every pattern is anchored on a folder of the job ({{tmp}}, {{build}} or {{slot}})"
        );
        let res: Vec<Regex> = res.into_iter().flatten().collect();
        for line in mine {
            assert!(res.iter().any(|r| r.is_match(line)), "{name}: no pattern matches {line}");
        }
        for r in &res {
            for line in real.iter().map(|s| s.to_string()).chain(theirs.iter().cloned()) {
                assert!(!r.is_match(&line), "{name}: {r} would kill {line}");
            }
            checked += 1;
        }
        assert!(
            app.get("processes").is_none(),
            "{name}: no exact process names (they match every job's processes)"
        );
        for p in pats {
            assert!(anchored.is_match(p), "{name}: {p} names no folder of the job");
        }
    }
    assert!(checked >= 2);
}

#[test]
fn pitwalls_and_dynos_patterns_never_reach_an_installed_app_another_job_or_the_users_own_tools() {
    let cfg = configs();
    let pitwall = patterns_of(&cfg.iter().find(|(a, _)| a == "pitwall").unwrap().1)
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let pitwall: Vec<&str> = pitwall.iter().map(String::as_str).collect();
    let ours = "/Users/x/.paddock-ci/target-pitwall-app-s1/debug/pitwall-fake-engine --port 4455";
    let near = [
        "/Applications/Pitwall.app/Contents/MacOS/pitwall-server --port 8080",
        "/Applications/Pitwall.app/Contents/MacOS/pitwall-fake-engine",
        "/Users/x/.paddock-ci/target-spotter-app-s1/debug/pitwall-fake-engine",
        "/Users/x/.paddock-ci/target-pitwall-bundle-s1/debug/pitwall-fake-engine",
        "/Users/x/.paddock-ci/target-pitwall-app-s2/debug/pitwall-fake-engine",
        "/Users/x/.paddock/engines/llama-server --port 8081 -m model.gguf",
        "/Users/x/dev/pitwall/target/debug/pitwall-fake-engine",
        "/opt/homebrew/bin/llama-server --port 8080",
    ];
    for r in scoped_all("pitwall", &pitwall).into_iter().flatten() {
        // Only the macOS spelling is a command line of this sample; the Windows one anchors on C:/.
        if r.is_match(ours) {
            for l in near {
                assert!(!r.is_match(l), "{r} would kill {l}");
            }
        }
    }
    assert!(
        scoped_all("pitwall", &pitwall).into_iter().flatten().any(|r| r.is_match(ours)),
        "pitwall's pattern misses its own server"
    );
    let dyno = patterns_of(&cfg.iter().find(|(a, _)| a == "dyno").unwrap().1)
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let dyno: Vec<&str> = dyno.iter().map(String::as_str).collect();
    let near = [
        "/Users/x/Library/Application Support/Dyno/plugins/p1/plugin".to_string(),
        format!("{JOB_TMP}/other-it-plugins-Xk3a9Q/p1/plugin"),
        format!("{JOB_TMP}/dyno-it-plugins-Xk3a9Q/p1/plugin.toml"),
        "/var/folders/ab/T/dyno-it-plugins-Xk3a9Q/p1/plugin".to_string(),
        format!("{OTHER_TMP}/dyno-it-plugins-Xk3a9Q/p1/plugin"),
        "/Applications/Dyno.app/Contents/MacOS/dyno-agent run".to_string(),
        "/Applications/Dyno.app/Contents/MacOS/dyno-helper".to_string(),
        "/Users/x/.paddock-ci/target-dyno-bundle-s1/debug/dyno-test-plugin echo".to_string(),
        "/Users/x/.paddock-ci/target-spotter-app-s1/debug/dyno-test-plugin echo".to_string(),
        "/Users/x/.paddock-ci/target-dyno-app-s1/debug/dyno-agent run".to_string(),
        "/Users/x/.paddock-ci/target-dyno-app-s2/debug/dyno-bench cpu".to_string(),
        "/Users/x/.paddock-ci/target-dyno-app2/debug/dyno-bench cpu".to_string(),
        "/Users/x/dev/dyno/target/debug/dyno-test-plugin echo".to_string(),
        "C:\\Program Files\\Dyno\\dyno-agent.exe".to_string(),
    ];
    for r in scoped_all("dyno", &dyno).into_iter().flatten() {
        for l in &near {
            assert!(!r.is_match(l), "{r} would kill {l}");
        }
    }
}

#[test]
fn job_isolation_refuses_a_process_pattern_that_names_no_folder_of_the_job() {
    assert!(
        scoped(r"[/\\]pitcrew-it-[^/]+[/\\]gitea-runner", "pitcrew", "macOS").is_none(),
        "a temp prefix alone matches every job"
    );
    assert!(
        scoped("fake_runner", "pitcrew", "macOS").is_none(),
        "an exact name matches every job"
    );
    let out = pattern_command("{tmp}/x", &[("RUNNER_OS", "macOS".to_string())]);
    assert!(!out.status.success(), "no job temp folder: nothing to anchor on");
}

/// The markdown files that code under `root` reads (a quoted repo path or an `include_str!`). Whole-tree: `git grep` over the tracked
/// code files. Whether each is a declared input of the planner is `tree::graph_every_markdown_file_that_code_reads_is_a_declared_input`.
pub(crate) fn markdown_that_code_reads(root: &Path) -> BTreeSet<String> {
    // include_str!("rel.md") is resolved from its file; quoted repo paths ('docs/x.md', "apps/a/README.md") are taken as is.
    let pattern = r#"include_str!\("[^"]+\.md"\)|['"](docs|apps|crates|ui)/[A-Za-z0-9_./-]+\.md['"]"#;
    let out = paddock_dev::git_env::git()
        .current_dir(root)
        .args(["grep", "-E", pattern, "--", "*.rs", "*.mjs", "*.ts", "*.cjs"])
        .output()
        .unwrap();
    let ls = paddock_dev::git_env::git().current_dir(root).args(["ls-files"]).output().unwrap();
    let tracked: BTreeSet<String> = String::from_utf8_lossy(&ls.stdout).lines().map(String::from).collect();
    let re = Regex::new(pattern).unwrap();
    let include = Regex::new(r#"include_str!\("([^"]+)"\)"#).unwrap();
    let comment = Regex::new(r"^\s*(//|\*|#)").unwrap();
    let mut read = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((file, text)) = line.split_once(':') else { continue };
        if comment.is_match(text) || in_docs_folder(file) {
            continue; // a comment names the file, nothing reads it; a docs tool reading docs is docs
        }
        if matches!(
            file,
            "tools/paddock-dev/tests/it/contracts.rs" | "tools/paddock-dev/tests/it/tree.rs"
        ) {
            continue; // these files name docs as test data
        }
        if file == "conformance/test/union-merge.test.mjs" {
            continue; // it asks git for the docs' merge attribute (`git check-attr`) and never reads their text
        }
        for m in re.find_iter(text) {
            let path = match include.captures(m.as_str()) {
                Some(c) => normalize(&format!("{}/{}", file.rsplit_once('/').map_or(".", |(d, _)| d), &c[1])),
                None => m.as_str()[1..m.as_str().len() - 1].to_string(),
            };
            // The pattern ends in `.md`, so a tracked path is a documentation file.
            if tracked.contains(&path) {
                read.insert(path);
            }
        }
    }
    read
}

/// A file under a documentation folder (`docs/`, `apps/<app>/docs/`): a docs tool reading docs is docs.
fn in_docs_folder(file: &str) -> bool {
    file.starts_with("docs/")
        || file
            .strip_prefix("apps/")
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(_, rest)| rest.starts_with("docs/"))
}

/// The finder sees a script's markdown reads (the reviewed case: scripts/new-app.mjs).
#[test]
fn a_script_reading_markdown_files_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = paddock_proc::command("git").current_dir(dir.path()).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/zz-undeclared-input.md"), "x\n").unwrap();
    std::fs::write(dir.path().join("docs/rules.md"), "x\n").unwrap();
    std::fs::write(
        dir.path().join("scripts/new-app.mjs"),
        "const a = readFileSync('docs/zz-undeclared-input.md');\nconst b = readFileSync('docs/rules.md');\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    let read = markdown_that_code_reads(dir.path());
    assert_eq!(
        read.into_iter().collect::<Vec<_>>(),
        ["docs/rules.md", "docs/zz-undeclared-input.md"],
        "both reads are found"
    );
}

/// Every test of this file runs in the conformance job's step (ER-41: that job is planned for every change, so the whole-tree
/// contracts do not depend on which project a change marks). The step's filter is read from the conformance contract.
#[test]
fn every_contracts_test_runs_in_the_conformance_step_and_in_the_tools_whole_suite() {
    let contract = json("conformance/paddock.ci.json");
    let step = contract["toolTests"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|l| l.contains("nextest") && l.contains("contracts::"))
        .expect("conformance/paddock.ci.json `toolTests` has a nextest step for contracts::");
    let filter = step
        .split("-E ")
        .nth(1)
        .expect("the step passes a filter with -E")
        .trim()
        .trim_matches('\'');
    // The clauses of `test(/a/) | test(/b/)`: each is one regex.
    let clauses: Vec<Regex> = filter
        .split(" | ")
        .map(|c| {
            Regex::new(
                c.strip_prefix("test(/")
                    .and_then(|f| f.strip_suffix("/)"))
                    .expect("the filter is `test(/regex/)` clauses joined by ` | `"),
            )
            .unwrap()
        })
        .collect();
    let selected = |name: &str| clauses.iter().any(|r| r.is_match(name));
    // This file's tests, listed from this binary.
    let exe = std::env::current_exe().unwrap();
    let out = paddock_proc::command(exe).args(["--list", "--format", "terse"]).output().unwrap();
    let all: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix(": test").map(String::from))
        .collect();
    let mine: Vec<&String> = all.iter().filter(|n| n.starts_with("contracts::")).collect();
    assert!(
        mine.len() >= 8,
        "a positive control: this file's tests were listed ({})",
        mine.len()
    );
    let missed: Vec<&&String> = mine.iter().filter(|n| !selected(n)).collect();
    assert!(missed.is_empty(), "contracts tests the conformance step does not run: {missed:?}");
    assert!(
        !all.iter().filter(|n| !n.starts_with("contracts::")).any(|n| selected(n)),
        "the filter selects no other test of this binary"
    );
    // The audit tests that read the shared fixtures or the family's allow list (whole-tree files of scripts/ and the repository):
    // found in the source of the library's own audit tests (they are not in this binary), and selected exactly.
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/audit/tests.rs")).unwrap();
    let mut reading = BTreeSet::new();
    let mut others = BTreeSet::new();
    for chunk in source.split("#[test]\n").skip(1) {
        let Some(name) = chunk.strip_prefix("fn ").and_then(|c| c.split('(').next()) else {
            continue;
        };
        let name = format!("audit::tests::{name}");
        let body = chunk.split("\n}\n").next().unwrap_or(chunk);
        if body.contains("cases(") || body.contains("fixtures(") || body.contains(r#".join("../..")"#) {
            reading.insert(name);
        } else {
            others.insert(name);
        }
    }
    assert!(
        reading.len() >= 3,
        "a positive control: the fixture-reading audit tests were found: {reading:?}"
    );
    let unselected: Vec<&String> = reading.iter().filter(|n| !selected(n)).collect();
    assert!(
        unselected.is_empty(),
        "audit tests that read whole-tree fixtures but are not in the conformance step: {unselected:?}"
    );
    let extra: Vec<&String> = others.iter().filter(|n| selected(n)).collect();
    assert!(extra.is_empty(), "the step selects audit tests that read no fixture: {extra:?}");
    // The step stays out when the jobs `paddock-dev` run the whole suite (roadmap 2065), so no setting of nextest may hide a test from it.
    let settings: toml::Value = toml::from_str(&read("tools/paddock-dev/.config/nextest.toml")).unwrap();
    for profile in ["default", "ci"] {
        let profile = &settings["profile"][profile];
        assert!(
            profile.get("slow-timeout").is_some() || profile.get("junit").is_some(),
            "the profile was read"
        );
        assert!(profile.get("default-filter").is_none(), "a whole run leaves tests out: {profile:?}");
    }
}

fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            s => parts.push(s), // a leading `..` stays, as in posix.normalize
        }
    }
    parts.join("/")
}

#[test]
fn codeowners_is_in_gitea_form_and_owns_every_tracked_file() {
    let text = read("CODEOWNERS");
    let unescaped_dot = Regex::new(r"(^|[^\\])\.([^*+?]|$)").unwrap();
    let mut rules = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let mut parts = l.split_whitespace();
        let pattern = parts.next().unwrap();
        let who: Vec<&str> = parts.collect();
        assert!(!who.is_empty() && who.iter().all(|w| w.starts_with('@')), "owners in {l:?}");
        assert!(!unescaped_dot.is_match(pattern), "unescaped dot in {pattern}");
        assert!(!pattern.contains("**"), "{pattern} is a glob, not a Go regular expression");
        rules.push(Regex::new(&format!("^{pattern}$")).unwrap());
    }
    for f in tracked() {
        assert!(rules.iter().any(|r| r.is_match(&f)), "{f} has no owner");
    }
}

#[test]
fn renovate_covers_every_workspace_and_one_npm_workspace_has_one_lock() {
    let r = json("renovate.json");
    let ignore: Vec<&str> = r["ignorePaths"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(ignore.contains(&"**/node_modules/**") && ignore.contains(&"apps/*/target/**"));
    let groups: Vec<&str> = r["packageRules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["groupName"].as_str())
        .collect();
    assert_eq!(groups, ["weekly dependency updates", "rust patch updates"]);
    assert_eq!(r["lockFileMaintenance"]["enabled"], true);
    assert_eq!(r["lockFileMaintenance"]["additionalBranchPrefix"], "{{packageFileDir}}-");
    let extra: Vec<String> = tracked()
        .into_iter()
        .filter(|f| f.ends_with("package-lock.json") && f != "package-lock.json" && !f.starts_with("templates/") && !f.contains("/golden/"))
        .collect();
    assert!(extra.is_empty(), "{extra:?}");
    let root = json("package.json");
    let ws: Vec<&str> = root["workspaces"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(ws, ["conformance"]);
    let names: Vec<String> = ws
        .iter()
        .filter(|w| !w.contains('*'))
        .map(|w| json(&format!("{w}/package.json"))["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names.iter().collect::<BTreeSet<_>>().len(),
        names.len(),
        "workspace package names are unique"
    );
}

#[test]
fn the_root_agents_md_links_the_rules_and_carries_every_common_doc_block_verbatim() {
    let agents = read("AGENTS.md");
    assert!(agents.contains("[docs/rules.md](docs/rules.md)"));
    assert!(
        !agents.contains("1. **One app at a time.**"),
        "the rules are linked, not copied (ADR 0014 §9)"
    );
    let blocks = json("docs/blocks/blocks.json");
    for name in blocks["defaultTargets"]["AGENTS.md"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|n| *n != "rules")
    {
        let file = blocks["blocks"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap()["file"]
            .as_str()
            .unwrap();
        let text = read(&format!("docs/blocks/{file}"));
        assert!(agents.contains(text.trim()), "docs/blocks/{file} is in AGENTS.md as it is");
    }
}

/// Branches run by dispatch, so opening or updating a pull request starts no CI run: no workflow listens on `pull_request` or `pull_request_target`; branches and trains run by dispatch. The `on:` keys
/// are read by C100's workflow parser, so every form (`on: [push, pull_request]`, a mapping, a list) is seen.
#[test]
fn no_workflow_runs_on_a_pull_request() {
    let mut found = Vec::new();
    for f in tracked()
        .into_iter()
        .filter(|f| f.starts_with(".gitea/workflows/") && (f.ends_with(".yml") || f.ends_with(".yaml")))
    {
        let events = paddock_dev::gates::ci::workflow_events(&f, &read(&f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        if events.contains("pull_request") || events.contains("pull_request_target") {
            found.push(f);
        }
    }
    assert!(
        found.is_empty(),
        "these workflows run on pull requests, while branches run by dispatch: {found:?}"
    );
}

/// The active apps (docs/ci-active-apps.toml, tools/paddock-dev/src/active_apps.rs) read through the one accessor and name only apps
/// that have a CI contract; the how-to is documented.
#[test]
fn the_active_apps_name_only_apps_with_a_contract_and_are_documented() {
    let set = paddock_dev::active_apps::ActiveApps::parse(&read(paddock_dev::active_apps::FILE)).unwrap_or_else(|e| panic!("{e}"));
    let apps: BTreeSet<String> = configs().into_iter().map(|(a, _)| a).collect();
    assert!(apps.len() >= 5, "a positive control: the apps were listed ({apps:?})");
    set.check_known(&apps).unwrap_or_else(|e| panic!("{e}"));
    // Positive control: a name that is not an app is refused.
    let mut typo = set.clone();
    typo.active.insert("not-an-app".into());
    assert!(typo.check_known(&apps).is_err());
    assert!(
        read("docs/ci-schedules.md").contains("## Active apps"),
        "docs/ci-schedules.md documents the set"
    );
}

/// Doctests are off (user 2026-11-24; crates/README.md, "Doctests"): no Rust doc comment holds a runnable example, so one does not come
/// back silently. In the conformance tests (`contracts::`), so it runs on every push and in CI's conformance job whatever changed (ER-41).
mod doc_examples {
    use std::path::Path;

    fn fixture(path: &str) -> bool {
        path.starts_with("tools/paddock-dev/tests/") || path.contains("/fixtures/") || path.contains("/vendor/")
    }

    /// The fence info strings rustdoc runs or compiles: empty, `rust`, and its test attributes. `text`, `ignore` and any other language
    /// are not code rustdoc touches.
    fn runnable(info: &str) -> bool {
        let words: Vec<&str> = info.split([',', ' ', '\t']).filter(|w| !w.is_empty()).collect();
        if words.iter().any(|w| *w == "ignore" || *w == "text") {
            return false;
        }
        words.iter().all(|w| {
            matches!(
                *w,
                "rust" | "no_run" | "should_panic" | "compile_fail" | "test_harness" | "standalone_crate"
            ) || w.starts_with("edition")
                || (w.len() == 5 && w.starts_with('E') && w[1..].bytes().all(|b| b.is_ascii_digit()))
        })
    }

    /// The 1-based lines of the runnable examples in the doc comments (`///`, `//!`) of one Rust source.
    fn runnable_examples(text: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut open: Option<String> = None;
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            let Some(doc) = t.strip_prefix("///").or_else(|| t.strip_prefix("//!")) else {
                open = None;
                continue;
            };
            let doc = doc.trim_start();
            let fence: String = doc.chars().take_while(|c| *c == '`' || *c == '~').collect();
            if fence.len() < 3 || fence.chars().any(|c| c != fence.chars().next().unwrap_or('`')) {
                continue;
            }
            match &open {
                None => {
                    if runnable(doc[fence.len()..].trim()) {
                        out.push(i + 1);
                    }
                    open = Some(fence);
                }
                Some(o) if fence.starts_with(o.as_str()) && doc[fence.len()..].trim().is_empty() => open = None,
                Some(_) => {}
            }
        }
        out
    }

    #[test]
    fn no_rust_doc_comment_holds_a_runnable_example() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ls = paddock_proc::command("git")
            .current_dir(&root)
            .args(["ls-files", "-z", "--", "*.rs"])
            .output()
            .unwrap();
        assert!(ls.status.success(), "git ls-files failed: {}", String::from_utf8_lossy(&ls.stderr));
        let files: Vec<String> = String::from_utf8_lossy(&ls.stdout)
            .split('\0')
            .filter(|f| !f.is_empty())
            .map(String::from)
            .collect();
        assert!(files.len() > 500, "too few Rust files tracked: {}", files.len());
        let mut found = Vec::new();
        for f in files.iter().filter(|f| !fixture(f)) {
            let Ok(text) = std::fs::read_to_string(root.join(f)) else {
                continue;
            };
            found.extend(runnable_examples(&text).into_iter().map(|l| format!("{f}:{l}")));
        }
        assert!(
            found.is_empty(),
            "runnable doc examples (doctests are off: make them ```text, crates/README.md \"Doctests\"):\n{}",
            found.join("\n")
        );
    }

    /// Positive control: a bare, a `rust`, a `no_run` and a `compile_fail` example are found; `text`, `ignore`, another language and a
    /// fence in a plain comment are not.
    #[test]
    fn a_runnable_example_is_found_and_a_text_block_is_not() {
        let text = "/// ```\n/// let a = 1;\n/// ```\n//! ```rust\n//! x\n//! ```\n/// ```no_run\n/// ```\n/// ```compile_fail,E0080\n/// ```\n\
                    /// ```text\n/// ```\n/// ```ignore\n/// ```\n/// ```toml\n/// ```\n// ```\n// ```\n";
        assert_eq!(runnable_examples(text), [1, 4, 7, 9]);
        assert!(runnable_examples("/// ```text\n/// ```\n").is_empty());
    }
}

/// Decision 321 (2026-12-08): Debrief, Dyno, Pitcrew and Pitwall lint Windows too, so an import or helper left behind a `cfg(unix)`
/// test is found by the push's xwin Clippy, not by CI's Windows leg (run 9846).
#[test]
fn the_four_apps_with_windows_code_opt_into_the_windows_clippy() {
    let opted: BTreeSet<String> = configs()
        .into_iter()
        .filter(|(_, c)| c["windowsClippy"] == true)
        .map(|(n, _)| n)
        .collect();
    for app in ["debrief", "dyno", "pitcrew", "pitwall"] {
        assert!(opted.contains(app), "apps/{app}/paddock.ci.json has no windowsClippy: {opted:?}");
    }
}

/// What the plan job asks of every tree, asked of this one: each declared project and each app is tested, or says why not.
#[test]
fn every_project_and_app_of_this_repository_is_tested_or_says_why_not() {
    let projects = paddock_dev::repo_inputs::load(&root()).unwrap().projects;
    let configs = configs();
    assert!(
        projects.len() >= 8 && configs.len() >= 7,
        "looked at {} projects and {} apps",
        projects.len(),
        configs.len()
    );
    let graph = paddock_dev::plan::RepoGraph {
        apps: configs.iter().map(|(a, _)| a.clone()).collect(),
        configs: configs.into_iter().collect(),
        ..Default::default()
    };
    assert_eq!(
        paddock_dev::plan_graph::without_a_job(&projects, &graph, &paddock_dev::run_scope::load_model(&root()).unwrap()),
        Vec::<String>::new()
    );
}

/// Decisions 892 and 907 of 2026-12-22: the nightly tests the foundation and the active apps, and
/// `weekly-apps.yml` tests every app that is a leg of ci.yml, once a week, by name, whatever the set says, so no switch of the set leaves an
/// app tested by nobody (ER-33). It runs on one day a week, is a workflow of its own (so no reader of
/// "the newest nightly" reads it) and writes no green mark.
#[test]
fn the_live_weekly_workflow_tests_every_ci_leg_app_and_is_not_a_night() {
    let weekly = read(".gitea/workflows/weekly-apps.yml");
    let called: BTreeSet<String> = Regex::new(r"(?m)^      app: (\S+)$")
        .unwrap()
        .captures_iter(&weekly)
        .map(|c| c[1].to_string())
        .collect();
    // Each app that is a leg of ci.yml. A call for one without would show green with nothing run.
    let legs = |all: Vec<(String, Value)>| -> BTreeSet<String> {
        let own = |c: &Value| c["workflow"].as_str().is_some_and(|w| !w.is_empty());
        all.into_iter()
            .filter(|(_, c)| paddock_dev::active_apps::has_ci(c) && !own(c))
            .map(|(name, _)| name)
            .collect()
    };
    let without_cargo = vec![("page".to_string(), json!({"checks": ["true"]}))];
    assert_eq!(
        legs(without_cargo),
        ["page".to_string()].into(),
        "an app with checks only is a leg too"
    );
    assert_eq!(
        called,
        legs(configs()),
        "weekly-apps.yml calls ci.yml for exactly the apps that ci.yml tests and that have no workflow of their own"
    );
    let cron = Regex::new(r#"cron: "(\d+) (\d+) \* \* (\d)""#)
        .unwrap()
        .captures(&weekly)
        .expect("one weekly cron line");
    let (minute, hour): (u32, u32) = (cron[1].parse().unwrap(), cron[2].parse().unwrap());
    assert_eq!(weekly.matches("cron:").count(), 1, "one run a week");
    let local = (hour * 60 + minute + 8 * 60) % (24 * 60);
    assert!(
        (5 * 60..=21 * 60).contains(&local),
        "its Windows legs (59 min one after another in nightly 11599) end well before the Proxmox backup at 00:00 UTC+8: {local}"
    );
    assert!(
        weekly.contains("workflow: weekly-apps.yml"),
        "it gives way to a landing like the other schedules"
    );
    assert!(
        !weekly.contains("nightly-mark") && !weekly.contains("mark the green"),
        "a weekly run writes no green nightly mark"
    );
    // The nightly calls ci.yml once, for everything it plans, and names no app.
    let nightly = read(".gitea/workflows/nightly.yml");
    assert!(
        !Regex::new(r"(?m)^      app: ").unwrap().is_match(&nightly),
        "the nightly names no app: the active set says which"
    );
}

/// Which app the daily run of Debrief names to `ci schedule-skip` on the day `weekday` (1 is Monday): the step's own script, with a stand-in
/// for `date`.
#[cfg(unix)]
fn app_of_the_day(weekday: u8) -> String {
    let doc = &yaml_rust2::YamlLoader::load_from_str(&read(".gitea/workflows/debrief.yml")).unwrap()[0];
    let steps = doc["jobs"]["plan"]["steps"].as_vec().unwrap();
    let of = |id: &str| steps.iter().find(|s| s["id"].as_str() == Some(id)).expect(id);
    assert_eq!(
        of("landing")["with"]["app"].as_str(),
        Some("${{ steps.day.outputs.app }}"),
        "the day's answer is used"
    );
    let script = of("day")["run"].as_str().unwrap();
    assert!(
        script.contains("$(date -u +%u)"),
        "the day of the week, in UTC as the schedule: {script}"
    );
    let guard = paddock_testkit::canonical_tempdir();
    let today = paddock_testkit::Actions::new().stdout_with(&weekday.to_string());
    paddock_testkit::StandIn::new(guard.path(), "date")
        .exact_name()
        .answers(today)
        .install()
        .unwrap();
    let out = guard.path().join("output");
    let ran = paddock_testkit::TestCommand::new("bash")
        .args(["-eo", "pipefail", "-c", script])
        .env("PATH", format!("{}:/usr/bin:/bin", guard.path().display()))
        .env("GITHUB_OUTPUT", &out)
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let said = std::fs::read_to_string(&out).unwrap();
    said.strip_prefix("app=").expect("the step writes `app=`").trim().to_string()
}

/// User decision 193: an app that waits is tested once a week, so nothing goes untested unseen. Debrief's daily run ends on a day of the
/// week while Debrief waits, and never on Sunday.
#[test]
#[cfg(unix)]
fn debriefs_daily_run_ends_early_only_on_a_weekday_while_it_waits() {
    use paddock_dev::{active_apps::ActiveApps, ci_runs::schedule_skip::inactive};
    let active = |apps: &[&str]| ActiveApps {
        active: apps.iter().map(|a| a.to_string()).collect(),
        decided: "2027-01-01".into(),
        by: "user".into(),
        reason: "a test".into(),
        next: Vec::new(),
    };
    let (monday, sunday) = (app_of_the_day(1), app_of_the_day(7));
    for (day, app, apps, ends) in [
        ("Monday", &monday, &["debrief"][..], false),
        ("Monday", &monday, &["dyno"][..], true),
        ("Sunday", &sunday, &["debrief"][..], false),
        ("Sunday", &sunday, &["dyno"][..], false),
    ] {
        assert_eq!(
            inactive("schedule", Some(app), Ok(active(apps))).is_some(),
            ends,
            "{day}, active: {apps:?}"
        );
    }
}

/// The folders of apps that the lines of a workflow name, comments aside.
fn app_folders(workflow: &str) -> BTreeSet<String> {
    let folder = Regex::new(r"\bapps/([a-z]+)").unwrap();
    workflow
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .flat_map(|l| folder.captures_iter(l).map(|c| c[1].to_string()).collect::<Vec<_>>())
        .collect()
}

/// A step of the nightly that works in an app's folder runs every night, also while that app waits, and its failure would hold every landing.
/// So a test of an app belongs into the app's contract, whose lines run when the app is active and once a week.
#[test]
fn the_nightly_tests_no_app_by_itself() {
    // No test: the generators build Debrief's store crates, which need its library.
    let allowed = BTreeSet::from(["debrief".to_string()]);
    let nightly = read(".gitea/workflows/nightly.yml");
    assert_eq!(
        app_folders(&nightly),
        allowed,
        "a step for an app that is not listed here: put it into apps/<app>/paddock.ci.json, or a fuzz job into weekly-apps.yml; one that is gone: take it off the list"
    );
    let planted = format!("{nightly}\n        working-directory: apps/dyno\n# apps/pitwall\n");
    assert!(app_folders(&planted).contains("dyno") && !app_folders(&planted).contains("pitwall"));
    // What the nightly did for an app stands in its contract.
    for (app, phase, test) in [
        ("dyno", "checks", "in_every_interleaving_up_to_the_full_bound"),
        ("spotter", "rustChecks", "the_real_pinned_archive_extracts_and_runs"),
    ] {
        let lines = json(&format!("apps/{app}/paddock.ci.json"))[phase].to_string();
        assert!(lines.contains(test), "{app}: {lines}");
    }
}

/// What Debrief's tests leave out on the two runners that somebody works on: on both the tests that open a browser's window, and on Windows
/// the one that writes into the computer's event log.
const LEFT_OUT: [(&str, &str); 2] = [
    (r#"cfg(target_os = "macos")"#, "not test(/(^|::)real_browser::/)"),
    (
        "cfg(windows)",
        "not (test(/(^|::)real_browser::/) | test(/(^|::)follows_the_real_event_log$/))",
    ),
];

/// Whether the `ci` profile of these test settings leaves out exactly that. The first override with a filter of this kind decides on a
/// system, so each system has one, and it has to be this one. The whole text is compared: with `(^\|::)` in it, it matches no test, and the
/// windows open.
fn leaves_out_what_a_person_would_see(settings: &str) -> bool {
    let all: toml::Value = toml::from_str(settings).unwrap();
    let of_ci = all["profile"]["ci"].get("overrides").and_then(toml::Value::as_array);
    let filters: Vec<_> = of_ci
        .into_iter()
        .flatten()
        .filter(|o| o.get("default-filter").is_some())
        .map(|o| (o.get("platform").and_then(toml::Value::as_str), o["default-filter"].as_str()))
        .collect();
    filters == LEFT_OUT.map(|(platform, filter)| (Some(platform), Some(filter)))
}

/// The CI Mac and the Windows runner are computers that somebody works on (ER-14). The rule stands in the test settings, because nextest
/// joins it to every filter of a command, in each job and at night too. One word switches it off.
#[test]
fn no_run_of_debriefs_tests_reaches_the_screen_or_the_event_log_of_a_person() {
    let settings = read("apps/debrief/.config/nextest.toml");
    assert!(
        leaves_out_what_a_person_would_see(&settings),
        "profile.ci of apps/debrief/.config/nextest.toml needs these overrides, in this order: {LEFT_OUT:?}"
    );
    for (platform, filter) in LEFT_OUT {
        let line = format!("default-filter = '{filter}'");
        assert_eq!(settings.matches(&line).count(), 1, "{line}");
        for planted in [
            settings.replace(&line, &line.replace("(^|::)real_browser", r"(^\|::)real_browser")),
            settings.replace(&line, &format!("# {line}")),
            settings.replace(platform, r#"cfg(target_os = "linux")"#),
        ] {
            assert!(!leaves_out_what_a_person_would_see(&planted), "{platform}");
        }
    }
    let files: Vec<String> = tracked()
        .into_iter()
        .filter(|f| f.starts_with(".gitea/") && f.ends_with(".yml") || f.ends_with("/paddock.ci.json"))
        .collect();
    assert!(files.len() > 30, "only {} files were read", files.len());
    let switched_off: Vec<&String> = files.iter().filter(|f| read(f).contains("--ignore-default-filter")).collect();
    assert!(switched_off.is_empty(), "{switched_off:?}");
}

/// The crates of the web shell and its generator of TypeScript. None of them comes back unseen, as somebody's dependency (roadmap 1706).
/// Here and not in the `bans` of each `deny.toml`: that is one list per workspace, and CI runs none of them for an app that is not active.
/// CI doesn't start this test either when only an app's `Cargo.lock` changes: the row `member-audits` of the push check runs it, and that row
/// stands in the way of every path to main (a branch's push, and the push to main when CI planned no paddock-dev).
const WEB_CRATES: [&str; 6] = ["tauri", "tauri-build", "wry", "tao", "webview2-com", "ts-rs"];

/// The [`WEB_CRATES`] that a `Cargo.lock` names. A text that is no lock file is an error, never "none".
fn web_crates(lock: &str) -> Result<Vec<&'static str>, String> {
    let doc: toml::Table = lock.parse().map_err(|e| format!("not TOML: {e}"))?;
    let packages = doc.get("package").and_then(|p| p.as_array()).ok_or("it lists no package")?;
    let names: BTreeSet<&str> = packages
        .iter()
        .map(|p| p.get("name").and_then(|n| n.as_str()).ok_or("a package has no name"))
        .collect::<Result<_, _>>()?;
    Ok(WEB_CRATES.into_iter().filter(|c| names.contains(c)).collect())
}

#[test]
fn no_lock_file_names_a_crate_of_the_web_shell() {
    let locks: Vec<String> = tracked()
        .into_iter()
        .filter(|f| f.rsplit('/').next() == Some("Cargo.lock"))
        // Test data: no program is built from it.
        .filter(|f| !f.starts_with("tools/paddock-dev/tests/"))
        .collect();
    // The two that always exist, so that a list which lost its files is not read as clean.
    for known in ["crates/Cargo.lock", "tools/paddock-dev/Cargo.lock"] {
        assert!(locks.iter().any(|l| l == known), "git does not list {known}: {locks:?}");
    }
    let found: Vec<String> = locks
        .iter()
        .filter_map(|path| match web_crates(&read(path)) {
            Ok(names) if names.is_empty() => None,
            Ok(names) => Some(format!("{path}: {}", names.join(", "))),
            Err(why) => Some(format!("{path}: not known, {why}")),
        })
        .collect();
    assert!(
        found.is_empty(),
        "{} of {} lock files name a crate of the web shell, which is gone for good (roadmap 1706), or could not be read. \
         `cargo tree -i <crate>` in the lock file's folder shows who brings it; take that dependency out.\n{}",
        found.len(),
        locks.len(),
        found.join("\n")
    );
}

#[test]
fn a_lock_file_with_a_crate_of_the_web_shell_is_seen_and_a_broken_one_is_no_answer() {
    let lock = |name: &str| format!("version = 4\n[[package]]\nname = \"serde\"\n[[package]]\nname = \"{name}\"\n");
    for name in WEB_CRATES {
        assert_eq!(web_crates(&lock(name)), Ok(vec![name]));
    }
    for other in ["tauri-winrt-notification", "tao-core-video"] {
        assert_eq!(web_crates(&lock(other)), Ok(vec![]), "another crate, only named alike");
    }
    for broken in ["version = 4\n", "<<<<<<< ours\n", "[[package]]\nversion = \"1.0.0\"\n"] {
        assert!(web_crates(broken).is_err(), "{broken}");
    }
}

/// Programs that nobody installs with an app, each with the reason why no check builds it alone.
const NOT_SHIPPED: [(&str, &str); 14] = [
    ("dyno-plugin-host", "its program is a plugin for its tests"),
    ("dyno-plugin-example", "the example for people who write a plugin"),
    ("debrief-ipc", "its program is a child for its tests"),
    ("debrief-plugin-host", "its program is a plugin for its tests"),
    ("debrief-plugin-test", "its program is a fixture for its tests"),
    ("debrief-video", "its program stands in for ffmpeg in its tests"),
    ("debrief-plugin-e2e", "its programs are for its tests"),
    ("debrief-example-annotator", "an example for people who write a plugin"),
    ("debrief-example-collector", "an example for people who write a plugin"),
    ("debrief-example-importer", "an example for people who write a plugin"),
    ("debrief-example-tool", "an example for people who write a plugin"),
    ("debrief-example-transform", "an example for people who write a plugin"),
    (
        "cargo-debrief-plugin",
        "for people who write a plugin; the plugin SDK job installs it, which builds it alone, on Linux",
    ),
    ("xtask", "the tool of the people who build Debrief"),
];

/// The packages that `lines` check alone. A command with several packages counts for none of them: cargo adds up the features of all, so
/// one can hide what another lacks (roadmap 1706).
fn checked_alone<'a>(lines: impl IntoIterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let one = Regex::new(r"^(?:[^#].*-- )?cargo check --locked (?:--lib )?--bins -p ([\w-]+)$").unwrap();
    let found = lines.into_iter().filter_map(|l| one.captures(l.trim()));
    found.map(|c| c.get(1).unwrap().as_str()).collect()
}

/// Every program is built once without the tests' dependencies, which switch features on that it may forget to ask for. The list of
/// these checks is written by hand, and it missed three of Dyno's programs.
#[test]
fn graph_every_program_of_an_app_has_a_check_of_its_own_on_every_system() {
    use paddock_repo_graph::CargoMetadata as _;
    paddock_dev::test_cost::charge(paddock_dev::test_cost::Class::Graph, "contracts::programs").unwrap();
    let root = root();
    let apps = ["dyno", "pitwall", "pitcrew", "spotter", "debrief"];
    let answers = paddock_repo_graph::CargoCli::new(&root).metadata(&apps.map(|a| format!("apps/{a}/Cargo.toml")));
    assert_eq!(answers.len(), apps.len());
    let (mut programs, mut missing) = (BTreeSet::new(), Vec::new());
    for (app, answer) in apps.iter().zip(answers) {
        let targets = paddock_repo_graph::parse_targets(&answer.unwrap(), &root.display().to_string()).unwrap();
        let mut of_app: BTreeSet<String> = targets
            .into_iter()
            .filter(|t| t.kinds.iter().any(|k| k == "bin"))
            .map(|t| t.package)
            .collect();
        // The app itself, which has only a library until its GPUI version.
        of_app.insert(format!("{app}-app"));
        let contract = json(&format!("apps/{app}/paddock.ci.json"));
        for list in ["rustChecks", "hostRustChecks"] {
            let alone = checked_alone(contract[list].as_array().unwrap().iter().filter_map(Value::as_str));
            let left_out = |p: &str| NOT_SHIPPED.iter().any(|(name, _)| *name == p);
            let forgotten = of_app.iter().filter(|p| !alone.contains(p.as_str()) && !left_out(p));
            missing.extend(forgotten.map(|p| format!("{app}, {list}: {p}")));
        }
        programs.extend(of_app);
    }
    assert!(
        missing.is_empty(),
        "no check builds these programs alone. Add `cargo check --locked --lib --bins -p <package>`, one line for each, to the list named \
         (without `--lib` when the package has none):\n{}",
        missing.join("\n")
    );
    for (name, why) in NOT_SHIPPED {
        assert!(
            programs.contains(name),
            "{name} ({why}) has no program any more: take it out of NOT_SHIPPED"
        );
    }
}

#[test]
fn a_check_of_several_packages_counts_for_none_of_them() {
    let of = |line: &'static str| checked_alone([line]).into_iter().collect::<Vec<_>>();
    assert_eq!(of("cargo check --locked --lib --bins -p dyno-cli"), ["dyno-cli"]);
    assert_eq!(
        of("../../dev ci step --name x --kind check -- cargo check --locked --bins -p debrief-plugins"),
        ["debrief-plugins"]
    );
    for other in [
        "cargo check --locked --lib --bins -p a -p b",
        "cargo check --locked --lib -p a",
        "cargo test -p a",
        "# ../../dev ci step -- cargo check --locked --bins -p a",
        "# cargo check --locked --bins -p a",
    ] {
        assert!(of(other).is_empty(), "{other}");
    }
}

/// The places that must know a Cargo workspace that is no app: what each of them lacks for the folder `dir`.
fn places_without(dir: &str) -> Vec<&'static str> {
    use paddock_ci_config::jobs::WORKSPACE_JOBS;
    let Some(w) = WORKSPACE_JOBS.iter().find(|w| w.dir == dir) else {
        return vec!["WORKSPACE_JOBS (crates/paddock-ci-config/src/jobs.rs)"];
    };
    let graph = read("docs/repo-graph.toml");
    let projects = graph.parse::<toml::Table>().unwrap();
    let declared = projects["project"].as_array().unwrap().iter().any(|p| {
        let is = |key: &str, want: &str| p.get(key).and_then(toml::Value::as_str) == Some(want);
        is("id", w.project) && is("folder", w.dir)
    });
    let home = paddock_dev::gate_rows::CI_HOMES
        .iter()
        .any(|h| h.kind == "tests" && h.workspace == dir && h.job == w.job);
    let planned = paddock_dev::plan_gitea::CI_JOBS
        .iter()
        .any(|(job, projects)| *job == w.job && projects.contains(&w.project));
    let rerun = paddock_dev::plan_since::TEST_STEPS
        .iter()
        .any(|(workflow, job, ..)| *workflow == "ci.yml" && *job == w.job);
    let contract = tracked().contains(&format!("{dir}/paddock.ci.json"));
    let windows = dir == "crates" || paddock_dev::clippy_forms::WINDOWS_LINTED_TOOLS.contains(&dir);
    [
        (declared, "[[project]] of docs/repo-graph.toml"),
        (contract, "its contract, paddock.ci.json"),
        (home, "CI_HOMES (gate_rows.rs)"),
        (planned, "CI_JOBS (plan_gitea.rs)"),
        (rerun, "TEST_STEPS (plan_since.rs)"),
        (windows, "WINDOWS_LINTED_TOOLS (clippy_forms.rs)"),
    ]
    .into_iter()
    .filter(|(known, _)| !known)
    .map(|(_, place)| place)
    .collect()
}

/// Each tracked lock file is a workspace that a job of ci.yml tests, unless it is an app's or stands in a folder that says why not. The other
/// lists (legs, filters, outputs, the owner of a folder) are made from these.
#[test]
fn every_workspace_is_known_everywhere() {
    // Samples and trials: no program of ours is built there.
    let aside = |dir: &str| {
        let word = |w: &str| ["fuzz", "vendor", "spikes", "tests", "docs", "templates"].contains(&w);
        dir.starts_with("apps/") || dir.split('/').any(word)
    };
    let dirs: Vec<String> = tracked()
        .iter()
        .filter_map(|f| f.strip_suffix("/Cargo.lock").map(String::from))
        .filter(|dir| !aside(dir))
        .collect();
    for want in ["crates", "kit", "tools/paddock-dev"] {
        assert!(dirs.iter().any(|d| d == want), "control: {want} is not among {dirs:?}");
    }
    for dir in &dirs {
        assert_eq!(places_without(dir), Vec::<&str>::new(), "{dir}");
    }
    assert_eq!(places_without("tools/new").len(), 1, "control: a workspace that nobody knows");
}
