//! Where CI hands out Microsoft's files (roadmap 2062). Every Linux job may write to their folder, so nothing that we ship may be built with them:
//! no job of a workflow that makes a release asks for them, and no step that packs an installer gets their folder.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{actions, parse, workflows};
use paddock_dev::ci_files;
use yaml_rust2::Yaml;

/// The workflows whose jobs build, sign or publish what we ship.
const RELEASES: [&str; 4] = ["app-release.yml", "dyno-release.yml", "publish.yml", "tag.yml"];
const COMMAND: &str = "ci windows-files";
const FOLDER: &str = "XWIN_CACHE_DIR";

/// Every text in `y`: a command, a variable's name or value.
fn texts(y: &Yaml, out: &mut Vec<String>) {
    match y {
        Yaml::String(s) => out.push(s.clone()),
        Yaml::Array(all) => all.iter().for_each(|y| texts(y, out)),
        Yaml::Hash(all) => all.iter().for_each(|(k, v)| {
            texts(k, out);
            texts(v, out);
        }),
        _ => {}
    }
}

fn says(y: &Yaml, what: &str) -> bool {
    let mut all = Vec::new();
    texts(y, &mut all);
    all.iter().any(|t| t.contains(what))
}

/// The shared actions that `y` uses, and those that they use.
fn used(y: &Yaml, out: &mut Vec<String>) {
    let mut all = Vec::new();
    texts(y, &mut all);
    for name in all.iter().filter_map(|t| ci_files::action_name(t)) {
        if let Some(action) = actions().get(name)
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_string());
            used(action, out);
        }
    }
}

/// Whether a job of this workflow asks for the files, itself or through a shared action.
fn asks(workflow: &Yaml) -> bool {
    let mut names = Vec::new();
    used(&workflow["jobs"], &mut names);
    says(&workflow["jobs"], COMMAND) || names.iter().any(|n| says(&actions()[n.as_str()], COMMAND))
}

/// The names of the steps of `workflow` that pack an installer and can read the files.
fn packs_with_the_files(workflow: &Yaml) -> Vec<String> {
    let mut found = Vec::new();
    for (_, job) in workflow["jobs"].as_hash().into_iter().flatten() {
        let everywhere = says(&workflow["env"], FOLDER) || says(&job["env"], FOLDER);
        for step in job["steps"].as_vec().into_iter().flatten() {
            if says(&step["run"], "bundle make") && (everywhere || says(step, FOLDER)) {
                found.push(step["name"].as_str().unwrap_or("a step without a name").to_string());
            }
        }
    }
    found
}

#[test]
fn no_job_that_makes_a_release_asks_for_microsofts_files() {
    let all = workflows();
    let of = |name: &str| {
        parse(
            &all.iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("no workflow {name}"))
                .1,
        )
    };
    let named: Vec<&str> = all
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| n.ends_with("-release.yml"))
        .collect();
    assert!(
        named.iter().all(|n| RELEASES.contains(n)),
        "{named:?}: a new release workflow belongs in the list"
    );
    for name in RELEASES {
        assert!(
            !asks(&of(name)),
            "{name} asks for Microsoft's files: nothing that we ship is built with them"
        );
    }
    // The same look finds the jobs that do ask: in ci.yml itself, and through the action of the apps alone.
    assert!(asks(&of("ci.yml")));
    assert!(asks(&parse("jobs: { a: { steps: [{ uses: ./.gitea/actions/app-gates }] } }")));
}

#[test]
fn no_step_that_packs_an_installer_gets_microsofts_files() {
    let mut packs = 0;
    for (name, text) in workflows() {
        packs += text.matches("bundle make").count();
        assert_eq!(packs_with_the_files(&parse(&text)), [""; 0], "{name}");
    }
    assert!(packs >= 2, "the look found no step that packs");
    for planted in [
        "jobs: { a: { steps: [{ name: x, run: 'XWIN_CACHE_DIR=/a ./dev bundle make b' }] } }",
        "jobs: { a: { steps: [{ name: x, env: { XWIN_CACHE_DIR: /a }, run: './dev bundle make b' }] } }",
        "jobs: { a: { env: { XWIN_CACHE_DIR: /a }, steps: [{ name: x, run: './dev bundle make b' }] } }",
    ] {
        assert_eq!(packs_with_the_files(&parse(planted)), ["x"], "{planted}");
    }
}
