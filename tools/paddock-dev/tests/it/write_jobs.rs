//! A job that names a write permission or a secret that can publish runs no foreign code beside it: it installs nothing, compiles nothing, starts
//! only commands this file knows, and its checkout leaves no git token on disk. Read from the parsed workflows and the parsed shell (ER-42), the
//! local actions such a job uses included. What is not known counts as a problem: a new secret can publish until conformance/ci/cannot-publish.json says why not, a
//! new command or action is foreign until it is named here.
//! The trigger, 2026-12-20: publish.yml ran `npm ci`, the Angular build and cargo's verify build in the job with the registry password and
//! a git token that may push, and debrief.yml ran `npm ci` and an unpinned `npx --yes` in its release job. One bad package could have
//! pushed to the repository or published one.
//! Not read: a job without a `permissions` block (`job_permissions.rs` holds that there is none), and what a script of conformance/ does inside,
//! an image a caller names (`${{ }}`), and that a downloaded artifact can replace a script: `UNPACKING` in `workflow_steps.rs` lists those places.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::workflow_steps::workflows;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;
use tree_sitter::{Node, Parser};
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

/// The secrets that publish nothing, and why: the one list, which conformance/ci/request-tag.mjs reads too. Every other secret can.
static CANNOT_PUBLISH: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let list: serde_json::Value = serde_json::from_str(&file("conformance/ci/cannot-publish.json")).unwrap();
    serde_json::from_value(list["secrets"].clone()).unwrap()
});

/// Actions of others that bring files or log in and run nothing of this repository or of a package. Each has a case in publishing-jobs.json, which
/// conformance/ci/request-tag.mjs is held to as well.
const SAFE_ACTIONS: [&str; 8] = [
    "actions/checkout@",
    "actions/setup-node@",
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

/// The places that are open (decision 829 of 2026-12-20): file, job, why, and what closes it. What each
/// holds is in [`OPEN_LIST`]. A sixth place is a new decision.
const OPEN: [(&str, &str, &str, &str); 5] = [
    (
        "app-release.yml",
        "bundle",
        "on a tag the step that installs packages and runs `tauri build` gets the updater's key",
        "the signing job of its own (decision 819 of 2026-12-20)",
    ),
    (
        "app-release.yml",
        "release",
        "setup-rust, and git-cliff is compiled when the image lacks it; the token is in a later step",
        "the signing job of its own, which rewrites this job",
    ),
    (
        "ci.yml",
        "dev-tool-prebuild",
        "builds ./dev on the Windows machine; the token is in a later step",
        "an upload job of its own (after this branch)",
    ),
    (
        "debrief.yml",
        "bundle",
        "as in app-release.yml",
        "the signing job of its own (decision 819 of 2026-12-20)",
    ),
    (
        "publish.yml",
        "publish",
        "a step without a secret builds ./dev, which then gets the password: its own dependencies are trusted with it",
        "nothing: this is the design",
    ),
];

/// Every problem of those places, one `file job: problem` a line. Compared by its text, so another command in the place of a listed one is red,
/// and every new or changed line shows in the diff. Before them, one `holds file job: right` for every publishing secret and write permission the
/// place has, no more and no fewer. The places and what they hold are compared with the merge base and never grow; a problem's line may be new.
const OPEN_LIST: &str = "tools/paddock-dev/tests/it/write_jobs_open.txt";

fn file(path: &str) -> String {
    std::fs::read_to_string(repo().join(path)).unwrap()
}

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

/// The secrets a text names that can publish. All of them at once (`toJSON(secrets)`) or a computed name (`secrets[matrix.key]`) counts as one.
/// The same definition is `publishing` in conformance/ci/request-tag.mjs.
fn publishing(text: &str) -> BTreeSet<String> {
    // Expressions do not know upper from lower case.
    let lower = text.to_ascii_lowercase();
    let name = |at: usize| {
        let r = text[at + "secrets.".len()..].chars();
        r.take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>()
    };
    let mut out: BTreeSet<String> = lower.match_indices("secrets.").map(|(at, _)| name(at)).collect();
    for expression in lower.split("${{").skip(1).map(|e| e.split("}}").next().unwrap()) {
        let words = expression.match_indices("secrets").filter(|(at, _)| {
            let before = expression[..*at].chars().next_back();
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !expression[at + 7..].starts_with('.')
        });
        out.extend(words.map(|_| "every secret, or one by a computed name".to_string()));
    }
    out.retain(|s| !CANNOT_PUBLISH.contains_key(s));
    out
}

/// Whether a job can write or publish: it names a write permission or such a secret, in its own text or in the workflow's `env`.
fn can_publish(doc: &Yaml, job: &Yaml) -> bool {
    let granted = if job["permissions"].is_badvalue() {
        &doc["permissions"]
    } else {
        &job["permissions"]
    };
    let inherits = job["secrets"].as_str() == Some("inherit");
    text(granted).contains("write") || inherits || !publishing(&text(job)).is_empty() || !publishing(&text(&doc["env"])).is_empty()
}

/// Every `command` of a script with its words, the functions the script defines, and the values of its plain assignments.
#[derive(Default)]
struct Script {
    /// The words, and whether a `cd` before or after it may have moved the command to another folder.
    commands: Vec<(Vec<String>, bool)>,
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
        let (inside, after) = rest[at + 3..].split_once("}}").unwrap_or((&rest[at + 3..], ""));
        plain.push_str(if inside.trim() == "github.action_path" {
            "ACTION_PATH"
        } else {
            "EXPRESSION"
        });
        rest = after;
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

/// Whether the script, or a `( )` or `$( )` around `n`, has a `cd`. One inside another such pair moves only that one.
fn moved(n: Node, src: &str) -> bool {
    const SCOPES: [&str; 2] = ["subshell", "command_substitution"];
    fn has_cd(n: Node, src: &str) -> bool {
        let mut c = n.walk();
        n.kind() == "command" && n.child_by_field_name("name").is_some_and(|w| &src[w.byte_range()] == "cd")
            || n.children(&mut c)
                .any(|child| !SCOPES.contains(&child.kind()) && has_cd(child, src))
    }
    std::iter::successors(Some(n), |n| n.parent()).any(|s| (SCOPES.contains(&s.kind()) || s.parent().is_none()) && has_cd(s, src))
}

fn visit(n: Node, src: &str, out: &mut Script) {
    let of = |n: Node| src[n.byte_range()].trim_matches(['"', '\'']).to_string();
    match n.kind() {
        "command" => {
            let mut c = n.walk();
            let mut words: Vec<String> = n.child_by_field_name("name").map(of).into_iter().collect();
            words.extend(n.children_by_field_name("argument", &mut c).map(of));
            out.commands.push((words, moved(n, src)));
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

/// Whether `word`, read from `folder`, names a script of this repository that loads nothing but Node and itself. Only the checkout's root, the
/// `.paddock` checkout and the path out of an action lead there: `artifacts/conformance/ci/x.mjs` is someone else's file.
fn ours(word: &str, folder: Option<&str>, values: &BTreeMap<String, String>) -> bool {
    let mut w = word.to_string();
    for _ in 0..3 {
        for (k, v) in values {
            w = w.replace(&format!("${{{k}}}"), v).replace(&format!("${k}"), v);
        }
    }
    let path = match (w.strip_prefix("ACTION_PATH/../../../"), folder) {
        (Some(p), _) => p.to_string(),
        (None, Some(folder)) => format!("{folder}/{w}"),
        (None, None) => return false,
    };
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." if parts.pop().is_none() => return false,
            ".." => {}
            p => parts.push(p),
        }
    }
    let path = parts.join("/");
    let path = path.strip_prefix(".paddock/").unwrap_or(&path);
    let known = ["conformance/ci/", "conformance/release/", "scripts/demo-release."];
    !w.starts_with('/') && !path.contains('$') && known.iter().any(|k| path.starts_with(k))
}

/// Whether the text of a `node -e` or `-p` loads nothing but `fs` and JSON files.
fn loads_only_data(code: &str) -> bool {
    let mut rest = String::new();
    for (i, part) in code.split("require(").enumerate() {
        let (what, after) = if i == 0 {
            ("", part)
        } else {
            part.split_once(')').unwrap_or((part, ""))
        };
        let what = what.trim_matches(['"', '\'', '\\', ' ']);
        if i > 0 && !["fs", "node:fs"].contains(&what) && !what.ends_with(".json") {
            return false;
        }
        rest.push_str(after);
    }
    !["require", "import", "getBuiltinModule", "binding"]
        .iter()
        .any(|w| rest.contains(w))
}

/// The commands of a script that may run foreign code, each as one line. `folder` is where it starts, `dev_binary` whether `$DEV_BINARY` is the
/// `./dev` an earlier step without a secret has built.
fn foreign(script: &str, folder: Option<&str>, dev_binary: bool) -> Vec<String> {
    let s = read_script(script);
    let mut out: Vec<String> = s
        .unread
        .then(|| "a script the reader does not understand".to_string())
        .into_iter()
        .collect();
    for (words, moved) in &s.commands {
        let folder = folder.filter(|_| !moved);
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
            || name == "node" && ["-p", "-e"].contains(&arg(1)) && loads_only_data(arg(2)) && !w.iter().skip(3).any(|a| a.starts_with('-'))
            || name == "node" && ours(arg(usize::from(arg(1) == "--test") + 1), folder, &s.values)
            || name == "$DEV_BINARY" && dev_binary && !s.values.contains_key("DEV_BINARY")
            // The two modes that compare and upload; `--plan` and `--build` compile.
            || name == "bash" && ours(arg(1), folder, &s.values) && arg(1).ends_with("dev-tool-publish.sh") && ["--upload", "--ci-tier"].contains(&arg(2))
            || name == "bash" && ours(arg(1), folder, &s.values) && arg(1).ends_with("first-release-notes.sh")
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

/// Names that decide which program a later command starts.
const STARTERS: [&str; 4] = ["GITHUB_PATH", "PATH", "NODE_OPTIONS", "BASH_ENV"];

/// Whether a script writes the variable `name`: `name=` as a whole word, for `GITHUB_PATH` any mention.
fn writes(script: &str, name: &str) -> bool {
    script.match_indices(name).any(|(at, _)| {
        let whole = !script[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        whole && (name == "GITHUB_PATH" || script[at + name.len()..].starts_with('='))
    })
}

/// What one step runs that is foreign, every command of a local action included. `above` are the job and the workflow around the step.
fn step_problems(s: &Yaml, above: &[&Yaml], depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let around = || std::iter::once(s).chain(above.iter().copied());
    let setting = |key: &str| {
        let outer = above.iter().map(|y| &y["defaults"]["run"][key]);
        std::iter::once(&s[key]).chain(outer).find_map(Yaml::as_str)
    };
    if let Some(shell) = setting("shell").filter(|x| !["bash", "sh", "cmd"].contains(x)) {
        out.push(format!("a shell of its own: {shell}"));
    }
    for name in STARTERS {
        if around().any(|y| !y["env"][name].is_badvalue()) || s["run"].as_str().is_some_and(|r| writes(r, name)) {
            out.push(format!("sets {name}, which decides what a later command starts"));
        }
    }
    if let Some(uses) = s["uses"].as_str() {
        if uses.starts_with("actions/checkout@") && s["with"]["persist-credentials"].as_bool() != Some(false) {
            out.push("the checkout leaves the job's git token on disk".to_string());
        }
        if uses.starts_with('.') {
            let inner: Option<Vec<String>> = local_action(uses).filter(|_| depth < 4).map(|t| {
                let doc = &YamlLoader::load_from_str(&t).unwrap()[0];
                let steps = doc["runs"]["steps"].as_vec().cloned().unwrap_or_default();
                steps.iter().flat_map(|s| step_problems(s, &[], depth + 1)).collect()
            });
            match inner {
                // The innermost action names the command, so one action on two ways is listed once.
                Some(inner) => out.extend(
                    inner
                        .into_iter()
                        .map(|p| if p.starts_with("./") { p } else { format!("{uses} > {p}") }),
                ),
                None => out.push(format!("{uses} cannot be read")),
            }
        } else if !SAFE_ACTIONS.iter().any(|a| uses.starts_with(a)) {
            out.push(format!("an action this test does not know: {uses}"));
        }
    }
    if let Some(run) = s["run"].as_str() {
        let folder = setting("working-directory").unwrap_or(".");
        let binary = around().find_map(|y| y["env"]["DEV_BINARY"].as_str()) == Some("${{ steps.tool.outputs.binary }}");
        out.extend(
            foreign(run, Some(folder), binary)
                .into_iter()
                .map(|c| format!("foreign code beside the credential: {c}")),
        );
    }
    out
}

/// What a job can write or publish with: the names of its secrets, from its own text or the workflow's `env`, and its write permissions.
fn rights(doc: &Yaml, job: &Yaml) -> BTreeSet<String> {
    let mut out = publishing(&text(job));
    out.extend(publishing(&text(&doc["env"])));
    let granted = if job["permissions"].is_badvalue() {
        &doc["permissions"]
    } else {
        &job["permissions"]
    };
    out.extend(granted.as_str().filter(|g| g.contains("write")).map(str::to_string));
    let written = granted.as_hash().into_iter().flatten().filter(|(_, v)| v.as_str() == Some("write"));
    out.extend(written.map(|(k, _)| format!("{} write", k.as_str().unwrap())));
    out
}

/// The problems of one workflow's jobs that hold a write credential: `(job, problem)`, each once.
fn problems(workflow: &str) -> BTreeSet<(String, String)> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out = BTreeSet::new();
    for (id, job) in doc["jobs"].as_hash().unwrap() {
        let id = id.as_str().unwrap();
        if can_publish(doc, job) {
            if job["secrets"].as_str() == Some("inherit") {
                out.insert((id.to_string(), "hands every secret on (secrets: inherit)".to_string()));
            }
            for (to, value) in job["secrets"].as_hash().into_iter().flatten() {
                // The called workflow reads the harmless name and is taken for harmless.
                let to = to.as_str().unwrap_or_default().to_ascii_uppercase();
                if CANNOT_PUBLISH.contains_key(&to) && !publishing(&text(value)).is_empty() {
                    out.insert((id.to_string(), format!("hands on a publishing secret as {to}")));
                }
            }
            if !publishing(&text(&job["with"])).is_empty() {
                out.insert((id.to_string(), "hands on a publishing secret as an input (with:)".to_string()));
            }
            if let Some(called) = job["uses"].as_str().filter(|u| !u.starts_with("./")) {
                out.insert((id.to_string(), format!("a workflow of others: {called}")));
            }
            let steps = job["steps"].as_vec().map_or(&[][..], Vec::as_slice);
            let found = steps.iter().flat_map(|s| step_problems(s, &[job, doc], 0));
            out.extend(found.map(|p| (id.to_string(), p)));
            let image = job["container"]["image"].as_str().or(job["container"].as_str()).unwrap_or_default();
            if !image.is_empty() && !image.contains("${{") && !image.starts_with(&our_images()) && !image.contains("@sha256:") {
                out.insert((id.to_string(), format!("an image of others under a name that can move: {image}")));
            }
        }
    }
    out
}

/// The entries of the list's text.
fn lines_of(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
    lines.map(str::to_string).collect()
}

/// The lines of the list's text that name a problem, and the ones that name a right.
fn problems_and_rights(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    lines_of(text).into_iter().partition(|l| !l.starts_with("holds "))
}

/// The rights the places of [`OPEN`] have in these workflows, as the list writes them.
fn held_in(all: &BTreeMap<String, String>) -> BTreeSet<String> {
    let each = OPEN.iter().flat_map(|(f, j, _, _)| {
        let doc = &YamlLoader::load_from_str(&all[*f]).unwrap()[0];
        rights(doc, &doc["jobs"][*j])
            .into_iter()
            .map(move |r| format!("holds {f} {j}: {r}"))
    });
    each.collect()
}

/// What differs between the problems found and the ones listed.
fn differences(found: &BTreeSet<String>, listed: &BTreeSet<String>) -> Vec<String> {
    let new = found.difference(listed).map(|l| format!("not listed: {l}"));
    new.chain(listed.difference(found).map(|l| format!("repaired, leaves the list: {l}")))
        .collect()
}

/// A line with its pins taken out: a newer version or digest of the same pinned tool is the same line, the same tool without its pin is not.
fn without_pins(line: &str) -> String {
    static PIN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(@|--version[ =])v?\d+\.\d+\.\d+(-[\w.]+)?|@(sha256:[0-9a-f]{64}|[0-9a-f]{40})\b").unwrap());
    PIN.replace_all(line, "@PINNED").into_owned()
}

fn found_in<'a>(workflows: impl IntoIterator<Item = (&'a String, &'a String)>) -> BTreeSet<String> {
    let each = workflows.into_iter().map(|(name, yml)| (name, problems(yml)));
    each.flat_map(|(name, found)| found.into_iter().map(move |(job, p)| without_pins(&format!("{name} {job}: {p}"))))
        .collect()
}

#[test]
fn a_job_that_can_write_installs_and_compiles_nothing() {
    let all: BTreeMap<String, String> = workflows().into_iter().collect();
    let (listed, rights) = problems_and_rights(&file(OPEN_LIST));
    let bad = differences(&held_in(&all), &rights);
    assert!(
        bad.is_empty(),
        "an open place holds what decision 829 gave it, nothing else:\n{}",
        bad.join("\n")
    );
    let bad = differences(&found_in(&all), &listed);
    assert!(
        bad.is_empty(),
        "build in a job without the credential and hand the files over as an artifact:\n{}",
        bad.join("\n")
    );
    let places: BTreeSet<String> = OPEN.iter().map(|(f, j, _, _)| format!("{f} {j}")).collect();
    let of_lines: BTreeSet<String> = listed.iter().map(|l| l.split(": ").next().unwrap().to_string()).collect();
    assert_eq!(of_lines, places, "the list holds these five places and no other");
}

/// One command less and a worse one instead: the number is the same, the list is not.
#[test]
fn another_command_in_the_place_of_a_listed_one_is_red() {
    let all: BTreeMap<String, String> = workflows().into_iter().collect();
    let (name, from) = ("app-release.yml".to_string(), "cargo install git-cliff --locked");
    let was = found_in([(&name, &all[&name])]);
    let now = found_in([(&name, &all[&name].replace(from, "npx someone-else"))]);
    assert_eq!(was.len(), now.len());
    let said = differences(&now, &was);
    assert!(
        said.len() == 2 && said[0].ends_with("npx someone-else") && said[1].ends_with(from),
        "{said:?}"
    );
}

#[test]
fn a_newer_pin_is_the_same_line_and_a_missing_pin_or_another_tool_is_not() {
    let same = |a: &str, b: &str| without_pins(a) == without_pins(b);
    let (one, two) = ("a".repeat(40), "b".repeat(40));
    assert!(same("npx tool@1.2.3 x", "npx tool@1.2.4-rc.1 x"));
    assert!(same("cargo install t --version 1.2.3", "cargo install t --version 2.0.0"));
    assert!(same(&format!("uses: o/a@{one}"), &format!("uses: o/a@{two}")));
    for other in ["npx tool x", "npx tool@latest x", "npx other@1.2.3 x", "npx tool@1.2.3 y"] {
        assert!(!same("npx tool@1.2.3 x", other), "{other}");
    }
    assert!(!same("curl 1.2.3.4/x", "curl 1.2.3.5/x"));
}

/// What may not grow: the places a list's text names, `file job` each once, and what they hold, `contents` as the two rights Gitea reads in it.
fn never_grows(text: &str) -> Vec<String> {
    let (problems, rights) = problems_and_rights(text);
    let places: BTreeSet<String> = problems.iter().map(|l| l.split(": ").next().unwrap().to_string()).collect();
    let parts = rights.into_iter().flat_map(|r| match r.strip_suffix(": contents write") {
        Some(place) => vec![format!("{place}: code write"), format!("{place}: releases write")],
        None => vec![r],
    });
    places.into_iter().chain(parts).collect()
}

/// `contents` stands for `code` and `releases`: a place that keeps one of the two holds less.
#[test]
fn a_part_of_a_right_is_no_new_right() {
    let of = |right: &str| never_grows(&format!("holds a.yml b: {right}\n"));
    let grown = |from: &str, to: &str| of(to).into_iter().filter(|r| !of(from).contains(r)).count();
    assert_eq!(grown("contents write", "releases write"), 0);
    assert_eq!(grown("releases write", "contents write"), 1);
    assert_eq!(grown("releases write", "code write"), 1);
    assert_eq!(grown("releases write", "packages write"), 1);
}

/// The places against the merge base, with the function every shrink-only list uses. Without a merge base (CI's shallow checkout) it is recorded as
/// not measured; the push and member gates have one.
#[test]
fn the_open_places_never_grow_and_a_listed_line_may() {
    use paddock_dev::check::baseline::{Growth, growth};
    let root = repo();
    let base = super::check::live_base(&root);
    let added = |list: &str| {
        growth(
            &root,
            &base,
            OPEN_LIST,
            &never_grows(list),
            &|t| Some(never_grows(t)),
            &String::clone,
            None,
        )
    };
    let list = file(OPEN_LIST);
    let (commit, fresh) = match added(&list) {
        Growth::Added { base, fresh, .. } => (base, fresh),
        Growth::Unmeasured(why) => {
            paddock_testkit::not_measured!(&format!("the list of open places is not compared: {}", why.reason()));
        }
    };
    // The change that brings the list has nothing to compare with: its places are then the ones OPEN names, which the first test holds it to.
    let before = paddock_dev::git::Git::new(&root)
        .text(&["ls-tree", "--name-only", &commit, OPEN_LIST])
        .unwrap();
    if !before.trim().is_empty() {
        assert!(
            fresh.is_empty(),
            "a new place, or a new right of one, is a new decision: {}",
            fresh.join(", ")
        );
    }
    // Controls: a sixth place is seen, a new line of a listed place is not.
    let with = |line: &str| match added(&format!("{list}{line}\n")) {
        Growth::Added { fresh: now, .. } => now.into_iter().filter(|p| !fresh.contains(p)).collect::<Vec<_>>(),
        Growth::Unmeasured(why) => panic!("{}", why.reason()),
    };
    assert_eq!(with("x.yml y: z"), ["x.yml y"]);
    assert_eq!(with("app-release.yml bundle: a new command"), [""; 0]);
    let stronger = "holds app-release.yml bundle: RELEASE_TOKEN";
    assert_eq!(with(stronger), [stronger]);
}

/// A listed place gets a stronger secret or permission, on every way it can come; and one it no longer has leaves the list.
#[test]
fn an_open_place_holds_exactly_what_is_listed() {
    let all: BTreeMap<String, String> = workflows().into_iter().collect();
    let (_, listed) = problems_and_rights(&file(OPEN_LIST));
    let with = |from: &str, to: &str| {
        let mut all = all.clone();
        let yml = all.get_mut("app-release.yml").unwrap();
        *yml = yml.replace("\r\n", "\n");
        assert!(yml.contains(from), "the control's text is gone: {from}");
        *yml = yml.replace(from, to);
        differences(&held_in(&all), &listed)
    };
    let bundle = "\n  bundle:\n";
    let token = "${{ secrets.RELEASE_TOKEN }}";
    for (to, right) in [
        (format!("{bundle}    x-env: {{ T: '{token}' }}\n"), "RELEASE_TOKEN"),
        (format!("{bundle}    permissions: {{ contents: write }}\n"), "contents write"),
        (format!("{bundle}    permissions: write-all\n"), "write-all"),
    ] {
        assert_eq!(with(bundle, &to), [format!("not listed: holds app-release.yml bundle: {right}")]);
    }
    let in_workflow = with("\nenv:\n", &format!("\nenv:\n  T: {token}\n"));
    assert_eq!(in_workflow, ["not listed: holds app-release.yml bundle: RELEASE_TOKEN"]);
    let gone = with("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "vars.NOTHING");
    assert_eq!(
        gone,
        ["repaired, leaves the list: holds app-release.yml bundle: TAURI_SIGNING_PRIVATE_KEY_PASSWORD"]
    );
}

/// A new command in a listed place: red while the list lacks its line, green with it.
#[test]
fn a_new_command_is_red_until_its_line_is_in_the_list() {
    let all: BTreeMap<String, String> = workflows().into_iter().collect();
    let name = "app-release.yml".to_string();
    let was = found_in([(&name, &all[&name])]);
    let from = "cargo install git-cliff --locked";
    let now = found_in([(&name, &all[&name].replace(from, &format!("{from}; npx new-one")))]);
    let said = differences(&now, &was);
    assert!(
        said.len() == 1 && said[0].starts_with("not listed: ") && said[0].ends_with("npx new-one"),
        "{said:?}"
    );
    let mut listed = was.clone();
    listed.extend(now.difference(&was).cloned());
    assert!(differences(&now, &listed).is_empty());
}

/// The definition is written twice, here and in conformance/ci/request-tag.mjs; both are held to these cases.
#[test]
fn a_job_that_can_publish_is_the_same_here_and_in_the_tag_request() {
    let cases: serde_json::Value = serde_json::from_str(&file("conformance/test/fixtures/publishing-jobs.json")).unwrap();
    let cases = cases["cases"].as_array().unwrap();
    assert!(cases.len() > 10);
    for c in cases {
        let doc = &YamlLoader::load_from_str(c["workflow"].as_str().unwrap()).unwrap()[0];
        assert_eq!(
            can_publish(doc, &doc["jobs"]["a"]),
            c["publishes"].as_bool().unwrap(),
            "{}",
            c["why"]
        );
    }
}

/// The actions both sides must judge alike: each safe one has a case, and what unpacks is refused here or by `workflow_steps`.
#[test]
fn an_action_that_unpacks_is_the_same_here_and_in_the_tag_request() {
    let cases: serde_json::Value = serde_json::from_str(&file("conformance/test/fixtures/publishing-jobs.json")).unwrap();
    let cases: Vec<(&str, bool)> = cases["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["uses"].as_str().unwrap(), c["unpacks"].as_bool().unwrap()))
        .collect();
    for (uses, unpacks) in &cases {
        let step = format!("- uses: {uses}\n  with:\n    persist-credentials: false\n");
        let refused = !step_problems(&YamlLoader::load_from_str(&step).unwrap()[0][0], &[], 0).is_empty();
        let job = format!("jobs:\n  a:\n    steps:\n      - uses: {uses}\n");
        assert_eq!(refused || super::workflow_steps::unpacking_downloads(&job) > 0, *unpacks, "{uses}");
    }
    for safe in SAFE_ACTIONS {
        assert!(cases.iter().any(|(uses, _)| uses.starts_with(safe)), "{safe} has no case");
    }
}

#[test]
fn a_harmless_name_never_carries_a_publishing_secret_to_another_workflow() {
    let call = |value: &str| {
        problems(&format!(
            "jobs:\n  a:\n    uses: ./.gitea/workflows/b.yml\n    secrets:\n      BUILD_INPUTS_TOKEN: ${{{{ {value} }}}}\n"
        ))
    };
    assert_eq!(call("secrets.RELEASE_TOKEN").len(), 1);
    assert!(call("secrets.BUILD_INPUTS_TOKEN").is_empty());
    // As an input, under any name: an input says nothing of what it carries.
    let input = "jobs:\n  a:\n    uses: ./.gitea/workflows/b.yml\n    with:\n      x: ${{ secrets.RELEASE_TOKEN }}\n";
    assert!(problems(input).iter().any(|(_, p)| p.contains("with:")));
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
fn secret_names(
    steps: &[Yaml],
    above: &[&Yaml],
    inputs: &BTreeSet<String>,
    outer: &BTreeSet<String>,
    out: &mut Vec<(BTreeSet<String>, bool)>,
) {
    for s in steps {
        let mut names = outer.clone();
        names.extend(env_names(&s["env"], inputs));
        if !names.is_empty() && s["run"].as_str().is_some() {
            out.push((names.clone(), step_problems(s, above, 0).is_empty()));
        }
        let Some(action) = s["uses"].as_str().filter(|u| u.starts_with('.')).and_then(local_action) else {
            continue;
        };
        let given: BTreeSet<String> = env_names(&s["with"], inputs);
        let doc = &YamlLoader::load_from_str(&action).unwrap()[0];
        secret_names(doc["runs"]["steps"].as_vec().unwrap(), &[], &given, &names, out);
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
            secret_names(
                job["steps"].as_vec().map_or(&[], Vec::as_slice),
                &[job, doc],
                &none,
                &outer,
                &mut found,
            );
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
        // The same words, another program.
        (
            "publish.yml",
            publish,
            "DEV_BINARY=ui/x; \"$DEV_BINARY\" packages",
            "$DEV_BINARY packages",
        ),
        (
            "publish.yml",
            "steps.tool.outputs.binary }}\n",
            "steps.other.outputs.binary }}\n",
            "$DEV_BINARY packages",
        ),
        ("publish.yml", publish, "node ui/dist/packed/conformance/ci/x.mjs", "node ui/dist"),
        (
            "publish.yml",
            publish,
            "cd ui/dist && node conformance/ci/x.mjs",
            "node conformance/ci",
        ),
        (
            "publish.yml",
            publish,
            "(cd ui/dist; node conformance/ci/y.mjs)",
            "node conformance/ci",
        ),
        ("publish.yml", publish, "node /tmp/conformance/ci/x.mjs", "node /tmp"),
        ("publish.yml", publish, "node -e 'require(\"./x.mjs\")'", "node -e"),
        ("publish.yml", publish, "node -p 'import(\"x\")'", "node -p"),
        ("publish.yml", publish, "node -e 1 -r ./x.cjs", "node -e"),
        ("publish.yml", publish, "echo ui/bin >> \"$GITHUB_PATH\"", "sets GITHUB_PATH"),
        ("publish.yml", publish, "PATH=ui/bin:$PATH", "sets PATH"),
        (
            "publish.yml",
            publish,
            "echo NODE_OPTIONS=-r./x >> \"$GITHUB_ENV\"",
            "sets NODE_OPTIONS",
        ),
        (
            "publish.yml",
            "          DEV_BINARY:",
            "          BASH_ENV: ui/x\n          DEV_BINARY:",
            "sets BASH_ENV",
        ),
        (
            "publish.yml",
            "    needs: [gates]\n",
            "    needs: [gates]\n    defaults: { run: { shell: 'ui/x {0}' } }\n",
            "a shell of its own",
        ),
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
    for secret in CANNOT_PUBLISH.keys() {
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
        assert!(job(write, bad) > 0, "{bad}");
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
        "run: \"(cd release && ls); node conformance/release/publish.mjs --tag x\"",
        "run: \"node .paddock/conformance/release/publish.mjs --tag x\"",
        "run: \"node -p \\\"require('./x.json').version\\\"\"",
    ] {
        assert_eq!(job(write, good), 0, "{good}");
    }
}
