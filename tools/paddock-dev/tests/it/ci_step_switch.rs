//! Where a CI job may record its steps (`DEVKIT_RECORD`, `paddock_throttle::launch`). A release never does, and neither does a job that
//! holds a secret which publishes or signs: there the launcher only starts the command, so nothing new stands between that secret and what
//! it signs. Read from the parsed workflows, never by text matching.
#![allow(clippy::unwrap_used)]

use crate::job_credentials::words_of;
use crate::workflow_steps::{actions, parse, workflows};
use paddock_throttle::programs::RECORD_VAR;
use std::collections::BTreeSet;
use yaml_rust2::Yaml;

/// The one value that switches it on: not on a tag, not in a release that was started by hand.
const ON: &str = "${{ !startsWith(github.ref, 'refs/tags/') && inputs.release != true && '1' || '' }}";

/// The secrets that neither publish nor sign: they read the build's inputs, the compile cache and the test cache. A secret that is not
/// here counts as one that does.
const HARMLESS: [&str; 5] = [
    "BUILD_INPUTS_TOKEN",
    "PADDOCK_SCCACHE_S3_ACCESS_KEY_ID",
    "PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY",
    "PADDOCK_TEST_CACHE_KEY_ID",
    "PADDOCK_TEST_CACHE_SECRET",
];

/// Every text of a node, keys included.
fn texts<'a>(y: &'a Yaml, out: &mut Vec<&'a str>) {
    match y {
        Yaml::String(s) => out.push(s),
        Yaml::Array(a) => a.iter().for_each(|y| texts(y, out)),
        Yaml::Hash(h) => h.iter().for_each(|(k, v)| {
            texts(k, out);
            texts(v, out);
        }),
        _ => {}
    }
}

/// The secrets named in a node that publish or sign.
fn publishing(y: &Yaml) -> BTreeSet<String> {
    let mut all = Vec::new();
    texts(y, &mut all);
    let mut found = BTreeSet::new();
    for text in all {
        // Only an expression names one: `-p paddock-secrets` is a package.
        let expressions = text.split("${{").skip(1).filter_map(|t| t.split("}}").next());
        for rest in expressions.flat_map(|e| e.split("secrets").skip(1)) {
            let name = rest.strip_prefix('.').unwrap_or("(not by its name)");
            let name: String = name.chars().take_while(|c| *c != ' ' && *c != '}' && *c != ')').collect();
            if !HARMLESS.contains(&name.as_str()) {
                found.insert(name);
            }
        }
    }
    if y["secrets"].as_str() == Some("inherit") {
        found.insert("inherit".into());
    }
    found
}

/// What the `env:` of `y` sets the switch to.
fn switch(y: &Yaml) -> Option<String> {
    match &y["env"][RECORD_VAR] {
        Yaml::BadValue => None,
        Yaml::String(s) => Some(s.clone()),
        other => Some(format!("{other:?}")),
    }
}

/// What is wrong with one workflow.
fn problems(file: &str, y: &Yaml) -> Vec<String> {
    let mut out = Vec::new();
    let whole = switch(y);
    let mut judge = |place: &str, value: Option<&String>, secrets: &BTreeSet<String>| match value.map(String::as_str) {
        None | Some("") => {}
        Some(ON) if secrets.is_empty() => {}
        Some(ON) => out.push(format!("{file} {place}: records beside {secrets:?}; set {RECORD_VAR}: ''")),
        Some(other) => out.push(format!("{file} {place}: {RECORD_VAR} is {other:?}, not the one value")),
    };
    // A secret of the whole workflow is in every job.
    let shared = publishing(&y["env"]);
    let jobs = y["jobs"].as_hash().unwrap();
    assert!(!jobs.is_empty(), "{file} has no jobs");
    for (name, job) in jobs {
        let name = name.as_str().unwrap();
        let mut secrets = publishing(job);
        secrets.extend(shared.iter().cloned());
        let own = switch(job).or_else(|| whole.clone());
        judge(name, own.as_ref(), &secrets);
        for (n, step) in job["steps"].as_vec().into_iter().flatten().enumerate() {
            judge(&format!("{name}, step {}", n + 1), switch(step).as_ref(), &secrets);
        }
    }
    out
}

#[test]
fn no_release_and_no_job_with_a_publishing_secret_records_its_steps() {
    let mut found = Vec::new();
    for (file, text) in workflows() {
        found.extend(problems(&file, &parse(&text)));
    }
    for (name, action) in actions() {
        let mut all = Vec::new();
        texts(action, &mut all);
        if all.contains(&RECORD_VAR) {
            found.push(format!("the action {name} sets {RECORD_VAR}: only a workflow decides it"));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
    let (_, ci) = workflows().into_iter().find(|(file, _)| file == "ci.yml").unwrap();
    assert_eq!(switch(&parse(&ci)).as_deref(), Some(ON), "ci.yml records its steps");
}

/// The check sees what it is for, in the real workflows: the switch put into each of them.
#[test]
fn a_switch_beside_a_publishing_secret_is_found() {
    let with = |text: &str, value: &str| {
        let y = parse(text);
        let Yaml::Hash(mut h) = y else { panic!() };
        let mut env = match h.remove(&Yaml::String("env".into())) {
            Some(Yaml::Hash(env)) => env,
            _ => Default::default(),
        };
        env.insert(Yaml::String(RECORD_VAR.into()), Yaml::String(value.into()));
        h.insert(Yaml::String("env".into()), Yaml::Hash(env));
        Yaml::Hash(h)
    };
    let mut holding = 0;
    for (file, text) in workflows() {
        let jobs = parse(&text)["jobs"].as_hash().unwrap().clone();
        let publishes = jobs
            .iter()
            .any(|(_, j)| switch(j).as_deref() != Some("") && !publishing(j).is_empty());
        assert_eq!(!problems(&file, &with(&text, ON)).is_empty(), publishes, "{file}");
        assert!(
            !problems(&file, &with(&text, "1")).is_empty(),
            "{file}: a plain 1 records a tag too"
        );
        holding += usize::from(publishes);
    }
    assert!(
        holding >= 8,
        "only {holding} workflows publish or sign: the check no longer sees the secrets"
    );
    let inherits = "jobs:\n  a:\n    uses: ./x.yml\n    secrets: inherit\n";
    assert_eq!(problems("x.yml", &with(inherits, ON)).len(), 1);
    let quiet = "jobs:\n  a:\n    env:\n      DEVKIT_RECORD: ''\n    steps:\n      - run: x\n        env:\n          T: ${{ secrets.RELEASE_TOKEN }}\n";
    assert_eq!(problems("x.yml", &with(quiet, ON)), Vec::<String>::new());
}

/// Why a step does not use the launcher: it runs before `./dev` is there.
const BEFORE: &str = "# before the launcher: ";

/// The build tools, whose commands take the time of a job.
const BUILD_TOOLS: [&str; 3] = ["cargo", "npm", "npx"];

/// The build commands of a recorded job that no launcher sees, and the reasons with nothing in them.
fn unseen(file: &str, y: &Yaml) -> Vec<String> {
    let mut out = Vec::new();
    let whole = switch(y);
    for (name, job) in y["jobs"].as_hash().unwrap() {
        if switch(job).or_else(|| whole.clone()).as_deref() != Some(ON) {
            continue;
        }
        for (n, step) in job["steps"].as_vec().into_iter().flatten().enumerate() {
            let run = step["run"].as_str().unwrap_or_default();
            let place = format!("{file} {}, step {}", name.as_str().unwrap(), n + 1);
            if let Some((_, why)) = run.split_once(BEFORE) {
                if why.lines().next().unwrap_or_default().trim().is_empty() {
                    out.push(format!("{place}: `{BEFORE}` without a reason"));
                }
                continue;
            }
            let code: String = run
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .map(|l| format!("{l}\n"))
                .collect();
            for words in words_of(&code) {
                let before = |w: &&String| matches!(w.as_str(), "if" | "!" | "then" | "else" | "do" | "{") || w.contains('=');
                let command: Vec<&str> = words.iter().skip_while(before).map(String::as_str).collect();
                let tool = command.first().is_some_and(|w| BUILD_TOOLS.contains(w));
                if tool && !command.contains(&"--version") {
                    out.push(format!("{place}: `{}` runs without `ci step`", command.join(" ")));
                }
            }
        }
    }
    out
}

#[test]
fn every_build_command_of_a_recorded_job_goes_through_the_launcher() {
    let all: Vec<_> = workflows().iter().flat_map(|(file, text)| unseen(file, &parse(text))).collect();
    assert!(all.is_empty(), "{all:#?}");
    let of = |run: &str| {
        let text = format!("env:\n  DEVKIT_RECORD: \"{ON}\"\njobs:\n  a:\n    steps:\n      - run: |\n          {run}\n");
        unseen("x.yml", &parse(&text)).len()
    };
    assert_eq!(of("npm ci"), 1);
    assert_eq!(of("if ! A=1 cargo test 2>&1 | tee x; then"), 1);
    assert_eq!(of("./dev ci step --name x -- cargo test"), 0);
    assert_eq!(of("# before the launcher: it builds the tool\n          cargo build"), 0);
    assert_eq!(of("# before the launcher: \n          cargo build"), 1);
}
