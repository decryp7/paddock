//! Who sees a CI job's credentials (ER-54). A job that has the download credential of `./dev` (`secrets.BUILD_INPUTS_TOKEN`) and installs npm
//! packages gives it only to the steps that make `./dev`, and to steps that are one `./dev` command: never to the whole job, where the install
//! scripts of every package could read it. `npm ci` also runs without the cache token the runner puts into every step.
//!
//! Every step that makes `./dev` must have the credential: the first one fetches the tool and records the job's answer
//! (`PADDOCK_DEV_JOB_DOWNLOAD`, conformance/ci/dev-tool-cache.sh), so a step that lost it would not fail, it would build the tool from source.
//!
//! What it does not see: an `npm ci` inside a script a step runs (conformance/ci/tauri-bundle.sh), and foreign Rust code (build scripts).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use yaml_rust2::{Yaml, YamlLoader};

/// The shared actions that make the job's `./dev` (fetch or build it), all before code of a package or of the app runs.
const TOOL_ACTIONS: [&str; 3] = ["build-jobs", "job-isolation", "setup-rust"];
const CREDENTIAL: &str = "secrets.BUILD_INPUTS_TOKEN";
const CACHE_TOKEN: &str = "ACTIONS_RUNTIME_TOKEN";

/// What [`problems`] found, and how many jobs it judged (a check that judges none proves nothing, ER-33).
pub struct Found {
    pub jobs: usize,
    pub problems: Vec<String>,
}

fn has_credential(node: &Yaml) -> bool {
    match node {
        Yaml::String(s) => s.contains(CREDENTIAL),
        Yaml::Array(a) => a.iter().any(has_credential),
        Yaml::Hash(h) => h.values().any(has_credential),
        _ => false,
    }
}

/// The lines of `run` that install npm packages with their install scripts, and whether each runs without the cache token.
fn installs(run: &str) -> Vec<bool> {
    let mut unset = false;
    let mut out = Vec::new();
    for line in run.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        unset |= line == format!("unset {CACHE_TOKEN}");
        if line.contains("npm ci") && !line.contains("--ignore-scripts") {
            let bare = line.replace(&format!("env -u {CACHE_TOKEN} npm ci"), "").contains("npm ci");
            out.push(unset || !bare);
        }
    }
    out
}

/// What is wrong in the jobs of one workflow that have the credential and install packages.
pub fn problems(doc: &Yaml) -> Found {
    let mut found = Found {
        jobs: 0,
        problems: Vec::new(),
    };
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        let id = id.as_str().unwrap_or("?");
        let steps = job["steps"].as_vec().map(Vec::as_slice).unwrap_or_default();
        let run = |s: &Yaml| s["run"].as_str().unwrap_or_default().to_string();
        let wide = has_credential(&doc["env"]) || has_credential(&job["env"]);
        if !steps.iter().any(|s| !installs(&run(s)).is_empty()) || !(wide || steps.iter().any(has_credential)) {
            continue;
        }
        found.jobs += 1;
        let mut say = |what: String| found.problems.push(format!("{id}: {what}"));
        if wide {
            say("every step sees the download credential; give it to the steps that make ./dev only".into());
        }
        for s in steps {
            let uses = s["uses"].as_str().unwrap_or_default();
            let action = uses.strip_prefix("./.gitea/actions/").unwrap_or_default();
            let makes_tool = TOOL_ACTIONS.contains(&action) && s["with"]["mode"].as_str() != Some("release");
            let name = s["name"].as_str().unwrap_or(uses);
            if makes_tool && !wide && !has_credential(s) {
                say(format!(
                    "{action} makes ./dev without its download credential: it would build the tool from source"
                ));
            }
            let script = run(s);
            let one_dev_command = script.starts_with("./dev ") && script.trim().lines().count() == 1;
            if has_credential(s) && !makes_tool && !one_dev_command {
                say(format!("step {name:?} gets the download credential and does not make ./dev"));
            }
            for _ in installs(&script).iter().filter(|safe| !**safe) {
                say(format!("step {name:?}: npm ci sees the runner's cache token"));
            }
        }
    }
    found
}

fn parse(text: &str) -> Yaml {
    YamlLoader::load_from_str(text).unwrap().remove(0)
}

#[test]
fn no_workflow_shows_a_job_credential_to_the_packages_it_installs() {
    let (mut jobs, mut bad) = (0, Vec::new());
    for (file, text) in crate::workflow_steps::workflows() {
        let found = problems(&parse(&text));
        jobs += found.jobs;
        bad.extend(found.problems.iter().map(|p| format!("{file} {p}")));
    }
    assert_eq!(bad, Vec::<String>::new());
    assert!(
        jobs >= 15,
        "judged {jobs} jobs: the workflows moved on, or the check no longer sees them"
    );
}

#[test]
fn each_way_to_show_or_lose_a_credential_is_found() {
    let token = "env: { PADDOCK_DEV_TOKEN: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }";
    let job = |job_env: &str, tool_env: &str, install_env: &str, install: &str| {
        format!(
            "jobs:\n  a:\n{job_env}    steps:\n      - uses: ./.gitea/actions/build-jobs\n{tool_env}      - name: Install\n{install_env}        run: |\n          {install}\n      - uses: ./.gitea/actions/job-isolation\n        with: {{ mode: release }}\n"
        )
    };
    let safe = "env -u ACTIONS_RUNTIME_TOKEN npm ci";
    let (at_job, at_step) = (format!("    {token}\n"), format!("        {token}\n"));
    let seen = |text: String| {
        let found = problems(&parse(&text));
        (found.jobs, found.problems.join(" | "))
    };
    assert_eq!(seen(job("", &at_step, "", safe)), (1, String::new()));
    assert_eq!(
        seen(job("", &at_step, "", "unset ACTIONS_RUNTIME_TOKEN\n          (cd .. && npm ci)")),
        (1, String::new())
    );
    assert_eq!(
        seen(job("", "", "", "npm ci")),
        (0, String::new()),
        "a job without the credential is not judged"
    );
    for (text, want) in [
        (job(&at_job, "", "", safe), "every step sees the download credential"),
        (job("", &at_step, &at_step, safe), "\"Install\" gets the download credential"),
        (
            job("", "", &at_step, safe),
            "build-jobs makes ./dev without its download credential",
        ),
        (job("", &at_step, "", "npm ci"), "npm ci sees the runner's cache token"),
        (
            job("", &at_step, "", "npm ci\n          unset ACTIONS_RUNTIME_TOKEN"),
            "npm ci sees the runner's cache token",
        ),
    ] {
        let (jobs, got) = seen(text);
        assert!(jobs == 1 && got.contains(want), "want {want:?}, found {got:?}");
    }
}
