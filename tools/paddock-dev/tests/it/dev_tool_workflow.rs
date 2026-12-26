//! `dev-tool.yml` (ADR 0022 R0b) publishes the tool for every kind of runner CI uses, and its push filter covers the tool's inputs:
//! a runner kind added to a CI workflow without a published binary would build the tool on every run, silently.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::workflows;
use paddock_dev::input_hash::parse_inputs;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const LABELS: [&str; 3] = ["ubuntu-latest", "windows-latest", "macos-latest"];

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The runner labels a workflow names on `runs-on:` and `os:` lines (comments are skipped). A `runs-on:` with a label that is not one of
/// [`LABELS`] counts as written: only an expression names its labels elsewhere.
fn runner_labels(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let code = line.split(" #").next().unwrap();
        let runs_on = code.split_once("runs-on:").map(|(_, value)| value.trim());
        if runs_on.is_some() || line.starts_with("os:") || line.starts_with("- os:") {
            let known: Vec<String> = LABELS.iter().filter(|l| code.contains(*l)).map(|l| l.to_string()).collect();
            let other = runs_on.filter(|value| known.is_empty() && !value.starts_with("${{"));
            found.extend(other.map(str::to_string));
            found.extend(known);
        }
    }
    found
}

#[test]
fn a_label_this_test_does_not_know_counts_too() {
    let of = |line: &str| runner_labels(line).into_iter().collect::<Vec<_>>();
    assert_eq!(of("runs-on: mac-mini # ours"), ["mac-mini"]);
    assert_eq!(of("runs-on: ubuntu-latest # not macos-latest"), ["ubuntu-latest"]);
    assert_eq!(of("runs-on: ${{ matrix.os }}"), Vec::<String>::new());
    assert_eq!(of("runs-on: ${{ inputs.mac && 'macos-latest' || 'ubuntu-latest' }}").len(), 2);
}

#[test]
fn the_publish_workflow_covers_every_runner_kind_ci_runs_on() {
    let (publish, others): (Vec<_>, Vec<_>) = workflows().into_iter().partition(|(name, _)| name == "dev-tool.yml");
    let published = runner_labels(&publish[0].1);
    let used: BTreeSet<String> = others.iter().flat_map(|(_, text)| runner_labels(text)).collect();
    assert!(!used.is_empty(), "no runner labels found in .gitea/workflows: the scan is broken");
    assert_eq!(
        published, used,
        "dev-tool.yml must publish for exactly the runner kinds the other workflows use"
    );
}

#[test]
fn the_publish_workflow_runs_when_an_input_of_the_tool_changes() {
    let root = repo_root();
    let publish = std::fs::read_to_string(root.join(".gitea/workflows/dev-tool.yml")).unwrap();
    let paths: Vec<String> = publish
        .lines()
        .skip_while(|l| l.trim() != "paths:")
        .skip(1)
        .map_while(|l| l.trim().strip_prefix("- ").map(|p| p.trim().to_string()))
        .collect();
    assert!(!paths.is_empty(), "no push paths found in dev-tool.yml");
    let inputs = std::fs::read_to_string(root.join("tools/paddock-dev/inputs.txt")).unwrap();
    for input in parse_inputs(&inputs).unwrap() {
        let covered = paths.iter().any(|p| {
            let base = p.trim_end_matches("/**");
            input == base || input.starts_with(&format!("{base}/"))
        });
        assert!(
            covered,
            "{input} is an input of the tool but not a push path of dev-tool.yml ({paths:?})"
        );
    }
    assert!(
        publish.contains("workflow_dispatch:") && publish.contains("schedule:"),
        "manual and nightly runs are part of the contract"
    );
}

/// ci.yml hands the CI tier to every job on a branch or train and to no job on `main` or a tag, and no other workflow names it: the
/// tier is read by non-`main` jobs only (ADR 0126, decision 3; `dev-tool.yml` never reads it).
#[test]
fn only_ci_ymls_non_main_runs_are_given_the_ci_tier() {
    use paddock_ci_config::expr::{Val, eval};
    let (ci, others): (Vec<_>, Vec<_>) = workflows().into_iter().partition(|(name, _)| name == "ci.yml");
    let ci = &ci[0].1;
    let doc = paddock_ci_config::yaml::parse(ci).unwrap();
    let value = doc
        .get("env")
        .and_then(|e| e.get_text("PADDOCK_DEV_CI_PACKAGES"))
        .expect("ci.yml's workflow-level env sets PADDOCK_DEV_CI_PACKAGES");
    let inner = value
        .trim()
        .strip_prefix("${{")
        .and_then(|v| v.strip_suffix("}}"))
        .expect("an expression");
    let answer = |git_ref: &str| {
        let lookup = |name: &str| {
            if name == "github.ref" {
                Val::Str(git_ref.to_string())
            } else {
                Val::Unknown
            }
        };
        match eval(inner, &lookup).0 {
            Val::Str(s) => s,
            other => panic!("{git_ref}: {other:?}"),
        }
    };
    assert_eq!(answer("refs/heads/main"), "", "main reads the main store only");
    assert_eq!(answer("refs/tags/v1.2.3"), "", "a tag reads the main store only");
    for r in ["refs/heads/train/2026-11-29-a", "refs/heads/feat/x", "refs/heads/trial/x"] {
        assert_eq!(
            answer(r),
            "https://dev.decryptology.net/api/packages/paddock-build-ci/generic",
            "{r}"
        );
    }
    for (name, text) in others {
        assert!(
            !text.contains("PADDOCK_DEV_CI_PACKAGES"),
            "{name} names the CI tier: only ci.yml hands it out"
        );
    }
}

/// The file of each system, as the publish job asks for it and as the upload script names it.
const RECEIVED: [(&str, &str); 3] = [
    ("linux", "paddock-dev-x86_64-unknown-linux-gnu"),
    ("windows", "paddock-dev-x86_64-pc-windows-msvc.exe"),
    ("macos", "paddock-dev-aarch64-apple-darwin"),
];

/// The problems of a dev-tool.yml text. Its write token replaces the `./dev` every CI job runs, so the job that holds it runs no code but
/// git, curl and the upload script: it builds nothing, installs nothing, uses no action of the repository, and no other job has the token.
fn token_job_problems(text: &str) -> Vec<String> {
    use yaml_rust2::YamlLoader;
    const TOKEN: &str = "DEV_TOOL_PUBLISH_TOKEN";
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let dump = |y: &yaml_rust2::Yaml| {
        let mut s = String::new();
        yaml_rust2::YamlEmitter::new(&mut s).dump(y).unwrap();
        s
    };
    let mut out = Vec::new();
    if !doc["env"].is_badvalue() && dump(&doc["env"]).contains(TOKEN) {
        out.push("the token is in the workflow's env".to_string());
    }
    let mut holders = 0;
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let id = id.as_str().unwrap();
        let steps = job["steps"].as_vec().cloned().unwrap_or_default();
        for s in &steps {
            if s["uses"].as_str().is_some_and(|u| u.starts_with("actions/checkout@"))
                && s["with"]["persist-credentials"].as_bool() != Some(false)
            {
                out.push(format!("{id}: the checkout leaves the job's git token on disk"));
            }
        }
        if !dump(job).contains(TOKEN) {
            continue;
        }
        holders += 1;
        if !job["env"].is_badvalue() && dump(&job["env"]).contains(TOKEN) {
            out.push(format!("{id}: the token is in the job's env"));
        }
        let mut received = false;
        let image = job["container"]["image"].as_str().unwrap_or("");
        if job["runs-on"].as_str() != Some("ubuntu-latest") || !image.contains("/paddock-ci:") {
            out.push(format!("{id}: the token's job does not run in a container of the CI image"));
        }
        for s in &steps {
            let (uses, run) = (s["uses"].as_str().unwrap_or(""), s["run"].as_str().unwrap_or("").trim());
            // One command over several lines: every line but the last ends with a backslash, and no line starts a second command.
            let lines: Vec<&str> = run.lines().collect();
            let one_command = lines.iter().rev().skip(1).all(|l| l.ends_with('\\')) && !run.contains([';', '&', '|', '`', '(', '<', '>']);
            let receives = run.starts_with("node conformance/ci/receive-artifacts.mjs ") && one_command;
            let uploads = run == "bash conformance/ci/dev-tool-publish.sh --upload assets";
            if !(uses.starts_with("actions/checkout@") || receives || uploads) {
                out.push(format!("{id}: a step the token's job does not need: {uses}{run}"));
            }
            if !uploads && dump(s).contains(TOKEN) {
                out.push(format!("{id}: the token is in a step that does not upload: {uses}{run}"));
            }
            if uploads && s["if"].as_str() != Some("${{ !cancelled() }}") {
                out.push(format!("{id}: one file that did not arrive keeps the others from being uploaded"));
            }
            if uploads && s["env"]["ACTIONS_RUNTIME_TOKEN"].as_str() != Some("") {
                out.push(format!("{id}: the upload step also has the runner's artifact token"));
            }
            if receives {
                received = RECEIVED.iter().all(|(os, name)| {
                    run.contains(&format!("--artifact dev-tool-{os} "))
                        && run.contains(&format!("--entry {name}=assets/dev-tool-{os}/{name}"))
                }) && run.matches("--entry ").count() == RECEIVED.len();
            }
        }
        if !received {
            out.push(format!("{id}: the job does not receive exactly one named file of each system"));
        }
    }
    if holders != 1 {
        out.push(format!("{holders} jobs hold the token, not one"));
    }
    out
}

#[test]
fn the_write_token_is_in_one_job_that_runs_no_foreign_code() {
    let real = std::fs::read_to_string(repo_root().join(".gitea/workflows/dev-tool.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(token_job_problems(&real), Vec::<String>::new());
    let script = std::fs::read_to_string(repo_root().join("conformance/ci/dev-tool-publish.sh")).unwrap();
    let table: Vec<String> = RECEIVED.iter().map(|(os, name)| format!("{os}:{name}")).collect();
    assert!(
        script.contains(&format!("for target in {}; do", table.join(" "))),
        "the upload script names other files than dev-tool.yml receives"
    );
    // Controls on the real text: each one goes back on one part of it.
    let change = |from: &str, to: &str| {
        assert!(real.contains(from), "the control's text is gone: {from}");
        token_job_problems(&real.replacen(from, to, 1))
    };
    let upload = "bash conformance/ci/dev-tool-publish.sh --upload assets";
    // The token in the checkout step of the job that holds it (the build jobs have the same step, so the control starts at `publish`).
    let at = real.find("\n  publish:\n").expect("the job is called publish");
    let checkout = "persist-credentials: false\n";
    let in_checkout = format!(
        "{}{}",
        &real[..at],
        real[at..].replacen(
            checkout,
            &format!("{checkout}          token: ${{{{ secrets.DEV_TOOL_PUBLISH_TOKEN }}}}\n"),
            1
        )
    );
    let found = token_job_problems(&in_checkout);
    assert!(
        found.iter().any(|f| f.contains("in a step that does not upload: actions/checkout")),
        "{found:?}"
    );
    // The same job without its container.
    let bare = format!(
        "{}{}",
        &real[..at],
        real[at..].replacen("\n    container:\n", "\n    no-container:\n", 1)
    );
    let found = token_job_problems(&bare);
    assert!(found.iter().any(|f| f.contains("in a container of the CI image")), "{found:?}");
    for (from, to, said) in [
        (
            upload,
            "cargo build && bash conformance/ci/dev-tool-publish.sh --upload assets",
            "does not need",
        ),
        (
            "DEV_TOOL_HASH:",
            "PUBLISH_TOKEN: ${{ secrets.DEV_TOOL_PUBLISH_TOKEN }}\n          DEV_TOOL_HASH:",
            "jobs hold the token",
        ),
        (
            "          ACTIONS_RUNTIME_TOKEN: ''\n          PUBLISH_TOKEN:",
            "          PUBLISH_TOKEN:",
            "also has the runner's artifact token",
        ),
        (
            "        env:\n          TOOL_LINUX: ${{ needs.build.outputs.linux }}\n",
            "        env:\n          T: ${{ secrets.DEV_TOOL_PUBLISH_TOKEN }}\n          TOOL_LINUX: ${{ needs.build.outputs.linux }}\n",
            "in a step that does not upload",
        ),
        (
            "--artifact dev-tool-macos --when",
            "--artifact dev-tool-mac --when",
            "exactly one named file",
        ),
        (
            "node conformance/ci/receive-artifacts.mjs --max-bytes 500000000 \\\n",
            "curl -O http://x/y\n          node conformance/ci/receive-artifacts.mjs --max-bytes 500000000 \\\n",
            "does not need",
        ),
        (
            "        if: ${{ !cancelled() }}\n        env:\n          # No artifact",
            "        env:\n          # No artifact",
            "keeps the others from being uploaded",
        ),
        ("persist-credentials: false", "persist-credentials: true", "git token on disk"),
        (
            "\njobs:\n",
            "\nenv2: {}\njobs:\n  extra:\n    env:\n      T: ${{ secrets.DEV_TOOL_PUBLISH_TOKEN }}\n    steps: []\n",
            "in the job's env",
        ),
    ] {
        let found = change(from, to);
        assert!(found.iter().any(|f| f.contains(said)), "{from} -> {to}: {found:?}");
    }
}

/// The places outside dev-tool.yml that name the main store's write token, of `(file, text)` pairs. A comment counts too: nothing else needs it.
fn token_elsewhere(files: &[(String, String)]) -> Vec<&str> {
    files
        .iter()
        .filter(|(f, t)| !f.ends_with("workflows/dev-tool.yml") && t.contains("DEV_TOOL_PUBLISH_TOKEN"))
        .map(|(f, _)| f.as_str())
        .collect()
}

#[test]
fn no_other_workflow_or_shared_action_names_the_write_token() {
    fn read(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if paddock_testkit::path::is_dir(&p) {
                read(&p, out);
            } else if let Ok(text) = std::fs::read_to_string(&p) {
                out.push((p.to_string_lossy().replace('\\', "/"), text));
            }
        }
    }
    let mut files = Vec::new();
    for dir in [".gitea/workflows", ".gitea/actions"] {
        read(&crate::full_tree(&repo_root()).join(dir), &mut files);
    }
    assert!(files.len() > 20, "the scan found only {} files: it is broken", files.len());
    assert!(
        files
            .iter()
            .any(|(f, t)| f.ends_with("workflows/dev-tool.yml") && t.contains("DEV_TOOL_PUBLISH_TOKEN"))
    );
    assert_eq!(token_elsewhere(&files), Vec::<&str>::new());
    // Control: the token in a step of the real ci.yml, and in a shared action.
    for at in ["workflows/ci.yml", "actions/setup-rust/action.yml"] {
        let mut with = files.clone();
        let (_, text) = with.iter_mut().find(|(f, _)| f.ends_with(at)).unwrap();
        text.push_str("\n        env:\n          T: ${{ secrets.DEV_TOOL_PUBLISH_TOKEN }}\n");
        assert_eq!(token_elsewhere(&with).len(), 1, "{at}");
    }
}
