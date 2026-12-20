//! Who sees a CI job's credentials (ER-54). In every job that runs code of npm packages (`npm ci`, `npm install`, `npx` ..., also inside a shared
//! action or a script of [`SCRIPTS`]):
//!
//! - no secret is given to the whole job, to an installing step or to any step after the first install (a background process of a package
//!   lives until the job ends and reads `/proc/<pid>/environ` of every later step);
//! - an installing step sets `ACTIONS_RUNTIME_TOKEN: ''` in its `env:`. `unset` and `env -u` clean only the child: the step's shell keeps the
//!   runner's value in its starting environment, and an install script can read its parent's;
//! - the download credential of `./dev` goes only to the steps that make `./dev` and to steps that are one `./dev` command, and every step that
//!   makes `./dev` before the first install has it. The first one fetches the tool and records the answer for the job
//!   (`PADDOCK_DEV_JOB_DOWNLOAD`, conformance/ci/dev-tool-cache.sh); a step that lost it would not fail, it would build the tool from source.
//!
//! Everywhere: no script writes one of these tokens to `GITHUB_ENV`, no workflow passes the download credential on under another name, and a
//! compile cache server starts without them. The compile cache's keys are conformance C141's.
//!
//! What it does not see: foreign Rust code (build scripts), and a package's code started by `npm run` or a `./dev` command, unless the job
//! also installs. And what it does not forbid: steps after an install that upload an artifact or save a cache need the runner's cache token, so
//! a process an install script left behind can still read it there. That token writes this run's artifacts and its branch's cache, no package.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

/// The shared actions that make the job's `./dev` (fetch or build it), all before code of a package or of the app runs.
const TOOL_ACTIONS: [&str; 3] = ["build-jobs", "job-isolation", "setup-rust"];
const DOWNLOAD: &str = "BUILD_INPUTS_TOKEN";
const CACHE_TOKEN: &str = "ACTIONS_RUNTIME_TOKEN";
const TOKENS: [&str; 3] = ["PADDOCK_DEV_TOKEN", DOWNLOAD, CACHE_TOKEN];

/// The jobs known to run package code; each must be judged, or the check no longer sees them (ER-33).
const EXPECTED: [&str; 20] = [
    "app-release.yml bundle",
    "ci.yml app",
    "ci.yml e2e",
    "ci.yml e2e-webkit",
    "ci.yml ui",
    "debrief.yml bundle",
    "debrief.yml e2e",
    "debrief.yml frontend",
    "debrief.yml release",
    "debrief.yml tauri-smoke",
    "dyno-screenshots.yml screenshots",
    "nightly.yml dialog-commands",
    "nightly.yml dialog-window-probe",
    "nightly.yml generators",
    "publish.yml publish",
    "run-test.yml run-test",
    "shell-demo-release.yml bundle",
    "shell-demo-release.yml gates",
    "workbench-demo-release.yml bundle",
    "workbench-demo-release.yml gates",
];

/// Findings that are known and have their own branch. The list only shrinks: an entry that matches nothing fails.
const OPEN: [(&str, &str); 7] = [
    (
        "app-release.yml bundle: every step sees BUILD_INPUTS_TOKEN; give it to the steps that need it only",
        "the branch for the jobs with a job-wide token",
    ),
    (
        "app-release.yml bundle: step \"./.gitea/actions/tauri-bundle\" runs package code and gets APPLE_SIGNING_IDENTITY, TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
        "fix/signing-key-step",
    ),
    (
        "debrief.yml bundle: step \"Build installers\" runs package code and gets PADDOCK_TAURI_SIGNING_PRIVATE_KEY, PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
        "fix/signing-key-step",
    ),
    (
        "debrief.yml release: step \"SBOMs (CycloneDX)\" runs package code and sees the runner's cache token: set ACTIONS_RUNTIME_TOKEN: '' in its env (unset and env -u leave it in the step's shell)",
        "fix/publish-credentials",
    ),
    (
        "debrief.yml release: step \"Publish the release\" gets RELEASE_TOKEN after package code has run",
        "fix/publish-credentials",
    ),
    (
        "publish.yml publish: step \"Install\" runs package code and sees the runner's cache token: set ACTIONS_RUNTIME_TOKEN: '' in its env (unset and env -u leave it in the step's shell)",
        "fix/publish-credentials",
    ),
    (
        "publish.yml publish: step \"Publish the crates and npm packages, create the release\" gets DOCKER_PASSWORD, DOCKER_USERNAME, github.token after package code has run",
        "fix/publish-credentials",
    ),
];

/// The folders whose scripts the workflows run.
const SCRIPTS: [&str; 4] = ["conformance/ci", "scripts", "scripts/demo", "apps/debrief/scripts/ci"];

/// The shared actions (`.gitea/actions/<name>/action.yml`) and scripts (by their path, as the steps name them) a step can run.
#[derive(Default)]
pub struct Shared {
    actions: BTreeMap<String, Yaml>,
    scripts: BTreeMap<String, String>,
}

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

impl Shared {
    pub fn of_the_tree() -> Shared {
        let mut out = Shared::default();
        for dir in std::fs::read_dir(root().join(".gitea/actions")).unwrap().map(|e| e.unwrap().path()) {
            if let Ok(text) = std::fs::read_to_string(dir.join("action.yml")) {
                out.actions
                    .insert(dir.file_name().unwrap().to_string_lossy().into_owned(), parse(&text));
            }
        }
        for folder in SCRIPTS {
            for file in std::fs::read_dir(root().join(folder)).unwrap().map(|e| e.unwrap().path()) {
                if file.extension().is_some_and(|e| e == "sh") {
                    let name = format!("{folder}/{}", file.file_name().unwrap().to_string_lossy());
                    // An app's steps name its scripts from the app's folder.
                    let name = name.strip_prefix("apps/debrief/").unwrap_or(&name).to_string();
                    out.scripts.insert(name, std::fs::read_to_string(&file).unwrap());
                }
            }
        }
        assert!(
            out.actions.len() > 10 && out.scripts.len() > 5,
            "the shared actions and scripts moved"
        );
        out
    }

    /// Whether `run` runs code of npm packages, itself or in a shared script it names.
    fn runs_packages(&self, run: &str) -> bool {
        let code = code_of(run);
        installs(&code)
            || self
                .scripts
                .iter()
                .any(|(name, text)| code.contains(name.as_str()) && installs(&code_of(text)))
    }

    fn step_runs_packages(&self, step: &Yaml) -> bool {
        let action = local_action(step).and_then(|a| self.actions.get(a));
        self.runs_packages(step["run"].as_str().unwrap_or_default())
            || action.is_some_and(|a| list(&a["runs"]["steps"]).iter().any(|s| self.step_runs_packages(s)))
    }
}

/// What [`problems`] found, and the jobs that run package code.
pub struct Found {
    pub jobs: Vec<String>,
    pub problems: Vec<String>,
}

fn list(node: &Yaml) -> &[Yaml] {
    node.as_vec().map(Vec::as_slice).unwrap_or_default()
}

fn local_action(step: &Yaml) -> Option<&str> {
    step["uses"].as_str()?.strip_prefix("./.gitea/actions/")
}

/// `run` without its comment lines.
fn code_of(run: &str) -> String {
    run.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a shell text runs code of npm packages: `npx`, or an npm command that runs install scripts or a package's program.
fn installs(code: &str) -> bool {
    const RUNS: [&str; 10] = [
        "ci",
        "clean-install",
        "i",
        "install",
        "add",
        "update",
        "rebuild",
        "exec",
        "x",
        "install-ci-test",
    ];
    code.split(['\n', ';', '&', '|', '(', ')', '`']).any(|command| {
        let mut words = command.split_whitespace().map(|w| w.trim_matches(['"', '\'']));
        let Some(tool) = words.find(|w| matches!(w.rsplit('/').next(), Some("npm" | "npx"))) else {
            return false;
        };
        if tool.ends_with("npx") {
            return true;
        }
        let rest: Vec<&str> = words.collect();
        // Any word, so an option's value before the command cannot hide it; `run` and `test` take script names.
        let named = rest
            .iter()
            .position(|w| matches!(*w, "run" | "test" | "run-script"))
            .unwrap_or(rest.len());
        rest[..named].iter().any(|w| RUNS.contains(w)) && !rest.contains(&"--ignore-scripts")
    })
}

/// The secrets a node names in its expressions, in any spelling (`secrets.X`, `secrets['X']`, all of them at once), and the job's git token. A
/// public key is none, whatever store it is in.
fn secrets(node: &Yaml) -> BTreeSet<String> {
    let mut texts = Vec::new();
    fn strings<'a>(node: &'a Yaml, out: &mut Vec<&'a str>) {
        match node {
            Yaml::String(s) => out.push(s),
            Yaml::Array(a) => a.iter().for_each(|n| strings(n, out)),
            Yaml::Hash(h) => h.values().for_each(|n| strings(n, out)),
            _ => {}
        }
    }
    strings(node, &mut texts);
    let expression = Regex::new(r"(?s)\$\{\{(.*?)\}\}").unwrap();
    let secret = Regex::new(r#"\bsecrets\b(?:\s*\.\s*(\w+)|\s*\[\s*['"](\w+)['"]\s*\])?"#).unwrap();
    let job_token = Regex::new(r#"\bgithub\s*(?:\.\s*token\b|\[\s*['"]token['"]\s*\])"#).unwrap();
    let mut out = BTreeSet::new();
    for text in texts {
        for e in expression.captures_iter(text) {
            for s in secret.captures_iter(&e[1]) {
                let name = s.get(1).or(s.get(2)).map_or("every secret", |m| m.as_str());
                if !name.ends_with("_PUBKEY") {
                    out.insert(name.to_string());
                }
            }
            if job_token.is_match(&e[1]) {
                out.insert("github.token".into());
            }
        }
    }
    out
}

fn names(secrets: &BTreeSet<String>) -> String {
    secrets.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

/// What is wrong in a list of steps that run package code, whoever runs them: a step of an action, or a step of a job.
fn cache_token_problem(shared: &Shared, step: &Yaml, name: &str) -> Option<String> {
    (shared.runs_packages(step["run"].as_str().unwrap_or_default()) && step["env"][CACHE_TOKEN].as_str() != Some("")).then(|| {
        format!("step {name:?} runs package code and sees the runner's cache token: set {CACHE_TOKEN}: '' in its env (unset and env -u leave it in the step's shell)")
    })
}

fn step_name(step: &Yaml) -> &str {
    ["name", "uses", "run"]
        .iter()
        .find_map(|k| step[*k].as_str())
        .unwrap_or("?")
        .lines()
        .next()
        .unwrap_or("?")
}

/// What is wrong in one workflow.
pub fn problems(doc: &Yaml, shared: &Shared) -> Found {
    let mut found = Found {
        jobs: Vec::new(),
        problems: Vec::new(),
    };
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        let id = id.as_str().unwrap_or("?");
        let mut say = |what: String| found.problems.push(format!("{id}: {what}"));
        for (name, value) in job["secrets"].as_hash().into_iter().flatten() {
            if secrets(value).contains(DOWNLOAD) && name.as_str() != Some(DOWNLOAD) {
                say(format!("passes {DOWNLOAD} on under the name {name:?}, where no check knows it"));
            }
        }
        let steps = list(&job["steps"]);
        for s in steps {
            for line in token_to_later_steps(s["run"].as_str().unwrap_or_default()) {
                say(format!("step {:?} hands a token to every later step: {line}", step_name(s)));
            }
        }
        let Some(first) = steps.iter().position(|s| shared.step_runs_packages(s)) else {
            continue;
        };
        found.jobs.push(id.to_string());
        let mut wide = secrets(&doc["env"]);
        wide.extend(secrets(&job["env"]));
        if !wide.is_empty() {
            say(format!("every step sees {}; give it to the steps that need it only", names(&wide)));
        }
        // A tag's own jobs have no download credential at all: there `./dev` is always built from the tag's source.
        let downloads = steps.iter().any(|s| secrets(s).contains(DOWNLOAD));
        for (n, s) in steps.iter().enumerate() {
            let (name, held) = (step_name(s), secrets(s));
            let action = local_action(s).unwrap_or_default();
            let makes_tool = TOOL_ACTIONS.contains(&action) && s["with"]["mode"].as_str() != Some("release");
            if makes_tool && n < first && downloads && !wide.contains(DOWNLOAD) && !held.contains(DOWNLOAD) {
                say(format!(
                    "{action} makes ./dev without its download credential: it would build the tool from source"
                ));
            }
            if !held.is_empty() && shared.step_runs_packages(s) {
                say(format!("step {name:?} runs package code and gets {}", names(&held)));
            } else if !held.is_empty() && n > first {
                say(format!("step {name:?} gets {} after package code has run", names(&held)));
            } else if held.contains(DOWNLOAD) && !makes_tool && !one_dev_command(s["run"].as_str().unwrap_or_default()) {
                say(format!("step {name:?} gets the download credential and does not make ./dev"));
            }
            cache_token_problem(shared, s, name).into_iter().for_each(&mut say);
        }
    }
    found
}

/// Whether a step is exactly one `./dev` command: nothing chained to it, piped from it or substituted into it.
fn one_dev_command(run: &str) -> bool {
    let run = run.trim();
    run.starts_with("./dev ") && !run.contains(['\n', ';', '&', '|', '`', '<', '>']) && !run.contains("$(")
}

/// The lines that write a token into the job's environment file.
fn token_to_later_steps(run: &str) -> Vec<String> {
    let code = code_of(run);
    let written = Regex::new(&format!(r"\b(?:{})\b\S*(?:=|<<)", TOKENS.join("|"))).unwrap();
    let file = code.contains("GITHUB_ENV");
    let prints = |l: &&str| ["echo", "printf", "cat"].iter().any(|w| l.contains(w)) || l.contains("GITHUB_ENV");
    code.lines()
        .filter(|l| file && prints(l) && written.is_match(l))
        .map(|l| l.trim().to_string())
        .collect()
}

/// What is wrong in the shared actions and scripts themselves.
fn shared_problems(shared: &Shared) -> Vec<String> {
    let mut out = Vec::new();
    let server = "sccache --start-server";
    for (name, action) in &shared.actions {
        for s in list(&action["runs"]["steps"]) {
            let (step, code) = (step_name(s), code_of(s["run"].as_str().unwrap_or_default()));
            out.extend(cache_token_problem(shared, s, step).map(|p| format!("{name}: {p}")));
            out.extend(
                token_to_later_steps(&code)
                    .iter()
                    .map(|l| format!("{name}: hands a token to every later step: {l}")),
            );
            for line in code.lines().filter(|l| l.contains(server)) {
                let before = line.split(server).next().unwrap_or_default();
                if !["PADDOCK_DEV_TOKEN", CACHE_TOKEN]
                    .iter()
                    .all(|t| before.contains(&format!("env -u {t}")) || before.contains(&format!(" -u {t}")))
                {
                    out.push(format!(
                        "{name}: the compile cache server lives until the job ends and keeps this step's tokens: {}",
                        line.trim()
                    ));
                }
            }
        }
    }
    for (name, text) in &shared.scripts {
        out.extend(
            token_to_later_steps(text)
                .iter()
                .map(|l| format!("{name}: hands a token to every later step: {l}")),
        );
    }
    out
}

fn parse(text: &str) -> Yaml {
    YamlLoader::load_from_str(text).unwrap().remove(0)
}

#[test]
fn no_workflow_shows_a_credential_to_the_packages_it_runs() {
    let shared = Shared::of_the_tree();
    let (mut jobs, mut bad) = (BTreeSet::new(), shared_problems(&shared));
    for (file, text) in crate::workflow_steps::workflows() {
        let found = problems(&parse(&text), &shared);
        jobs.extend(found.jobs.iter().map(|j| format!("{file} {j}")));
        bad.extend(found.problems.iter().map(|p| format!("{file} {p}")));
    }
    let gone: Vec<_> = OPEN.iter().filter(|(p, _)| !bad.iter().any(|b| b == p)).collect();
    bad.retain(|b| !OPEN.iter().any(|(p, _)| p == b));
    assert_eq!(bad, Vec::<String>::new());
    assert!(gone.is_empty(), "no longer found, remove it from OPEN: {gone:?}");
    let missed: Vec<_> = EXPECTED.iter().filter(|e| !jobs.contains(**e)).collect();
    assert!(missed.is_empty(), "not judged: {missed:?}; judged: {jobs:?}");
}

/// The shapes that must be found in an invented job.
#[test]
fn each_way_to_show_or_lose_a_credential_is_found() {
    let shared = Shared {
        actions: BTreeMap::from([(
            "ui-install".to_string(),
            parse("runs:\n  steps:\n    - run: npm ci\n      env: { ACTIONS_RUNTIME_TOKEN: '' }\n"),
        )]),
        scripts: BTreeMap::from([(
            "conformance/ci/bundle.sh".to_string(),
            "set -e\n(cd \"$root\" && npm ci)\n".to_string(),
        )]),
    };
    let token = "env: { PADDOCK_DEV_TOKEN: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }";
    let bracket = "env: { PADDOCK_DEV_TOKEN: \"${{ secrets['BUILD_INPUTS_TOKEN'] }}\" }";
    let empty = "env: { ACTIONS_RUNTIME_TOKEN: '' }";
    // A job: its own env, then one step per (env or with, run or uses).
    let job = |job_env: &str, steps: &[(&str, &str)]| {
        let mut t = format!("jobs:\n  a:\n    {job_env}\n    steps:\n");
        for (extra, what) in steps {
            t += &format!("      - {what}\n");
            t += &if extra.is_empty() {
                String::new()
            } else {
                format!("        {extra}\n")
            };
        }
        t
    };
    let seen = |text: &str| {
        let found = problems(&parse(text), &shared);
        (found.jobs.len(), found.problems.join(" | "))
    };
    let tool = (token, "uses: ./.gitea/actions/build-jobs");
    let release = ("with: { mode: release }", "uses: ./.gitea/actions/job-isolation");
    let (install, weak) = ((empty, "run: npm ci"), ("", "run: env -u ACTIONS_RUNTIME_TOKEN npm ci"));
    for good in [
        job("", &[tool, install, release]),
        job(
            "",
            &[tool, (token, "run: ./dev audit npm"), install, ("", "run: ./dev ci run ui lint")],
        ),
        job(
            "",
            &[
                tool,
                ("", "run: npm ci --ignore-scripts"),
                (token, "run: ./dev ci run ui lint"),
                install,
            ],
        ),
        job("", &[tool, ("", "uses: ./.gitea/actions/ui-install")]),
    ] {
        assert_eq!(seen(&good), (1, String::new()), "{good}");
    }
    let no_packages = job(
        token,
        &[("", "run: cargo test"), ("", "run: npm run install"), ("", "run: npm test ci")],
    );
    assert_eq!(
        seen(&no_packages),
        (0, String::new()),
        "a job that runs no package code is not judged"
    );
    let other = "env: { KEY: \"${{ secrets.SIGNING_KEY }}\" }";
    for (text, want) in [
        (job(token, &[install]), "every step sees BUILD_INPUTS_TOKEN"),
        (job(bracket, &[install]), "every step sees BUILD_INPUTS_TOKEN"),
        (job(other, &[install]), "every step sees SIGNING_KEY"),
        (
            job("env: { ALL: \"${{ toJSON(secrets) }}\" }", &[install]),
            "every step sees every secret",
        ),
        (
            job("", &[tool, (token, "run: npm ci")]),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (job("", &[(other, "run: npm ci")]), "runs package code and gets SIGNING_KEY"),
        (
            job("", &[(other, "run: bash conformance/ci/bundle.sh")]),
            "runs package code and gets SIGNING_KEY",
        ),
        (
            job("", &[(other, "uses: ./.gitea/actions/ui-install")]),
            "runs package code and gets SIGNING_KEY",
        ),
        (
            job("", &[tool, (token, "run: ./dev audit npm && npm ci")]),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (
            job("", &[tool, (token, "run: ./dev audit npm | tee x"), install]),
            "does not make ./dev",
        ),
        (
            job("", &[tool, install, (token, "run: ./dev ci run ui lint")]),
            "after package code has run",
        ),
        (
            job("", &[install, ("env: { T: \"${{ github.token }}\" }", "run: ./x")]),
            "gets github.token after",
        ),
        (
            job(
                "",
                &[
                    ("", "uses: ./.gitea/actions/build-jobs"),
                    (token, "uses: ./.gitea/actions/setup-rust"),
                    install,
                ],
            ),
            "without its download credential",
        ),
        (job("", &[tool, ("", "run: npm ci")]), "sees the runner's cache token"),
        (job("", &[tool, weak]), "sees the runner's cache token"),
        (
            job("", &[("", "run: \"unset ACTIONS_RUNTIME_TOKEN; npm ci\"")]),
            "sees the runner's cache token",
        ),
        (job("", &[("", "run: npm install")]), "sees the runner's cache token"),
        (job("", &[("", "run: npm --prefix ui i")]), "sees the runner's cache token"),
        (
            job("", &[("", "run: (cd ui && npx --yes a-tool)")]),
            "sees the runner's cache token",
        ),
        (
            job(
                "",
                &[(token, "run: echo \"PADDOCK_DEV_TOKEN=$PADDOCK_DEV_TOKEN\" >> \"$GITHUB_ENV\"")],
            ),
            "hands a token to every later step",
        ),
        (
            "jobs:\n  a:\n    uses: ./.gitea/workflows/b.yml\n    secrets: { OTHER: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }\n".to_string(),
            "under the name",
        ),
    ] {
        let (_, got) = seen(&text);
        assert!(got.contains(want), "want {want:?}, found {got:?} in\n{text}");
    }
}

/// The same on the real files: each change that takes a protection away is found.
#[test]
fn a_protection_taken_from_a_real_workflow_or_action_is_found() {
    let flows: BTreeMap<String, String> = crate::workflow_steps::workflows().into_iter().collect();
    let clean = "          ACTIONS_RUNTIME_TOKEN: ''\n        run: npm ci\n";
    let token = "          PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n";
    let ui_step = "      - name: Contrast and CVD checks\n";
    let lint = "      - name: Lint\n";
    let shared = Shared::of_the_tree();
    for (file, from, to, want) in [
        (
            "ci.yml",
            clean.to_string(),
            "          X: ''\n        run: npm ci\n".to_string(),
            "sees the runner's cache token",
        ),
        (
            "run-test.yml",
            clean.to_string(),
            format!("{token}{clean}"),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (
            "ci.yml",
            ui_step.to_string(),
            format!("{ui_step}        env:\n{token}"),
            "after package code has run",
        ),
        (
            "ci.yml",
            lint.to_string(),
            format!("{lint}        env:\n          K: ${{{{ secrets['BUILD_INPUTS_TOKEN'] }}}}\n"),
            "gets BUILD_INPUTS_TOKEN after package code has run",
        ),
    ] {
        let text = &flows[file];
        assert!(text.contains(&from), "{file} no longer has {from:?}");
        let found = problems(&parse(&text.replacen(&from, &to, 1)), &shared).problems;
        assert!(found.iter().any(|p| p.contains(want)), "{file}: want {want:?}, found {found:?}");
    }
    for (action, from, to, want) in [
        ("tauri-bundle", "ACTIONS_RUNTIME_TOKEN: ''", "X: ''", "tauri-bundle: step"),
        (
            "setup-rust",
            "env -u PADDOCK_DEV_TOKEN -u ACTIONS_RUNTIME_TOKEN sccache --start-server",
            "sccache --start-server",
            "setup-rust: the compile cache server",
        ),
    ] {
        let text = std::fs::read_to_string(root().join(format!(".gitea/actions/{action}/action.yml"))).unwrap();
        assert!(text.contains(from), "{action} no longer has {from:?}");
        let mut changed = Shared::of_the_tree();
        changed.actions.insert(action.to_string(), parse(&text.replace(from, to)));
        let found = shared_problems(&changed);
        assert!(found.iter().any(|p| p.contains(want)), "{action}: want {want:?}, found {found:?}");
    }
}
