//! The release of every app (`.gitea/workflows/app-release.yml`, roadmap 1695 and 2013) and what starts it (`<app>-release.yml`). The public half
//! of the key for updates is on every computer that has one of our apps: whoever has the key can hand all of them a program. So this file holds what may stand beside it, and runs the steps that sign and publish, taken out of the
//! workflow, with stand-ins for `minisign` and `curl`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{actions, is_checkout, parse, starts_on_a_tag, workflows};
use crate::write_jobs::{our_images, step_problems};
use std::collections::BTreeSet;
use yaml_rust2::{Yaml, YamlEmitter};

const FILE: &str = "app-release.yml";
/// What a workflow says that starts it.
const CALL: &str = "uses: ./.gitea/workflows/app-release.yml\n";
/// The names of the key for updates and of its password.
const KEYS: [&str; 2] = ["PADDOCK_TAURI_SIGNING_PRIVATE_KEY", "PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD"];
/// Whether this run is one for a release.
const ON_A_TAG: &str = "startsWith(github.ref, format('refs/tags/{0}-v', inputs.app))";
/// All that the job with the key may have of this repository.
const CHECKED_OUT: &str = "/.gitea/actions/minisign/\n/conformance/ci/receive-artifacts.mjs\n/conformance/src/util/is-main.mjs\n";

fn text() -> String {
    let mut all = workflows().into_iter();
    all.find(|(name, _)| name == FILE).expect(FILE).1.replace("\r\n", "\n")
}

fn written(y: &Yaml) -> String {
    let mut out = String::new();
    YamlEmitter::new(&mut out).dump(y).unwrap();
    out
}

fn steps(job: &Yaml) -> &[Yaml] {
    job["steps"].as_vec().map(Vec::as_slice).unwrap_or_default()
}

fn name_of(step: &Yaml) -> &str {
    step["name"].as_str().or(step["uses"].as_str()).unwrap_or("a step without a name")
}

/// What is wrong with the way the key for updates goes in the workflow `text`.
fn key_problems(text: &str) -> Vec<String> {
    let doc = parse(text);
    let mut out = Vec::new();
    let names_a_key = |y: &Yaml| KEYS.iter().any(|key| written(y).contains(key));
    if names_a_key(&doc["env"]) {
        out.push("every job sees the key".into());
    }
    let mut seen = 0;
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let id = id.as_str().unwrap();
        if !names_a_key(job) {
            continue;
        }
        if id != "sign" {
            out.push(format!("the job {id} sees the key"));
            continue;
        }
        let image = job["container"]["image"].as_str().unwrap_or_default();
        // `:v<n>@sha256:<hash>`: the hash decides, and by the version scripts/ci-image.test.mjs sees a line that stayed behind.
        let by_hash = image
            .strip_prefix(&format!("{}paddock-ci:v", our_images()))
            .and_then(|rest| rest.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix("@sha256:"));
        if !by_hash.is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())) {
            out.push(format!("the image {image:?} of {id} is not ours, named by its hash"));
        }
        let when = job["if"].as_str().unwrap_or_default();
        let gates = ["bundle", "gates", "setup-windows-tests"].map(|need| format!("needs.{need}.result == 'success'"));
        for gate in gates.iter().filter(|gate| !when.contains(gate.as_str())) {
            out.push(format!("{id} doesn't wait for {gate}"));
        }
        if !when.contains(ON_A_TAG) {
            out.push(format!("{id} doesn't ask for a release tag"));
        }
        if names_a_key(&job["env"]) || names_a_key(&job["container"]) {
            out.push(format!("every step of {id} sees the key"));
        }
        for step in steps(job) {
            let name = name_of(step);
            let uses = step["uses"].as_str().unwrap_or_default();
            if is_checkout(uses) && step["with"]["sparse-checkout"].as_str() != Some(CHECKED_OUT) {
                out.push(format!("{id} has more of this repository than the two scripts that it needs"));
            }
            let brings = [
                "actions/checkout@",
                "ChristopherHX/gitea-upload-artifact@",
                "./.gitea/actions/minisign",
            ];
            if !uses.is_empty() && !brings.iter().any(|b| uses.starts_with(b)) {
                out.push(format!("{id} uses {uses}"));
            }
            out.extend(step_problems(step, &[], 0).into_iter().map(|p| format!("{id}, {name}: {p}")));
            if !names_a_key(step) {
                continue;
            }
            seen += 1;
            if written(step).contains("BUILD_INPUTS_TOKEN") || !step["uses"].is_badvalue() {
                out.push(format!("{name}: the key and something else in one step"));
            }
            let run = step["run"].as_str().unwrap_or_default();
            if KEYS.iter().any(|key| run.contains(key) && run.contains(&format!("secrets.{key}"))) {
                out.push(format!("{name}: the key stands in the text of the step"));
            }
            // No script of the repository, and one program that isn't the system's.
            for word in ["node ", "conformance/", "./", "python", "cargo"] {
                if run.contains(word) {
                    out.push(format!("{name}: starts {word:?} beside the key"));
                }
            }
            for (_, value) in step["env"].as_hash().into_iter().flatten() {
                let value = value.as_str().unwrap_or_default();
                if value.contains("SIGNING_PRIVATE") && !value.starts_with(&format!("${{{{ {ON_A_TAG} && secrets.")) {
                    out.push(format!("{name}: a run that is no release gets the key: {value}"));
                }
            }
        }
    }
    if seen != 1 {
        out.push(format!("{seen} steps see the key, not one"));
    }
    out
}

/// `text` with `from` replaced by `to`; `from` has to be there.
fn with(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "the control's text is gone: {from}");
    text.replacen(from, to, 1)
}

fn assert_found(text: &str, what: &str) {
    let found = key_problems(text);
    assert!(found.iter().any(|p| p.contains(what)), "{what}: {found:#?}");
}

#[test]
fn the_step_with_the_key_builds_and_starts_nothing_of_ours() {
    let text = text();
    assert_eq!(key_problems(&text), Vec::<String>::new());
    let whole = "          sparse-checkout: |\n            /.gitea/actions/minisign/\n            /conformance/ci/receive-artifacts.mjs\n            /conformance/src/util/is-main.mjs\n";
    assert_found(&with(&text, whole, ""), "more of this repository");
    let step = "      - name: Sign the packages\n        env:\n";
    let more = |more: &str| with(&text, step, &format!("{more}{step}"));
    assert_found(
        &more("      - uses: ./.gitea/actions/setup-rust\n"),
        "uses ./.gitea/actions/setup-rust",
    );
    assert_found(
        &more("      - run: ./dev bundle make a b\n"),
        "foreign code beside the credential: ./dev bundle make",
    );
    let begin = "          umask 077\n";
    for command in ["./dev bundle tools x", "node conformance/ci/receive-artifacts.mjs", "cargo build"] {
        assert_found(&with(&text, begin, &format!("{begin}          {command}\n")), "beside the key");
    }
    assert_found(
        &with(&text, step, &format!("{step}          T: ${{{{ secrets.BUILD_INPUTS_TOKEN }}}}\n")),
        "something else in one step",
    );
    // The same key for a job that builds, and for every job.
    let env = "      CARGO_TERM_COLOR: always\n    steps:\n";
    let key = "${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}";
    assert_found(&with(&text, env, &format!("      K: {key}\n{env}")), "the job bundle sees the key");
    assert_found(&with(&text, "\nenv:\n", &format!("\nenv:\n  K: {key}\n")), "every job sees the key");
}

#[test]
fn only_a_release_tag_reaches_the_signing_job() {
    let text = text();
    let key = " KEY: ${{ startsWith(github.ref, format('refs/tags/{0}-v', inputs.app)) && secrets.";
    assert_found(&with(&text, key, " KEY: ${{ secrets."), "a run that is no release gets the key");
    let when = "(startsWith(github.ref, format('refs/tags/{0}-v', inputs.app)) && needs.gates.result == 'success' && needs.setup-windows-tests.result == 'success'";
    assert_found(&with(&text, when, "(true"), "doesn't ask for a release tag");
    assert_found(
        &with(&text, "needs.gates.result == 'success' && ", ""),
        "doesn't wait for needs.gates",
    );
}

/// The workflows that start a release, each with its app.
fn callers(all: &[(String, String)]) -> Vec<(&str, &str)> {
    all.iter()
        .filter(|(_, text)| text.contains(CALL))
        .map(|(name, text)| (name.strip_suffix("-release.yml").unwrap_or(name), text.as_str()))
        .collect()
}

/// The app's name as a person reads it.
fn title(app: &str) -> String {
    app[..1].to_uppercase() + &app[1..]
}

/// Where the key for updates is named and may not be. A workflow that starts a release hands it on, each half under its own name, and only to
/// [`FILE`].
fn strays(all: &[(String, String)]) -> Vec<String> {
    let names_a_key = |text: &str| KEYS.iter().any(|key| text.contains(key));
    let mut out = Vec::new();
    for (name, text) in all.iter().filter(|(name, text)| name != FILE && names_a_key(text)) {
        let doc = parse(text);
        let whole = doc.as_hash().unwrap().iter().filter(|(key, _)| key.as_str() != Some("jobs"));
        out.extend(
            whole
                .filter(|(_, part)| names_a_key(&written(part)))
                .map(|(key, _)| format!("{name}: {key:?} names the key")),
        );
        for (id, job) in doc["jobs"].as_hash().unwrap() {
            let id = id.as_str().unwrap();
            let hands_on = job["uses"].as_str() == Some("./.gitea/workflows/app-release.yml");
            for (part, value) in job.as_hash().unwrap().iter().filter(|(_, value)| names_a_key(&written(value))) {
                let part = part.as_str().unwrap();
                let own_names = || {
                    let handed = value.as_hash().into_iter().flatten();
                    handed
                        .filter(|(key, value)| names_a_key(&written(key)) || names_a_key(&written(value)))
                        .all(|(key, value)| value.as_str() == Some(&format!("${{{{ secrets.{} }}}}", key.as_str().unwrap())))
                };
                if !(hands_on && part == "secrets" && own_names()) {
                    out.push(format!("{name}: {part} of the job {id} names the key"));
                }
            }
        }
    }
    out
}

/// `files` with the file `name` changed.
fn changed(files: &[(String, String)], name: &str, from: &str, to: &str) -> Vec<(String, String)> {
    let mut files = files.to_vec();
    let file = files.iter_mut().find(|(n, _)| n == name).unwrap();
    file.1 = with(&file.1, from, to);
    files
}

#[test]
fn the_key_for_updates_goes_from_the_caller_to_the_release_and_nowhere_else() {
    let all: Vec<_> = workflows()
        .into_iter()
        .map(|(name, text)| (name, text.replace("\r\n", "\n")))
        .collect();
    assert_eq!(strays(&all), Vec::<String>::new());
    let key = "${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}";
    let caller = "dyno-release.yml";
    let handed = format!("      PADDOCK_TAURI_SIGNING_PRIVATE_KEY: {key}\n");
    for (files, stray) in [
        (
            changed(&all, caller, "\njobs:\n", &format!("\nenv:\n  K: {key}\njobs:\n")),
            "String(\"env\") names the key",
        ),
        (
            changed(
                &all,
                caller,
                "\njobs:\n",
                &format!("\njobs:\n  more:\n    env:\n      K: {key}\n    steps: []\n"),
            ),
            "env of the job more names the key",
        ),
        (
            changed(&all, caller, &handed, &format!("      ANOTHER_NAME: {key}\n")),
            "secrets of the job release names the key",
        ),
        (
            changed(&all, caller, CALL, "uses: ./.gitea/workflows/ci.yml\n"),
            "secrets of the job release names the key",
        ),
        (
            changed(
                &all,
                "ci.yml",
                "\njobs:\n",
                &format!("\njobs:\n  more:\n    env:\n      K: {key}\n    steps: []\n"),
            ),
            "ci.yml: env of the job more names the key",
        ),
    ] {
        let found = strays(&files);
        assert!(found.iter().any(|f| f.contains(stray)), "{stray}: {found:?}");
    }
}

/// What differs between the callers besides the app's name.
fn differences(all: &[(String, String)]) -> Vec<String> {
    let callers = callers(all);
    let (_, model) = callers.iter().find(|(app, _)| *app == "dyno").expect("Dyno is released");
    let other = |app: &str| model.replace("dyno", app).replace("Dyno", &title(app));
    callers
        .iter()
        .filter(|(app, text)| *text != other(app))
        .map(|(app, _)| app.to_string())
        .collect()
}

#[test]
fn every_app_starts_its_release_with_the_same_text() {
    let mut all: Vec<_> = workflows()
        .into_iter()
        .map(|(name, text)| (name, text.replace("\r\n", "\n")))
        .collect();
    assert_eq!(differences(&all), Vec::<String>::new());
    let text = all.iter().find(|(name, _)| name == "dyno-release.yml").unwrap().1.clone();
    let second = text.replace("dyno", "second").replace("Dyno", "Second");
    all.push(("second-release.yml".into(), second));
    assert_eq!(callers(&all).len(), callers(&workflows().into_iter().collect::<Vec<_>>()).len() + 1);
    assert_eq!(differences(&all), Vec::<String>::new());
    let token = "      BUILD_INPUTS_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n";
    for (from, to) in [
        (token, format!("{token}      MORE: ${{{{ secrets.MORE }}}}\n")),
        ("tags: [\"second-v*\"]", "tags: [\"*-v*\"]".into()),
        ("      app: second\n", "      app: dyno\n".into()),
    ] {
        assert_eq!(differences(&changed(&all, "second-release.yml", from, &to)), ["second"], "{to}");
    }
}

/// What is wrong with the secrets on their way to the release: a name that the jobs use, [`FILE`] declares or a caller hands on, and another one
/// of the three doesn't know. The server hands on an empty text for it and says nothing. For a secret that only a tag reads, no rehearsal shows it.
fn lost_secrets(all: &[(String, String)]) -> Vec<String> {
    let (_, text) = all.iter().find(|(name, _)| name == FILE).expect(FILE);
    let names = |y: &Yaml| -> BTreeSet<String> {
        let keys = y.as_hash().into_iter().flatten().map(|(key, _)| key);
        keys.map(|key| key.as_str().unwrap().to_string()).collect()
    };
    let declared = names(&parse(text)["on"]["workflow_call"]["secrets"]);
    let word = |rest: &str| {
        rest.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
    };
    let used: BTreeSet<String> = text.split("secrets.").skip(1).map(word).collect();
    let mut out = Vec::new();
    if used != declared {
        out.push(format!("{FILE}: uses {used:?}, declares {declared:?}"));
    }
    for (app, text) in callers(all) {
        let jobs = parse(text)["jobs"].clone();
        let call = CALL.trim_start_matches("uses: ").trim_end();
        let (_, job) = jobs
            .as_hash()
            .unwrap()
            .iter()
            .find(|(_, job)| job["uses"].as_str() == Some(call))
            .expect(call);
        let handed = names(&job["secrets"]);
        if handed != declared {
            out.push(format!("{app}: hands on {handed:?}, declared are {declared:?}"));
        }
        for (key, value) in job["secrets"].as_hash().into_iter().flatten() {
            let key = key.as_str().unwrap();
            if value.as_str() != Some(&format!("${{{{ secrets.{key} }}}}")) {
                out.push(format!("{app}: hands on another value as {key}"));
            }
        }
    }
    out
}

#[test]
fn every_secret_of_the_release_arrives_under_its_name() {
    let all: Vec<_> = workflows()
        .into_iter()
        .map(|(name, text)| (name, text.replace("\r\n", "\n")))
        .collect();
    assert_eq!(lost_secrets(&all), Vec::<String>::new());
    assert!(!callers(&all).is_empty(), "nobody starts a release");
    let caller = "dyno-release.yml";
    let handed = "      PADDOCK_TAURI_UPDATER_PUBKEY: ${{ secrets.PADDOCK_TAURI_UPDATER_PUBKEY }}\n";
    let declared = "      PADDOCK_TAURI_UPDATER_PUBKEY:\n        required: false\n";
    for (file, from, to, what) in [
        (caller, handed, "", "dyno: hands on {"),
        (
            caller,
            "secrets.PADDOCK_TAURI_UPDATER_PUBKEY",
            "secrets.PADDOCK_TAURI_UPDATER_KEY",
            "another value as PADDOCK_TAURI_UPDATER_PUBKEY",
        ),
        (FILE, declared, "", "app-release.yml: uses {"),
        (
            FILE,
            "secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
            "secrets.PASSWORD",
            "app-release.yml: uses {",
        ),
    ] {
        let found = lost_secrets(&changed(&all, file, from, to));
        assert!(found.iter().any(|f| f.contains(what)), "{what}: {found:?}");
    }
}

#[test]
fn the_signing_job_names_its_image_by_hash() {
    let text = text();
    let sign = &text[text.find("\n  sign:\n").unwrap()..];
    let image = sign.lines().find(|l| l.trim_start().starts_with("image: ")).unwrap();
    for other in [
        &format!("{}paddock-ci:v3", our_images()),
        &format!("{}paddock-ci:v3@sha256:15589006", our_images()),
        "alpine@sha256:15589006fcccee5b6ceee40eaf9b3006c294346725b39e23637b2db45968de24",
    ] {
        assert_found(&with(&text, image, &format!("      image: {other}")), "named by its hash");
    }
}

/// What keeps a rehearsal `as_tag` from building as a tag does (rule 78): each job that builds something has to know of it.
fn way_problems(release: &str, caller: &str) -> Vec<String> {
    let release = parse(release);
    let caller = parse(caller);
    let mut out = Vec::new();
    for job in ["bundle", "check"] {
        let env = &release["jobs"][job]["env"];
        if env["PADDOCK_TAG_REHEARSAL"].as_str() != Some("${{ (inputs.as_tag == true || inputs.as_tag == 'true') && '1' || '' }}") {
            out.push(format!("{job} doesn't know that it builds as a tag does"));
        }
    }
    let on = |doc: &Yaml, by: &str| doc["on"][by]["inputs"]["as_tag"]["default"].as_bool();
    if on(&caller, "workflow_dispatch") != Some(false) || on(&release, "workflow_call") != Some(false) {
        out.push("as_tag is missing or on by itself".into());
    }
    if caller["jobs"]["release"]["with"]["as_tag"].as_str() != Some("${{ github.event.inputs.as_tag == 'true' }}") {
        out.push("the choice isn't handed on".into());
    }
    out
}

#[test]
fn a_rehearsal_can_build_as_a_tag_does() {
    let all = workflows();
    let (_, caller) = all.iter().find(|(name, _)| name == "dyno-release.yml").unwrap();
    assert_eq!(way_problems(&text(), caller), Vec::<String>::new());
    let blind = text().replacen("PADDOCK_TAG_REHEARSAL:", "REHEARSAL:", 1);
    assert_eq!(way_problems(&blind, caller), ["bundle doesn't know that it builds as a tag does"]);
    let lost = with(
        caller,
        "      as_tag: ${{ github.event.inputs.as_tag == 'true' }}",
        "      other: 1",
    );
    assert_eq!(way_problems(&text(), &lost), ["the choice isn't handed on"]);
}

/// `./dev bundle make` and `finish` build the bundler. In a job's own checkout they know no folder for it, unless the job made one
/// (run 15038: packed and signed, and then the last look could not start).
#[test]
fn every_job_that_starts_the_bundler_has_a_build_folder_first() {
    let doc = parse(&text());
    let mut asked = Vec::new();
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let starts = |step: &Yaml| {
            let run = step["run"].as_str().unwrap_or_default();
            run.contains("./dev bundle make") || run.contains("./dev bundle finish")
        };
        let Some(first) = steps(job).iter().position(starts) else {
            continue;
        };
        let id = id.as_str().unwrap();
        let folder = steps(job)[..first]
            .iter()
            .any(|step| step["uses"].as_str() == Some("./.gitea/actions/build-folder"));
        assert!(folder, "{id} starts the bundler without the action build-folder before it");
        asked.push(id);
    }
    assert_eq!(asked, ["bundle", "check"]);
}

/// What in the actions and workflows below `steps` takes over a file that an earlier run kept, also in a run for a tag. `asked` is whether a
/// step around it is left out there already.
fn kept(steps: &[Yaml], at: &str, asked: bool, seen: &mut BTreeSet<String>) -> Vec<String> {
    // `steps.guard` is the question of node-caches, which knows a tag's rehearsal too. No tag's run is a scheduled one.
    const NOT_ON_A_TAG: [&str; 3] = [
        "!startsWith(github.ref, 'refs/tags/')",
        "steps.guard.outputs.tag != 'true'",
        "github.event_name == 'schedule'",
    ];
    let mut out = Vec::new();
    for step in steps {
        let when = step["if"].as_str().unwrap_or_default();
        let asked = asked || !when.contains("||") && NOT_ON_A_TAG.iter().any(|question| when.contains(question));
        let uses = step["uses"].as_str().unwrap_or_default();
        let takes = uses.starts_with("actions/cache@") || uses.starts_with("actions/cache/restore@");
        // It asks whether the file is there and takes nothing.
        let only_asks = step["with"]["lookup-only"].as_bool() == Some(true);
        if !asked && (takes && !only_asks || step["run"].as_str().is_some_and(|run| run.contains("store-restore"))) {
            out.push(format!("{at}: {}", name_of(step)));
        }
        if let Some(action) = paddock_dev::ci_files::action_name(uses).filter(|_| !asked)
            && seen.insert(action.to_string())
        {
            out.extend(kept(steps_of(&actions()[action]), &format!("{at} > {action}"), asked, seen));
        }
    }
    out
}

fn steps_of(action: &Yaml) -> &[Yaml] {
    action["runs"]["steps"].as_vec().map(Vec::as_slice).unwrap_or_default()
}

fn kept_in(file: &str, text: &str) -> Vec<String> {
    let doc = parse(text);
    let all = workflows();
    let mut out = Vec::new();
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let at = format!("{file} {}", id.as_str().unwrap());
        out.extend(kept(steps(job), &at, false, &mut BTreeSet::new()));
        if let Some(called) = job["uses"].as_str().and_then(|u| u.strip_prefix("./.gitea/workflows/")) {
            let text = &all.iter().find(|(name, _)| name == called).unwrap().1;
            out.extend(kept_in(&format!("{at} > {called}"), text));
        }
    }
    out
}

/// A branch may write what a cache or a kept folder holds, so a release takes nothing from there (ADR 0085).
#[test]
fn a_job_started_by_a_tag_unpacks_no_kept_file() {
    let on_a_tag: Vec<_> = workflows().into_iter().filter(|(name, text)| starts_on_a_tag(name, text)).collect();
    assert!(on_a_tag.iter().any(|(_, text)| text.contains(CALL)), "a tag starts {FILE}");
    let found: Vec<_> = on_a_tag.iter().flat_map(|(name, text)| kept_in(name, text)).collect();
    assert_eq!(found, Vec::<String>::new());
    // It sees one, in the workflow and behind the actions.
    let step = "      - uses: ./.gitea/actions/host-tools\n";
    let cache = "      - uses: actions/cache/restore@0000000000000000000000000000000000000000\n";
    let text = text();
    assert_eq!(kept_in(FILE, &with(&text, step, &format!("{cache}{step}"))).len(), 1);
    let bare = "- uses: ./a\n- if: ${{ always() }}\n  run: x store-restore y\n- if: ${{ github.event_name == 'schedule' || true }}\n  uses: actions/cache@0\n";
    let bare = parse(bare);
    assert_eq!(kept(&bare.as_vec().unwrap()[1..], "x", false, &mut BTreeSet::new()).len(), 2);
}

/// Steps of the workflow, started as a runner does it.
#[cfg(unix)]
pub(crate) mod started {
    use super::*;
    use paddock_testkit::TestCommand;
    use paddock_testkit::exe::write_program;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::Output;

    /// The text of the step `name` of the job `job`, or of the action's step.
    fn script(steps: &[Yaml], name: &str) -> String {
        let step = steps.iter().find(|s| s["name"].as_str() == Some(name));
        step.unwrap_or_else(|| panic!("no step {name:?}"))["run"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub fn of_the_job(job: &str, name: &str) -> String {
        of_the_file(FILE, job, name)
    }

    pub fn of_the_file(file: &str, job: &str, name: &str) -> String {
        let all = workflows();
        let (_, text) = all.iter().find(|(f, _)| f == file).expect(file);
        script(steps(&parse(text)["jobs"][job]), name)
    }

    /// A job's folder with stand-ins for the programs that reach out.
    pub struct Job {
        dir: tempfile::TempDir,
        env: BTreeMap<String, String>,
    }

    impl Job {
        pub fn new() -> Job {
            let dir = paddock_testkit::ambient::tempdir();
            for folder in ["bin", "opt", "shm", "tmp", "work/packages"] {
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
            let env = [
                ("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", at("bin"))),
                ("TMPDIR", at("tmp")),
                ("GITHUB_OUTPUT", at("output")),
                ("GITHUB_SERVER_URL", "https://git.test".into()),
                ("GITHUB_REPOSITORY", "we/ours".into()),
                ("GITHUB_REF", "refs/tags/dyno-v1.2.3".into()),
                ("APP", "dyno".into()),
                ("GITHUB_EVENT_NAME", "push".into()),
                ("VERSION", "1.2.3".into()),
                ("HERE", at("")),
            ];
            let env = env.map(|(key, value)| (key.to_string(), value)).into();
            Job { dir, env }
        }

        pub fn at(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        pub fn set(&mut self, key: &str, value: impl Into<String>) {
            self.env.insert(key.into(), value.into());
        }

        /// Runs `script` as the runner does, with the machine's folders replaced by the test's.
        pub fn run(&self, script: &str) -> Output {
            let here = |name: &str| self.at(name).to_str().unwrap().to_string();
            let script = script
                .replace("/opt/paddock-minisign", &here("opt/minisign"))
                .replace("/dev/shm", &here("shm"));
            let mut bash = TestCommand::new("bash");
            bash.args(["--noprofile", "--norc", "-eo", "pipefail", "-c", &script]);
            bash.current_dir(self.at("work")).env_clear().envs(&self.env);
            bash.output().unwrap()
        }

        pub fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.at(name)).unwrap_or_default()
        }

        pub fn write(&self, name: &str, text: &str) {
            std::fs::write(self.at(name), text).unwrap();
        }
    }

    pub fn said(out: &Output) -> String {
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    fn sha256(path: &Path) -> String {
        use sha2::Digest;
        let sum = sha2::Sha256::digest(std::fs::read(path).unwrap());
        sum.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// "raw key" in base64.
    const KEY: &str = "cmF3IGtleQ==";

    /// A job that has the packages and a `minisign` that writes down what it saw. `more` runs before it signs.
    fn signing(more: &str) -> Job {
        let mut job = Job::new();
        let program = format!(
            "#!/bin/bash\nread -r password\nwhile [ $# -gt 0 ]; do case $1 in -s) key=$2 ;; -m) file=$2 ;; -x) out=$2 ;; -t) comment=$2 ;; -V) verify=1 ;; esac; shift; done\n\
             if [ -n \"$verify\" ]; then echo verified >> \"$HERE/saw\"; exit \"${{VERIFY:-0}}\"; fi\n\
             printf '%s|%s|%s|%s\\n' \"$(basename \"$file\")\" \"$(cat \"$key\")\" \"$password\" \"$comment\" >> \"$HERE/saw\"\n\
             ls -l \"$key\" | cut -c 1-10 >> \"$HERE/rights\"\nenv >> \"$HERE/environment\"\n{more}\nprintf 'signature of %s\\n' \"$(basename \"$file\")\" > \"$out\"\n"
        );
        std::fs::create_dir(job.at("opt/minisign")).unwrap();
        write_program(job.at("opt/minisign/minisign"), program).unwrap();
        job.set("MINISIGN_PROGRAM_SHA256", sha256(&job.at("opt/minisign/minisign")));
        job.set("KEY", format!("{KEY}\n"));
        job.set("PASSWORD", "secret word\r\n");
        job.set("PUBLIC", "cHVibGlj");
        for name in ["Dyno_1.2.3_amd64.deb", "Dyno_1.2.3_x64-setup.exe"] {
            job.write(&format!("work/packages/{name}"), name);
        }
        job
    }

    fn sign(job: &Job) -> Output {
        job.run(&of_the_job("sign", "Sign the packages"))
    }

    fn left(job: &Job) -> Vec<PathBuf> {
        let there = std::fs::read_dir(job.at("shm")).unwrap();
        there.map(|e| e.unwrap().path()).collect()
    }

    fn signatures(job: &Job) -> usize {
        let there = std::fs::read_dir(job.at("work/packages")).unwrap();
        there
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|e| e == "sig"))
            .count()
    }

    #[test]
    fn a_sample_is_signed_and_checked_first_and_then_each_package_under_its_own_name() {
        let job = signing("");
        let out = sign(&job);
        assert!(out.status.success(), "{}", said(&out));
        let saw = job.read("saw");
        let lines: Vec<_> = saw.lines().collect();
        assert_eq!(lines.len(), 4, "{saw}");
        assert!(lines[0].starts_with("sample|raw key|secret word|timestamp:"), "{saw}");
        assert_eq!(lines[1], "verified");
        for (line, name) in lines[2..].iter().zip(["Dyno_1.2.3_amd64.deb", "Dyno_1.2.3_x64-setup.exe"]) {
            assert!(line.starts_with(&format!("{name}|raw key|secret word|timestamp:")), "{line}");
            assert!(line.ends_with(&format!("\tfile:{name}\tversion:1.2.3")), "{line}");
        }
        // The form that the updater reads: the whole file of minisign in base64. (On macOS `base64` ends with a line break.)
        assert_eq!(
            job.read("work/packages/Dyno_1.2.3_amd64.deb.sig").trim_end(),
            "c2lnbmF0dXJlIG9mIER5bm9fMS4yLjNfYW1kNjQuZGViCg=="
        );
        // Nobody else can read the key, and no program finds it or the password in its environment, or in the log.
        assert!(job.read("rights").lines().all(|l| l == "-rw-------"), "{}", job.read("rights"));
        for text in [job.read("environment"), said(&out)] {
            assert!(
                !text.contains(KEY) && !text.contains("secret word") && !text.contains("raw key"),
                "{text}"
            );
        }
    }

    #[test]
    fn the_key_file_is_gone_after_success_failure_and_cancel() {
        for (how, more, code) in [
            ("success", "", Some(0)),
            ("failure", "[ \"$(basename \"$file\")\" = sample ] || exit 3", Some(1)),
            // A runner cancels with this signal; the stand-in sends it while the key is in use.
            ("cancel", "kill -TERM $PPID", Some(143)),
        ] {
            let job = signing(more);
            let out = sign(&job);
            assert_eq!(out.status.code(), code, "{how}: {}", said(&out));
            assert!(job.read("saw").contains("raw key"), "{how}: the key was in use");
            assert_eq!(left(&job), Vec::<PathBuf>::new(), "{how}");
        }
        // The look finds it when nothing takes it away.
        let job = signing("");
        let script = of_the_job("sign", "Sign the packages").replace("trap 'rm -rf \"$private\"' EXIT", "");
        assert!(job.run(&script).status.success());
        assert_eq!(left(&job).len(), 1);
    }

    #[test]
    fn a_key_that_does_not_fit_signs_nothing() {
        let mut other = signing("");
        other.set("VERIFY", "1");
        let mut empty = signing("");
        empty.set("KEY", "");
        let mut broken = signing("");
        broken.set("KEY", "no base64!");
        let mut program = signing("");
        program.set("MINISIGN_PROGRAM_SHA256", "0".repeat(64));
        for (job, why) in [
            (other, "doesn't belong to the public key"),
            (empty, "PADDOCK_TAURI_SIGNING_PRIVATE_KEY is empty"),
            (broken, "is no text in base64"),
            (program, "FAILED"),
        ] {
            let out = sign(&job);
            assert!(!out.status.success() && said(&out).contains(why), "{why}: {}", said(&out));
            assert_eq!((signatures(&job), left(&job).len()), (0, 0), "{why}");
        }
    }

    #[test]
    fn a_rehearsal_signs_with_the_key_that_it_was_given() {
        let mut job = signing("");
        job.set("GITHUB_REF", "refs/heads/feat/x");
        job.set("KEY", "");
        job.set("PASSWORD", "");
        std::fs::create_dir(job.at("work/rehearsal")).unwrap();
        let throw_away = "dGhyb3ctYXdheQ==\n";
        job.write("work/rehearsal/key", throw_away);
        let out = sign(&job);
        assert!(out.status.success(), "{}", said(&out));
        assert!(job.read("saw").starts_with("sample|throw-away|"), "{}", job.read("saw"));
        assert_eq!(signatures(&job), 2);
    }

    #[test]
    fn the_program_that_signs_is_taken_only_with_the_hash_that_we_know() {
        let fetch = script(steps_of(&actions()["minisign"]), "Fetch the program that signs");
        let mut job = Job::new();
        // The archive as its maker lays it out, handed over by a `curl` that notes its command line.
        let inner = job.at("maker/minisign-linux/x86_64");
        std::fs::create_dir_all(&inner).unwrap();
        write_program(inner.join("minisign"), "#!/bin/sh\n").unwrap();
        let mut tar = TestCommand::new("tar");
        tar.arg("-czf")
            .arg(job.at("archive"))
            .arg("-C")
            .arg(job.at("maker"))
            .arg("minisign-linux");
        assert!(tar.status().unwrap().success());
        let curl = "#!/bin/bash\necho \"$*\" >> \"$HERE/asked\"\ncat > \"$HERE/header\"\nwhile [ $# -gt 1 ]; do if [ \"$1\" = -o ]; then cp \"$HERE/archive\" \"$2\"; fi; shift; done\n";
        write_program(job.at("bin/curl"), curl).unwrap();
        job.set("PADDOCK_STORE_TOKEN", "the token");
        job.set("VERSION", "0.12");
        job.set("ARCHIVE_SHA256", "0".repeat(64));
        job.set("PROGRAM_SHA256", sha256(&inner.join("minisign")));
        let out = job.run(&fetch);
        assert!(
            !out.status.success() && said(&out).contains("another file than the one we checked"),
            "{}",
            said(&out)
        );
        assert!(
            matches!(paddock_env::there(job.at("opt/minisign").metadata()), paddock_env::There::No),
            "nothing of it lies where the signing step looks"
        );

        job.set("ARCHIVE_SHA256", sha256(&job.at("archive")));
        let out = job.run(&fetch);
        assert!(out.status.success(), "{}", said(&out));
        assert!(job.at("opt/minisign/minisign").metadata().unwrap().is_file());
        assert!(job.read("header").contains("the token") && !job.read("asked").contains("the token"));
        // A program that is there already is not ours.
        assert!(!job.run(&fetch).status.success());
        std::fs::remove_dir_all(job.at("opt/minisign")).unwrap();
        job.set("PROGRAM_SHA256", "0".repeat(64));
        assert!(!job.run(&fetch).status.success());
    }

    #[test]
    fn a_tag_with_another_version_is_refused_before_anything_is_built() {
        let mut job = Job::new();
        job.set("PLANNED", "true");
        std::fs::create_dir_all(job.at("work/apps/dyno")).unwrap();
        job.write("work/apps/dyno/Cargo.toml", "[workspace.dependencies]\nversion = \"9.9.9\"\n\n[workspace.package]\n# One.\nversion = \"1.2.3\"\n\n[x]\nversion = \"8.8.8\"\n");
        let look = of_the_job("plan", "The version, the same in the tag");
        for (at, good) in [
            ("refs/tags/dyno-v1.2.3", true),
            ("refs/heads/main", true),
            ("refs/tags/dyno-v1.2.4", false),
            ("refs/tags/dyno-v1.2.3-rc.1", false),
        ] {
            job.set("GITHUB_REF", at);
            let out = job.run(&look);
            assert_eq!(out.status.success(), good, "{at}: {}", said(&out));
        }
        assert_eq!(job.read("output"), "version=1.2.3\nversion=1.2.3\n");
        // By hand it would have the real key too, beside the run of the tag.
        job.set("GITHUB_REF", "refs/tags/dyno-v1.2.3");
        job.set("GITHUB_EVENT_NAME", "workflow_dispatch");
        let out = job.run(&look);
        assert!(
            !out.status.success() && said(&out).contains("never by hand"),
            "a run by hand on a tag went on: {}",
            said(&out)
        );
        job.set("GITHUB_REF", "refs/heads/main");
        assert!(job.run(&look).status.success(), "a rehearsal");
        // The planner left the app out: a green run would say that a release went through, and nothing of it was looked at.
        for planned in ["false", ""] {
            job.set("PLANNED", planned);
            let out = job.run(&look);
            assert!(
                !out.status.success() && said(&out).contains("ci-active-apps.toml"),
                "{planned:?}: nothing would run, and the run went on: {}",
                said(&out)
            );
        }
        job.set("PLANNED", "true");
        job.write("work/apps/dyno/Cargo.toml", "[package]\nversion = \"1.2.3\"\n");
        assert!(!job.run(&look).status.success(), "no version is not a version");
    }

    /// What the build for macOS opened. It is closed whatever happened before, because the Mac is one that a person works on.
    #[test]
    fn the_keychain_is_locked_and_every_image_of_the_job_is_closed_however_the_build_ended() {
        let name = "Lock the keychain and close the images again";
        let parsed = parse(&text());
        let build = steps(&parsed["jobs"]["bundle"]);
        let at = |name: &str| build.iter().position(|step| step["name"].as_str() == Some(name)).expect("the step");
        assert_eq!(build[at(name)]["if"].as_str(), Some("${{ always() && runner.os == 'macOS' }}"));
        assert_eq!(at(name), at("Build the app and make its packages") + 1);
        assert!(at("Allow our seal to this job") < at(name));
        // The one that ends first must not lock it while another run still seals.
        let group = &parsed["jobs"]["bundle"]["concurrency"];
        assert!(
            group["group"]
                .as_str()
                .unwrap()
                .starts_with("${{ matrix.os == 'macos-latest' && 'seal-on-the-mac' ||")
        );
        assert_eq!(group["cancel-in-progress"].as_bool(), Some(false));

        let tried = |keychain: &str, image: &str| {
            let mut job = Job::new();
            let temp = paddock_env::winpath::real_for_tools(&job.at("tmp")).unwrap();
            let temp = temp.as_str();
            std::fs::create_dir(job.at("work/tools")).unwrap();
            let tool = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../mac-ci-signing.sh")).unwrap();
            job.write("work/tools/mac-ci-signing.sh", &tool);
            let open = [
                "/dev/disk3s1 on / (apfs, sealed, local)".to_string(),
                format!("/dev/disk9s1 on {temp}/packages/disk image/mounted (hfs, local, nodev)"),
                "/dev/disk8s1 on /Volumes/Of a person (hfs, local)".into(),
                format!("/dev/disk7s1 on {temp}-of-another-job/mounted (hfs, local)"),
            ];
            write_program(job.at("bin/mount"), format!("#!/bin/sh\ncat <<'X'\n{}\nX", open.join("\n"))).unwrap();
            write_program(
                job.at("bin/security"),
                format!("#!/bin/sh\necho \"security $*\" >> \"$HERE/did\"\n{keychain}"),
            )
            .unwrap();
            write_program(
                job.at("bin/hdiutil"),
                format!("#!/bin/sh\necho \"hdiutil $*\" >> \"$HERE/did\"\n{image}"),
            )
            .unwrap();
            job.set("RUNNER_TEMP", temp);
            job.set("GITEA_ACTIONS", "true");
            job.set("PADDOCK_TOOLS_OS", "Darwin");
            job.set("PADDOCK_CI_SIGNING_KEYCHAIN", "of-the-job");
            let out = job.run(&script(build, name));
            let did = format!("security lock-keychain of-the-job\nhdiutil detach -force {temp}/packages/disk image/mounted\n");
            assert_eq!(job.read("did"), did, "both are tried, and nothing of others: {}", said(&out));
            out
        };
        assert!(tried("", "").status.success());
        for (keychain, image, why) in [("exit 1", "", "is still unlocked"), ("", "exit 1", "is still open")] {
            let out = tried(keychain, image);
            assert!(!out.status.success() && said(&out).contains(why), "{}", said(&out));
        }
    }
}
