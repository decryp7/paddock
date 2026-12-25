//! Where a CI job may record its steps (`DEVKIT_RECORD`, `paddock_run::launch`). A release never does, and neither does a job that
//! holds a secret which publishes or signs: there the launcher only starts the command, so nothing new stands between that secret and what
//! it signs. Read from the parsed workflows, never by text matching.
#![allow(clippy::unwrap_used)]

use crate::launched_commands::{unread_in, unseen_in};
use crate::workflow_steps::{actions, parse, starts_on_a_tag, workflows};
use paddock_run::programs::RECORD_VAR;
use std::collections::BTreeSet;
use yaml_rust2::Yaml;

/// The one value that switches it on: not on a tag, not in a release that was started by hand, not in a rehearsal of one.
const ON: &str = "${{ !startsWith(github.ref, 'refs/tags/') && inputs.release != true && inputs.rehearsal != true && '1' || '' }}";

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
        Some(other) => out.push(format!(
            "{file} {place}: {RECORD_VAR} is {other:?}; set it to {ON}, or to '' where nothing may be recorded"
        )),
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

/// Whether the step runs on a tag only, where nothing is recorded.
fn on_a_tag_only(step: &Yaml) -> bool {
    let when = step["if"].as_str().unwrap_or_default().trim_start_matches("${{").trim();
    when.starts_with("startsWith(github.ref, 'refs/tags/")
}

/// What of a step no launcher sees, read as its shell's text: its own, else the first of `defaults` that names one, else bash.
fn unseen_of(step: &Yaml, defaults: [&Yaml; 2]) -> Vec<String> {
    let run = step["run"].as_str().unwrap_or_default();
    let of_defaults = || defaults.iter().find_map(|d| d["defaults"]["run"]["shell"].as_str());
    match step["shell"].as_str().or_else(of_defaults).unwrap_or("bash") {
        shell if shell.split_whitespace().next() == Some("bash") => unseen_in(run),
        shell => unread_in(shell, run),
    }
}

/// What is wrong with the steps of one workflow: a build command no launcher sees, a job that keeps no record of its steps, and a
/// workflow that builds and does not record at all. A job of a release or with a secret that publishes records nothing, so its steps stay
/// as they are.
fn unseen(file: &str, text: &str) -> Vec<String> {
    let y = parse(text);
    let mut out = Vec::new();
    let whole = switch(&y);
    // Debrief's workflow starts on a tag and every week: outside a release its jobs record.
    let release = starts_on_a_tag(file, text) && y["on"]["schedule"].is_badvalue();
    for (name, job) in y["jobs"].as_hash().unwrap() {
        let name = name.as_str().unwrap();
        let steps = job["steps"].as_vec().map(Vec::as_slice).unwrap_or_default();
        let recorded = switch(job).or_else(|| whole.clone()).as_deref() == Some(ON);
        if !recorded && (!publishing(job).is_empty() || release) {
            continue;
        }
        let run = |s: &Yaml| s["run"].as_str().unwrap_or_default().to_string();
        for (n, step) in steps.iter().enumerate().filter(|(_, s)| !on_a_tag_only(s)) {
            let found = unseen_of(step, [job, &y]);
            out.extend(found.into_iter().map(|w| format!("{file} {name}, step {}: {w}", n + 1)));
        }
        let launched = steps.iter().any(|s| [" ci step ", " ci run "].iter().any(|c| run(s).contains(c)));
        let kept = steps
            .iter()
            .any(|s| s["uses"].as_str() == Some("./.gitea/actions/job-record") && s["if"].as_str() == Some("always()"));
        if launched && !recorded {
            out.push(format!(
                "{file} {name}: its steps go through the launcher and {RECORD_VAR} is not set; set it to {ON}"
            ));
        }
        if launched && !kept {
            out.push(format!(
                "{file} {name}: no step `job-record` with `if: always()` keeps what its steps wrote down; add it as the last step"
            ));
        }
    }
    out
}

/// Every step that starts a program of `[kinds]` goes through the launcher, says why it cannot, or stands where nothing is recorded: a
/// release, or a job that publishes or signs. Not seen: a program that a script of the repository starts; `ci step` in front of the script
/// or the record of the machine's programs shows it.
#[test]
fn every_build_command_of_a_recorded_job_goes_through_the_launcher() {
    let mut all: Vec<String> = workflows().iter().flat_map(|(file, text)| unseen(file, text)).collect();
    for (name, action) in actions() {
        for step in action["runs"]["steps"].as_vec().into_iter().flatten() {
            let found = unseen_of(step, [&Yaml::BadValue, &Yaml::BadValue]);
            all.extend(found.into_iter().map(|w| format!("the action {name}: {w}")));
        }
    }
    let read = workflows().len() + actions().len();
    println!("read {read} workflows and actions");
    assert!(all.is_empty(), "{} places:\n{}", all.len(), all.join("\n"));
}

#[test]
fn the_control_finds_a_job_without_the_switch_or_the_record() {
    let job = |head: &str, tail: &str| {
        let steps = format!("jobs:\n  a:\n    steps:\n      - run: ./dev ci step --name x -- cargo test\n{tail}");
        unseen("x.yml", &format!("on:\n  schedule:\n    - cron: '1 1 * * *'\n{head}{steps}")).len()
    };
    let on = format!("env:\n  DEVKIT_RECORD: \"{ON}\"\n");
    let record = "      - uses: ./.gitea/actions/job-record\n        if: always()\n";
    assert_eq!(job(&on, record), 0);
    assert_eq!(job(&on, ""), 1, "nothing keeps the record");
    assert_eq!(job("", record), 1, "nothing switches it on");
    let tag = "on:\n  push:\n    tags: ['v*']\njobs:\n  a:\n    steps:\n      - run: cargo test\n";
    assert_eq!(unseen("x.yml", tag).len(), 0, "a release records nothing");
    assert_eq!(unseen("x.yml", &tag.replace("tags: ['v*']", "branches: [main]")).len(), 1);
    let only = "on:\n  schedule:\n    - cron: '1 1 * * *'\njobs:\n  a:\n    steps:\n      - if: startsWith(github.ref, 'refs/tags/v')\n        run: cargo test\n";
    assert_eq!(unseen("x.yml", only).len(), 0);
}

/// The workflows a rehearsal calls that are not told so: they would record where a tag does not.
fn not_told(rehearsal: &Yaml, called: impl Fn(&str) -> Yaml) -> Vec<String> {
    let mut out = Vec::new();
    for (name, job) in rehearsal["jobs"].as_hash().unwrap() {
        let name = name.as_str().unwrap();
        let Some(file) = job["uses"].as_str().map(|u| u.rsplit('/').next().unwrap()) else {
            continue;
        };
        if called(file)["on"]["workflow_call"]["inputs"]["rehearsal"]["type"].as_str() != Some("boolean") {
            out.push(format!(
                "{file} declares no input `rehearsal` ({name}); add one of type boolean under `workflow_call`"
            ));
        }
        if job["with"]["rehearsal"].as_bool() != Some(true) {
            out.push(format!("{name} calls {file} without `rehearsal: true`; add it under `with:`"));
        }
    }
    out
}

#[test]
fn each_workflow_a_rehearsal_calls_knows_it_is_one() {
    let all = workflows();
    let read = |file: &str| parse(&all.iter().find(|(f, _)| f == file).unwrap().1);
    let rehearsal = read("tag-rehearsal.yml");
    let calls = rehearsal["jobs"]
        .as_hash()
        .unwrap()
        .values()
        .filter(|j| !j["uses"].is_badvalue())
        .count();
    assert!(calls >= 5, "the scan found only {calls} called workflows: it is broken");
    assert_eq!(not_told(&rehearsal, read), Vec::<String>::new());
    assert_eq!(not_told(&rehearsal, |_| parse("on:\n  workflow_call:\n")).len(), calls);
}
