//! A job that names a write permission or a secret that can publish runs no foreign code beside it: it installs nothing, compiles nothing, starts
//! only commands this file knows, and its checkout leaves no git token on disk. Read from the parsed workflows and the parsed shell (ER-42), the
//! local actions such a job uses included. What is not known counts as a problem: a new secret can publish until [`CANNOT_PUBLISH`] says why not, a
//! new command or action is foreign until it is named here.
//! The trigger, 2026-12-20: publish.yml ran `npm ci`, the Angular build and cargo's verify build in the job with the registry password and
//! a git token that may push, and debrief.yml ran `npm ci` and an unpinned `npx --yes` in its release job. One bad package could have
//! pushed to the repository or published one.
//! Not read: a job without a `permissions` block and without such a secret (its token's rights are the server's default), and what a script of
//! conformance/ does inside, an image a caller names (`${{ }}`), and that a downloaded artifact can replace a script: `UNPACKING` in
//! `workflow_steps.rs` lists those places.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::workflow_steps::workflows;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tree_sitter::{Node, Parser};
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

/// The secrets that publish nothing, and why. Every other secret counts as one that can. That the keys of the compile cache and of the test
/// records are here although they write is decision 830 of 2026-12-20.
const CANNOT_PUBLISH: [(&str, &str); 9] = [
    ("BUILD_INPUTS_TOKEN", "reads the store of ./dev"),
    (
        "PADDOCK_SCCACHE_S3_ACCESS_KEY_ID",
        "writes the shared compile cache, which every building job does",
    ),
    ("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "the same key's second half"),
    (
        "PADDOCK_TEST_CACHE_KEY_ID",
        "writes the records of passed tests, in the jobs that run them",
    ),
    ("PADDOCK_TEST_CACHE_SECRET", "the same key's second half"),
    ("DOCKER_USERNAME", "a name; its password counts"),
    ("APPLE_SIGNING_IDENTITY", "the name of an identity, no key"),
    ("TAURI_UPDATER_PUBKEY", "public"),
    ("PADDOCK_TAURI_UPDATER_PUBKEY", "public"),
];

/// Actions of others that bring files or log in and run nothing of this repository or of a package.
const SAFE_ACTIONS: [&str; 9] = [
    "actions/checkout@",
    "actions/setup-node@",
    "actions/cache@",
    "ChristopherHX/gitea-upload-artifact@",
    "ChristopherHX/gitea-download-artifact@",
    "taiki-e/install-action@",
    "docker/login-action@",
    "docker/setup-buildx-action@",
    "docker/build-push-action@",
];

/// Commands that start nothing but themselves.
const SAFE_COMMANDS: [&str; 42] = [
    "[",
    "base64",
    "basename",
    "break",
    "cat",
    "cd",
    "chmod",
    "command",
    "continue",
    "cp",
    "cut",
    "cygpath",
    "date",
    "dirname",
    "echo",
    "exit",
    "export",
    "false",
    "find",
    "git",
    "grep",
    "head",
    "ls",
    "mkdir",
    "mktemp",
    "mv",
    "printf",
    "read",
    "return",
    "rm",
    "sed",
    "set",
    "sha256sum",
    "shift",
    "sleep",
    "sort",
    "tail",
    "test",
    "tr",
    "true",
    "uname",
    "wc",
];

/// How the names of our own images start: the server and the owner from their one source. A job's image is the first code that runs beside
/// its secrets.
fn our_images() -> String {
    let (server, repo) = (paddock_dev::ci_server::REAL, paddock_dev::ci_server::REPO);
    format!("{}/{}/", server.trim_start_matches("https://"), repo.split('/').next().unwrap())
}

/// The places that are open (decision 829 of 2026-12-20): file, job, how many different problems, the secret, why, and what closes it. The
/// numbers only go down, and a sixth place is a new decision. The list is not compared with main's yet, so an entry added together with its
/// fault is the review's to refuse.
const OPEN: [(&str, &str, usize, &str, &str, &str); 5] = [
    (
        "app-release.yml",
        "bundle",
        20,
        "TAURI_SIGNING_PRIVATE_KEY",
        "on a tag the step that installs packages and runs `tauri build` gets the updater's key",
        "the signing job of its own (decision 819 of 2026-12-20)",
    ),
    (
        "app-release.yml",
        "release",
        2,
        "RELEASE_TOKEN",
        "setup-rust, and git-cliff is compiled when the image lacks it; the token is in a later step",
        "the signing job of its own, which rewrites this job",
    ),
    (
        "ci.yml",
        "dev-tool-prebuild",
        6,
        "DEV_TOOL_CI_PUBLISH_TOKEN",
        "builds ./dev on the Windows machine; the token is in a later step",
        "an upload job of its own (after this branch)",
    ),
    (
        "debrief.yml",
        "bundle",
        30,
        "PADDOCK_TAURI_SIGNING_PRIVATE_KEY",
        "as in app-release.yml",
        "the signing job of its own (decision 819 of 2026-12-20)",
    ),
    (
        "publish.yml",
        "publish",
        1,
        "DOCKER_PASSWORD",
        "a step without a secret builds ./dev, which then gets the password: its own dependencies are trusted with it",
        "nothing: this is the design",
    ),
];

fn repo() -> std::path::PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn text(y: &Yaml) -> String {
    if y.is_badvalue() {
        return String::new();
    }
    let mut s = String::new();
    YamlEmitter::new(&mut s).dump(y).unwrap();
    s
}

/// The secrets a text names that can publish.
fn publishing(text: &str) -> BTreeSet<String> {
    text.split("secrets.")
        .skip(1)
        .map(|r| r.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>())
        .filter(|s| !CANNOT_PUBLISH.iter().any(|(n, _)| n == s))
        .collect()
}

/// Every `command` of a script with its words, the functions the script defines, and the values of its plain assignments.
#[derive(Default)]
struct Script {
    commands: Vec<Vec<String>>,
    functions: BTreeSet<String>,
    values: BTreeMap<String, String>,
    unread: bool,
}

fn read_script(script: &str) -> Script {
    // An expression of the workflow becomes one word.
    let mut plain = String::new();
    let mut rest = script;
    while let Some(at) = rest.find("${{") {
        plain.push_str(&rest[..at]);
        plain.push_str("EXPRESSION");
        rest = rest[at..].split_once("}}").map_or("", |(_, r)| r);
    }
    plain.push_str(rest);
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_bash::LANGUAGE.into()).unwrap();
    let tree = parser.parse(&plain, None).unwrap();
    let mut out = Script {
        unread: tree.root_node().has_error(),
        ..Script::default()
    };
    visit(tree.root_node(), &plain, &mut out);
    out
}

fn visit(n: Node, src: &str, out: &mut Script) {
    let of = |n: Node| src[n.byte_range()].trim_matches(['"', '\'']).to_string();
    match n.kind() {
        "command" => {
            let mut c = n.walk();
            let mut words: Vec<String> = n.child_by_field_name("name").map(of).into_iter().collect();
            words.extend(n.children_by_field_name("argument", &mut c).map(of));
            out.commands.push(words);
        }
        "function_definition" => {
            out.functions.extend(n.child_by_field_name("name").map(of));
        }
        "variable_assignment" => {
            if let (Some(k), Some(v)) = (n.child_by_field_name("name"), n.child_by_field_name("value")) {
                out.values.insert(of(k), of(v));
            }
        }
        _ => {}
    }
    let mut c = n.walk();
    for child in n.children(&mut c) {
        visit(child, src, out);
    }
}

/// Whether `word` names a script of this repository that loads nothing but Node and itself, through the script's own variables.
fn ours(word: &str, values: &BTreeMap<String, String>) -> bool {
    let mut w = word.to_string();
    for _ in 0..3 {
        for (k, v) in values {
            w = w.replace(&format!("${{{k}}}"), v).replace(&format!("${k}"), v);
        }
    }
    if ["scripts/demo-release.mjs", "scripts/demo-release.test.mjs"].contains(&w.as_str()) {
        return true;
    }
    let Some((_, tail)) = w.rsplit_once("conformance/") else {
        return false;
    };
    (tail.starts_with("ci/") || tail.starts_with("release/")) && !tail.contains("..") && !tail.contains('$')
}

/// The commands of a script that may run foreign code, each as one line.
fn foreign(script: &str) -> Vec<String> {
    let s = read_script(script);
    let mut out: Vec<String> = s
        .unread
        .then(|| "a script the reader does not understand".to_string())
        .into_iter()
        .collect();
    for words in &s.commands {
        // `command -v x`, `exec x`, `find -exec x`: the command that starts is the later word.
        let mut w: &[String] = words;
        while let Some(first) = w.first().map(String::as_str) {
            match first {
                "command" if w.get(1).is_some_and(|a| a == "-v") => w = &[],
                "command" | "exec" | "time" => w = &w[1..],
                "find" => match w.iter().position(|a| a.starts_with("-exec") || a.starts_with("-ok")) {
                    Some(at) => w = &w[at + 1..],
                    None => break,
                },
                _ => break,
            }
        }
        let Some(name) = w.first().map(String::as_str) else { continue };
        let arg = |n: usize| w.get(n).map_or("", String::as_str);
        let known = SAFE_COMMANDS.contains(&name)
            || s.functions.contains(name)
            || name == "node" && (["-p", "-e"].contains(&arg(1)) || ours(arg(usize::from(arg(1) == "--test") + 1), &s.values))
            // The finished `./dev` an earlier step without a secret has built.
            || name == "$DEV_BINARY"
            // The two modes that compare and upload; `--plan` and `--build` compile.
            || name == "bash" && ours(arg(1), &s.values) && arg(1).ends_with("dev-tool-publish.sh") && ["--upload", "--ci-tier"].contains(&arg(2))
            || name == "bash" && ours(arg(1), &s.values) && arg(1).ends_with("first-release-notes.sh")
            // Prints the hash and stops, or names a file; a build beside a secret is refused by ./dev itself.
            || name == "./dev" && arg(1) == "--wrapper-hash";
        // git runs what a hook or an alias names only from the checkout's own configuration, which a checkout does not bring.
        if !known {
            out.push(w.join(" ").split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    out
}

/// The text of the action a local `uses:` names.
fn local_action(uses: &str) -> Option<String> {
    let path = uses.strip_prefix("./.paddock/").or_else(|| uses.strip_prefix("./"))?;
    std::fs::read_to_string(repo().join(path).join("action.yml")).ok()
}

/// What one step runs that is foreign. A local action is one problem, however many foreign commands it has.
fn step_problems(s: &Yaml, depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(uses) = s["uses"].as_str() {
        if uses.starts_with("actions/checkout@") && s["with"]["persist-credentials"].as_bool() != Some(false) {
            out.push("the checkout leaves the job's git token on disk".to_string());
        }
        if uses.starts_with('.') {
            let inner: Option<Vec<String>> = local_action(uses).filter(|_| depth < 4).map(|t| {
                let doc = &YamlLoader::load_from_str(&t).unwrap()[0];
                let steps = doc["runs"]["steps"].as_vec().cloned().unwrap_or_default();
                steps.iter().flat_map(|s| step_problems(s, depth + 1)).collect()
            });
            match inner.as_deref() {
                Some([]) => {}
                Some([first, ..]) => out.push(format!("{uses} runs foreign code: {first}")),
                None => out.push(format!("{uses} cannot be read")),
            }
        } else if !SAFE_ACTIONS.iter().any(|a| uses.starts_with(a)) {
            out.push(format!("an action this test does not know: {uses}"));
        }
    }
    if let Some(run) = s["run"].as_str() {
        out.extend(foreign(run).into_iter().map(|c| format!("foreign code beside the credential: {c}")));
    }
    out
}

/// The problems of one workflow's jobs that hold a write credential: `(job, problem)`, each once.
fn problems(workflow: &str) -> BTreeSet<(String, String)> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out = BTreeSet::new();
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let id = id.as_str().unwrap();
        let Some(steps) = job["steps"].as_vec() else { continue };
        let granted = if job["permissions"].is_badvalue() {
            &doc["permissions"]
        } else {
            &job["permissions"]
        };
        if text(granted).contains("write") || !publishing(&text(job)).is_empty() || !publishing(&text(&doc["env"])).is_empty() {
            out.extend(steps.iter().flat_map(|s| step_problems(s, 0)).map(|p| (id.to_string(), p)));
            let image = job["container"]["image"].as_str().or(job["container"].as_str()).unwrap_or_default();
            if !image.is_empty() && !image.contains("${{") && !image.starts_with(&our_images()) && !image.contains("@sha256:") {
                out.insert((id.to_string(), format!("an image of others under a name that can move: {image}")));
            }
        }
    }
    out
}

#[test]
fn a_job_that_can_write_installs_and_compiles_nothing() {
    let mut found: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (name, yml) in workflows() {
        for (job, what) in problems(&yml) {
            found.entry((name.clone(), job)).or_default().push(what);
        }
    }
    let open: BTreeMap<(String, String), usize> = OPEN.iter().map(|(f, j, n, _, _, _)| ((f.to_string(), j.to_string()), *n)).collect();
    let mut bad = Vec::new();
    for (at, what) in &found {
        if open.get(at) != Some(&what.len()) {
            let (f, j) = at;
            bad.push(format!(
                "{f}: {j}: {} listed, {} found:\n  {}",
                open.get(at).unwrap_or(&0),
                what.len(),
                what.join("\n  ")
            ));
        }
    }
    bad.extend(
        open.keys()
            .filter(|k| !found.contains_key(*k))
            .map(|(f, j)| format!("{f}: {j} is repaired: its entry leaves OPEN")),
    );
    assert!(
        bad.is_empty(),
        "build in a job without the credential and hand the files over as an artifact:\n{}",
        bad.join("\n")
    );
}

/// The names `./dev` refuses to compile beside, from the launcher itself: the one list.
fn launcher_names() -> Vec<String> {
    let dev = std::fs::read_to_string(repo().join("dev")).unwrap();
    let line = dev
        .lines()
        .find_map(|l| l.strip_prefix("publishing_secrets='"))
        .expect("the launcher's list");
    line.trim_end_matches('\'').split(' ').map(str::to_string).collect()
}

/// For every step of `steps` that gets a publishing secret in its environment: the names it has there, and whether the step only runs what
/// this file knows. `inputs` are the inputs of the surrounding action that carry such a secret, `outer` the names the job gives every step.
fn secret_names(steps: &[Yaml], inputs: &BTreeSet<String>, outer: &BTreeSet<String>, out: &mut Vec<(BTreeSet<String>, bool)>) {
    for s in steps {
        let mut names = outer.clone();
        names.extend(env_names(&s["env"], inputs));
        if !names.is_empty() && s["run"].as_str().is_some() {
            out.push((names.clone(), step_problems(s, 0).is_empty()));
        }
        let Some(action) = s["uses"].as_str().filter(|u| u.starts_with('.')).and_then(local_action) else {
            continue;
        };
        let given: BTreeSet<String> = env_names(&s["with"], inputs);
        let doc = &YamlLoader::load_from_str(&action).unwrap()[0];
        secret_names(doc["runs"]["steps"].as_vec().unwrap(), &given, &names, out);
    }
}

/// The keys of an `env` or `with` map whose value carries a publishing secret.
fn env_names(map: &Yaml, inputs: &BTreeSet<String>) -> BTreeSet<String> {
    let Some(h) = map.as_hash() else {
        return BTreeSet::new();
    };
    h.iter()
        .filter(|(_, v)| {
            let v = v.as_str().unwrap_or_default();
            let word = |i: &String| {
                v.split(|c: char| !(c.is_ascii_alphanumeric() || "._-".contains(c)))
                    .any(|w| w == format!("inputs.{i}"))
            };
            !publishing(v).is_empty() || inputs.iter().any(word)
        })
        .filter_map(|(k, _)| k.as_str().map(str::to_string))
        .collect()
}

/// Every set of names a publishing secret has in one step of a workflow: `(workflow, names, the step runs only known commands)`.
fn secret_steps() -> Vec<(String, BTreeSet<String>, bool)> {
    let mut out = Vec::new();
    for (name, yml) in workflows() {
        let doc = &YamlLoader::load_from_str(&yml).unwrap()[0];
        let none = BTreeSet::new();
        for (_, job) in doc["jobs"].as_hash().unwrap() {
            let mut outer = env_names(&doc["env"], &none);
            outer.extend(env_names(&job["env"], &none));
            let mut found = Vec::new();
            secret_names(job["steps"].as_vec().map_or(&[], Vec::as_slice), &none, &outer, &mut found);
            out.extend(found.into_iter().map(|(n, quiet)| (name.clone(), n, quiet)));
        }
    }
    out
}

/// `./dev` cannot see where a value comes from, only its name. So a publishing secret has a name the launcher knows, or its step runs only
/// commands that compile nothing (`publish.mjs` takes the release token as GITEA_TOKEN).
#[test]
fn the_launcher_knows_every_name_a_publishing_secret_has_beside_code_that_may_compile() {
    let known = launcher_names();
    let steps = secret_steps();
    assert!(
        steps.len() > 5,
        "only {} steps with a secret found: the scan is broken",
        steps.len()
    );
    let bad: Vec<_> = steps
        .iter()
        .filter(|(_, n, quiet)| !quiet && !n.iter().any(|x| known.contains(x)))
        .collect();
    assert!(bad.is_empty(), "add the name to `publishing_secrets` in ./dev: {bad:?}");
}

/// The launcher itself, on a tag, with a stand-in cargo, beside the names each workflow gives its secrets: it compiles nothing. On
/// 2026-12-20 publish.yml's last step was the first one to start `./dev` on a tag, so the tool would have been compiled beside the password.
#[cfg(unix)]
#[test]
fn on_a_tag_the_launcher_compiles_nothing_beside_any_workflows_secret() {
    use super::wrapper::{Fixture, fake_rustc, run_wrapper_with_cargo};
    let known = launcher_names();
    let mut sets: BTreeMap<BTreeSet<String>, String> = known.iter().map(|n| (BTreeSet::from([n.clone()]), "./dev".to_string())).collect();
    for (workflow, names, _) in secret_steps() {
        let names: BTreeSet<String> = names.into_iter().filter(|n| known.contains(n)).collect();
        if !names.is_empty() {
            sets.insert(names, workflow);
        }
    }
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let run = |names: &BTreeSet<String>, fresh: bool| {
        let mut env = vec![
            ("RUSTC", rustc.clone()),
            ("GITHUB_ACTIONS", "true".to_string()),
            ("GITHUB_REF", "refs/tags/v9.9.9".to_string()),
            ("PADDOCK_DEV_DOWNLOAD", "0".to_string()),
        ];
        if fresh {
            env.push(("PADDOCK_DEV_FRESH", "1".to_string()));
        }
        env.extend(names.iter().map(|n| (n.as_str(), "dummy-value".to_string())));
        run_wrapper_with_cargo(&f, &scratch.path().join("home"), &env, |c| c.stderr("CARGO RAN").exit(101))
    };
    for (names, workflow) in &sets {
        for fresh in [false, true] {
            let (code, _, err) = run(names, fresh);
            let first = known.iter().find(|n| names.contains(*n)).unwrap();
            assert!(
                code != 0 && err.contains(&format!("beside {first}:")) && err.contains("--print-binary"),
                "{workflow}: {names:?}: {err}"
            );
            assert!(
                !err.contains("CARGO RAN") && !err.contains("dummy-value"),
                "{workflow}: {names:?}: {err}"
            );
        }
    }
    // Control: the same runs without a secret do reach cargo, so the stand-in would have been seen. An empty value is no secret.
    for fresh in [false, true] {
        assert!(run(&BTreeSet::new(), fresh).2.contains("CARGO RAN"));
    }
}

#[test]
fn the_control_goes_red_on_the_real_workflows_with_one_thing_put_back() {
    let all: BTreeMap<String, String> = workflows().into_iter().collect();
    let publish = "\"$DEV_BINARY\" packages publish --publish";
    let cases = [
        // The fault itself: the step with the password is the one that starts `./dev`.
        ("publish.yml", publish, "./dev packages publish --publish", "./dev packages publish"),
        (
            "publish.yml",
            publish,
            "npm ci && \"$DEV_BINARY\" packages publish --publish",
            "npm ci",
        ),
        (
            "publish.yml",
            publish,
            "cargo build\n          \"$DEV_BINARY\" packages publish --publish",
            "cargo build",
        ),
        // Not only known bad words: anything that is not named here.
        ("publish.yml", publish, "python3 -m something", "python3 -m something"),
        // The image job with its tag back in place of the digest.
        ("ci-image.yml", "ubuntu@sha256:", "ubuntu:act-latest # ", "an image of others"),
        ("publish.yml", publish, "x=$(env -i npx tool)", "env -i npx tool"),
        ("debrief.yml", "cat artifacts/latest.json", "npx --yes tool", "npx --yes"),
        (
            "debrief.yml",
            "cat artifacts/latest.json",
            "node ../../app/x.mjs",
            "node ../../app/x.mjs",
        ),
        // A fallback install, and what stands behind it on the same line.
        (
            "debrief.yml",
            "cat artifacts/latest.json",
            "command -v t >/dev/null || cargo install t && npm ci",
            "npm ci",
        ),
        (
            "debrief.yml",
            "cat artifacts/latest.json",
            "command -v t >/dev/null || cargo install t",
            "cargo install t",
        ),
        (
            "shell-demo-release.yml",
            "ls -la release",
            "(cd ui; npm --silent install x)",
            "npm --silent install",
        ),
        (
            "shell-demo-release.yml",
            "ls -la release",
            "find . -name x -exec npx y {} +",
            "npx y",
        ),
    ];
    for (file, from, to, said) in cases {
        let yml = &all[file];
        assert!(yml.contains(from), "{file}: the control's text is gone: {from}");
        let found = problems(&yml.replacen(from, to, 1));
        assert!(found.iter().any(|(_, p)| p.contains(said)), "{file}: {to}: {found:?}");
    }
    for file in [
        "publish.yml",
        "debrief.yml",
        "app-release.yml",
        "shell-demo-release.yml",
        "workbench-demo-release.yml",
        "throttle-release.yml",
    ] {
        // Putting the token back on disk is seen.
        let without = all[file].replace("persist-credentials: false", "persist-credentials: true");
        assert!(problems(&without).iter().any(|(_, p)| p.contains("git token")), "{file}");
    }
}

#[test]
fn the_control_counts_a_new_secret_a_new_action_and_a_local_action_that_compiles() {
    let job = |head: &str, step: &str| problems(&format!("jobs:\n  a:\n{head}    steps:\n      - {step}\n")).len();
    let env = |s: &str| format!("    env:\n      T: ${{{{ secrets.{s} }}}}\n");
    for secret in ["RELEASE_TOKEN", "PADDOCK_TAURI_SIGNING_PRIVATE_KEY", "SOMETHING_NEW"] {
        assert_eq!(job(&env(secret), "run: npm ci"), 1, "{secret}");
    }
    for (secret, _) in CANNOT_PUBLISH {
        assert_eq!(job(&env(secret), "run: npm ci"), 0, "{secret}");
    }
    let write = "    permissions:\n      contents: write\n";
    for bad in [
        "uses: someone/new@v1",
        "uses: ./.gitea/actions/setup-rust",
        "uses: ./.paddock/.gitea/actions/build-jobs",
        "uses: ./.gitea/actions/not-there",
        "run: \"$X\"",
    ] {
        assert_eq!(job(write, bad), 1, "{bad}");
        assert_eq!(job("    permissions:\n      contents: read\n", bad), 0, "{bad}");
    }
    for (image, n) in [
        ("someone/image:latest", 1),
        ("someone/image:latest@sha256:0a1b", 0),
        (&format!("{}paddock-ci:v3", our_images()), 0),
    ] {
        for container in [
            format!("    container: {image}\n"),
            format!("    container:\n      image: {image}\n"),
        ] {
            assert_eq!(job(&format!("{write}{container}"), "run: ls"), n, "{container}");
        }
    }
    for good in [
        "uses: ./.gitea/actions/publish-release",
        "run: echo npm ci",
        "run: \"node conformance/release/publish.mjs --tag x\"",
    ] {
        assert_eq!(job(write, good), 0, "{good}");
    }
}
