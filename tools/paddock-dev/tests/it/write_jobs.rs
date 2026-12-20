//! A job that can write outside itself (push, release, upload a package) runs no foreign code beside the credential: it installs nothing
//! and compiles nothing, and its checkout leaves no git token on disk. Read from the parsed workflows (ER-42), not by text matching.
//! The trigger, 2026-12-20: publish.yml ran `npm ci`, the Angular build and cargo's verify build in the job with the registry password and
//! a git token that may push, and debrief.yml ran `npm ci` and an unpinned `npx --yes` in its release job. One bad package could have
//! pushed to the repository or published one.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::workflow_steps::workflows;
use std::collections::BTreeSet;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

/// The secrets that write something outside the job.
const WRITE_SECRETS: [&str; 4] = ["RELEASE_TOKEN", "RELEASE_BOT_TOKEN", "DOCKER_PASSWORD", "DEV_TOOL_PUBLISH_TOKEN"];

/// Jobs that still compile beside such a secret, each with what removes it. The list only shrinks: an entry that is no longer needed fails.
const OPEN: [(&str, &str, &str); 2] = [
    (
        "dev-tool.yml",
        "publish",
        "fix/dev-tool-publish-token splits the build from the upload",
    ),
    (
        "dev-tool.yml",
        "publish-macos",
        "fix/dev-tool-publish-token splits the build from the upload",
    ),
];

fn text(y: &Yaml) -> String {
    if y.is_badvalue() {
        return String::new();
    }
    let mut s = String::new();
    YamlEmitter::new(&mut s).dump(y).unwrap();
    s
}

/// Whether a script line runs packages from a registry: an install, a package script, or a compile (build scripts, proc macros).
fn foreign(line: &str) -> bool {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || "();&|`\"'".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    let after = |program: &str, verbs: &[&str]| {
        words.iter().enumerate().any(|(i, w)| {
            *w == program
                && words[i + 1..]
                    .iter()
                    .find(|n| !n.starts_with('-'))
                    .is_some_and(|n| verbs.contains(n))
        })
    };
    after("npm", &["ci", "install", "i", "run", "test", "exec", "x"])
        || words.contains(&"npx")
        || after(
            "cargo",
            &["build", "run", "test", "nextest", "clippy", "check", "install", "package", "xwin"],
        )
        || after("./dev", &["deps"])
        || line.contains("dev-tool-publish.sh") && !line.contains("--upload")
}

/// The problems of one workflow's jobs that hold a write credential: `(job, problem)`.
fn problems(workflow: &str) -> Vec<(String, String)> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out = Vec::new();
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let id = id.as_str().unwrap();
        let Some(steps) = job["steps"].as_vec() else { continue };
        let granted = if job["permissions"].is_badvalue() {
            &doc["permissions"]
        } else {
            &job["permissions"]
        };
        let all = text(job);
        if !(text(granted).contains("write") || WRITE_SECRETS.iter().any(|s| all.contains(s))) {
            continue;
        }
        for s in steps {
            let uses = s["uses"].as_str().unwrap_or_default();
            if uses.starts_with("actions/checkout@") && s["with"]["persist-credentials"].as_bool() != Some(false) {
                out.push((id.to_string(), "the checkout leaves the job's git token on disk".to_string()));
            }
            // A missing tool is compiled by `command -v <tool> || cargo install`: the image has it, and the line is a fallback (noted in the
            // hand-off of fix/publish-credentials), so it is not read as an install here.
            for line in s["run"].as_str().unwrap_or_default().lines().map(str::trim) {
                if !line.starts_with('#') && !line.contains(">/dev/null || cargo install ") && foreign(line) {
                    out.push((id.to_string(), format!("foreign code beside the credential: {line}")));
                }
            }
        }
    }
    out
}

#[test]
fn a_job_that_can_write_installs_and_compiles_nothing() {
    let mut open: BTreeSet<(String, String)> = OPEN.iter().map(|(w, j, _)| (w.to_string(), j.to_string())).collect();
    let listed = open.clone();
    let mut bad = Vec::new();
    for (name, yml) in workflows() {
        for (job, what) in problems(&yml) {
            let key = (name.clone(), job.clone());
            if !listed.contains(&key) {
                bad.push(format!("{name}: {job}: {what}"));
            }
            open.remove(&key);
        }
    }
    assert!(
        bad.is_empty(),
        "build in a job without the credential and hand the files over as an artifact:\n{}",
        bad.join("\n")
    );
    assert!(open.is_empty(), "no longer needed in OPEN, remove: {open:?}");
}

#[test]
fn the_control_goes_red_on_the_real_workflows_with_one_thing_put_back() {
    let all: std::collections::BTreeMap<String, String> = workflows().into_iter().collect();
    let cases = [
        (
            "publish.yml",
            "./dev packages publish --publish",
            "npm ci && ./dev packages publish --publish",
            "npm ci",
        ),
        (
            "publish.yml",
            "./dev packages publish --publish",
            "cargo build\n          ./dev packages publish --publish",
            "cargo build",
        ),
        ("debrief.yml", "cat artifacts/latest.json", "npx --yes tool", "npx --yes"),
        (
            "shell-demo-release.yml",
            "ls -la release",
            "(cd ui; npm --silent install x)",
            "npm --silent install",
        ),
    ];
    for (file, from, to, said) in cases {
        let yml = &all[file];
        assert!(yml.contains(from), "{file}: the control's text is gone: {from}");
        let found = problems(&yml.replacen(from, to, 1));
        assert!(found.iter().any(|(_, p)| p.contains(said)), "{file}: {to}: {found:?}");
    }
    for (file, yml) in &all {
        // Every write job with a checkout: putting the token back on disk is seen.
        let without = yml.replace("persist-credentials: false", "persist-credentials: true");
        if [
            "publish.yml",
            "debrief.yml",
            "app-release.yml",
            "shell-demo-release.yml",
            "workbench-demo-release.yml",
            "throttle-release.yml",
        ]
        .contains(&file.as_str())
        {
            assert!(problems(&without).iter().any(|(_, p)| p.contains("git token")), "{file}");
        }
    }
}
