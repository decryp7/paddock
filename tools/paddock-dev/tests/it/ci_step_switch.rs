//! Where a CI job may record its steps (`DEVKIT_RECORD`, `paddock_throttle::launch`). A release never does, and neither does a job that
//! holds a secret which publishes or signs: there the launcher only starts the command, so nothing new stands between that secret and what
//! it signs. Read from the parsed workflows, never by text matching.
#![allow(clippy::unwrap_used)]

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
