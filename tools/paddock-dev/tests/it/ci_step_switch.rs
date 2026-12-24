//! Where a CI job may record its steps (`DEVKIT_RECORD`, `paddock_run::launch`). A release never does, and neither does a job that
//! holds a secret which publishes or signs: there the launcher only starts the command, so nothing new stands between that secret and what
//! it signs. Read from the parsed workflows, never by text matching.
#![allow(clippy::unwrap_used)]

use crate::job_credentials::words_of;
use crate::workflow_steps::{actions, parse, root, starts_on_a_tag, workflows};
use paddock_dev::run_settings::{Kind, Settings};
use paddock_run::programs::RECORD_VAR;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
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

/// Programs that start the one named after them.
const STARTERS: [&str; 4] = ["env", "xvfb-run", "dbus-run-session", "exec"];

/// The programs whose steps go through the launcher: the first four kinds of `[kinds]`, and `npx`, which starts one of them.
fn needs_launcher(word: &str) -> bool {
    static SETTINGS: LazyLock<Settings> = LazyLock::new(|| Settings::read(&root()).unwrap());
    word == "npx" || SETTINGS.kind_of(word).is_some_and(|k| k != Kind::Tool)
}

/// Whether the words only ask a program for its version: `cargo clippy --version`, not `cargo install x --version 1.2`.
fn asks_version(words: &[&str]) -> bool {
    let at = words.iter().position(|w| *w == "--version");
    at.is_some_and(|n| words.get(n + 1).is_none_or(|next| next.contains('>')))
}

/// The shell functions a script defines: each name, and whether it runs its command through the launcher.
fn functions(code: &str) -> BTreeMap<String, bool> {
    static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)(\w+)\(\)\s*\{").unwrap());
    let mut out = BTreeMap::new();
    let mut lines = code.lines();
    while let Some(line) = lines.next() {
        let Some(head) = HEAD.captures(line) else { continue };
        let mut body = line.to_string();
        if !line.trim_end().ends_with('}') {
            let end = format!("{}}}", &head[1]);
            body.extend(lines.by_ref().take_while(|l| *l != end));
        }
        out.insert(head[2].to_string(), body.contains(" ci step "));
    }
    out
}

/// What of one step no launcher sees, or a reason with nothing in it.
fn unseen_in(run: &str) -> Vec<String> {
    if let Some((_, why)) = run.split_once(BEFORE) {
        let given = !why.lines().next().unwrap_or_default().trim().is_empty();
        return if given {
            vec![]
        } else {
            vec![format!("`{BEFORE}` without a reason")]
        };
    }
    let code: String = run
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    let code = code.replace("\\\n", " ");
    let functions = functions(&code);
    let mut out = Vec::new();
    for words in words_of(&code) {
        let before = |w: &&str| matches!(*w, "if" | "!" | "then" | "else" | "do" | "{") || (w.contains('=') && !w.starts_with('-'));
        let command: Vec<&str> = words.iter().map(String::as_str).skip_while(before).collect();
        let Some(first) = command.first() else { continue };
        let named = match functions.get(*first) {
            Some(true) => false,
            Some(false) => command.iter().any(|w| needs_launcher(w)),
            None if STARTERS.contains(first) => {
                !command.windows(2).any(|w| w == ["ci", "step"]) && command.iter().any(|w| needs_launcher(w))
            }
            None => needs_launcher(first),
        };
        if named && !asks_version(&command) {
            out.push(format!("`{}` runs without `ci step`", command.join(" ")));
        }
    }
    out
}

/// Whether the step runs on a tag only, where nothing is recorded.
fn on_a_tag_only(step: &Yaml) -> bool {
    let when = step["if"].as_str().unwrap_or_default().trim_start_matches("${{").trim();
    when.starts_with("startsWith(github.ref, 'refs/tags/")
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
            out.extend(
                unseen_in(&run(step))
                    .into_iter()
                    .map(|w| format!("{file} {name}, step {}: {w}", n + 1)),
            );
        }
        let launched = steps.iter().any(|s| [" ci step ", " ci run "].iter().any(|c| run(s).contains(c)));
        let kept = steps
            .iter()
            .any(|s| s["uses"].as_str() == Some("./.gitea/actions/job-record") && s["if"].as_str() == Some("always()"));
        if launched && !recorded {
            out.push(format!(
                "{file} {name}: its steps go through the launcher and {RECORD_VAR} is not set"
            ));
        }
        if launched && !kept {
            out.push(format!(
                "{file} {name}: no step `job-record` with `if: always()` keeps what its steps wrote down"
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
            let found = unseen_in(step["run"].as_str().unwrap_or_default());
            all.extend(found.into_iter().map(|w| format!("the action {name}: {w}")));
        }
    }
    assert!(all.is_empty(), "{} places:\n{}", all.len(), all.join("\n"));
}

#[test]
fn the_control_finds_each_command_no_launcher_sees() {
    let of = |run: &str| unseen_in(run).len();
    for bare in [
        "npm ci",
        "if ! A=1 cargo test 2>&1 | tee x; then",
        "rustup component add clippy",
        "dpkg-deb -x a b",
        "npx ng build",
        "cargo install x --version 1.2 --locked",
        "xvfb-run -a cargo nextest run",
        "env -u A cargo nextest run",
        "x=$(cargo nextest list)",
        "cargo \\\n  test",
        "step() {\n  \"$@\"\n}\nstep cargo test",
        "listed() { cargo nextest list; }\nlisted",
        "# before the launcher: \ncargo build",
    ] {
        assert_eq!(of(bare), 1, "{bare}");
    }
    for fine in [
        "./dev ci step --name x -- cargo test",
        "env -u A ../dev ci step --name x -- cargo test",
        "step() {\n  \"$dev\" ci step --name x -- \"$@\"\n}\nstep cargo test",
        "# before the launcher: it builds the tool\ncargo build",
        "cargo clippy --version || { echo \"run rustup component add clippy\"; }",
        "have=$(cargo mutants --version 2>/dev/null)",
        "command -v cargo",
        "node x.mjs",
        "./dev ci run crates fmt",
    ] {
        assert_eq!(of(fine), 0, "{fine}");
    }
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
