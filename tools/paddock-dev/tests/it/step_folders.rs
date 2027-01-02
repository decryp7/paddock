//! Does a step's command find the files that it names? A command works only from the folder that it is written for: in a job whose steps start in
//! `crates`, `node conformance/ci/x.mjs` finds nothing. A test that looks for the command's text sees that it stands there, not that it
//! can't run.
//!
//! Every workflow and shared action is read. The folder is the step's `working-directory`, else the job's default, else the workflow's, else the
//! root, and then follows each `cd`. Each word that looks like a path is looked for from there, among the files git knows. One that isn't there but
//! somewhere else in the repository is a finding.
//!
//! Not checked, and counted as that: a path with a variable or a pattern in it, one that git knows nowhere (made in the run, or misspelled), and
//! every path in a folder this test can't work out. Not seen at all: the body of a shell function, and a bare name such as `package.json`, unless a
//! shell or `node` is to run it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{actions, parse, root, workflows};
use paddock_dev::gates::shell::{self, expand_vars};
use paddock_dev::repo_model::ci::words;
use std::collections::{BTreeMap, BTreeSet};
use yaml_rust2::Yaml;

/// The checkout's own folder, written in front of a path that is given from there whatever folder the command runs in.
const ROOT: &str = "/@root";

/// How a path of the machine begins that is none of the repository.
const MACHINES: [&str; 4] = ["$RUNNER_TEMP", "${RUNNER_TEMP", "$HOME", "${HOME"];

/// The files git knows.
struct Tree {
    files: BTreeSet<String>,
    folders: BTreeSet<String>,
}

impl Tree {
    fn of(files: impl IntoIterator<Item = String>) -> Tree {
        let files: BTreeSet<String> = files.into_iter().collect();
        let above = |f: &String| f.match_indices('/').map(|(n, _)| f[..n].to_string()).collect::<Vec<_>>();
        let folders = files.iter().flat_map(above).collect();
        Tree { files, folders }
    }

    fn has(&self, path: &str) -> bool {
        path.is_empty() || self.files.contains(path) || self.folders.contains(path)
    }

    /// Where else a path stands that isn't where the command looks for it.
    fn elsewhere(&self, path: &str) -> Option<&String> {
        let below = format!("/{path}");
        let all = || self.files.iter().chain(&self.folders);
        let ends = || all().find(|f| path.contains('/') && f.ends_with(&below));
        all().find(|f| *f == path).or_else(ends)
    }
}

/// What the test saw.
#[derive(Default)]
struct Seen {
    found: usize,
    faults: Vec<String>,
    unknown: Vec<String>,
}

/// Where a job's commands look for files: the files, the ways to write the checkout's folder, and the folders below it that hold a checkout of
/// their own (`path: trusted`).
struct Place<'a> {
    tree: &'a Tree,
    spellings: &'a [String],
    checkouts: Vec<String>,
}

impl Place<'_> {
    /// Every way to write the checkout's folder becomes [`ROOT`].
    fn rooted(&self, text: &str) -> String {
        self.spellings.iter().fold(text.to_string(), |t, s| t.replace(s.as_str(), ROOT))
    }

    /// The path in the repository of one in the job's folder: `trusted/dev` is `dev`.
    fn in_repo(&self, path: String) -> String {
        let below = |c: &String| {
            path.strip_prefix(c.as_str())
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let inside = self
            .checkouts
            .iter()
            .find_map(below)
            .map(|rest| rest.trim_start_matches('/').to_string());
        inside.unwrap_or(path)
    }

    /// The step's folder from the root; none when a variable names it or git knows no such folder.
    fn folder(&self, written: &str) -> Option<String> {
        let text = self.rooted(written);
        let path = shell::join("", text.strip_prefix(ROOT).unwrap_or(&text).trim_start_matches('/'))?;
        Some(self.in_repo(path)).filter(|f| self.tree.has(f))
    }
}

/// The spellings of the root that docs/repo-graph.toml declares, and the one that only the action `gitleaks` uses.
fn spellings() -> Vec<String> {
    let declared = paddock_dev::repo_inputs::load(&root()).unwrap().paths.root_spellings;
    let of_the_root = declared.iter().filter(|(from, _)| from.starts_with('$'));
    let all: Vec<String> = of_the_root.map(|(from, _)| from.trim_end_matches('/').to_string()).collect();
    assert!(all.len() > 4, "the declared spellings moved: {all:?}");
    std::iter::once("${GITHUB_WORKSPACE:-.}".to_string()).chain(all).collect()
}

/// The commands inside `$( … )` of a command.
fn inner(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("$(") {
        let body = &rest[start + 2..];
        let mut depth = 1;
        let end = body.char_indices().find(|(_, c)| {
            depth += i32::from(*c == '(') - i32::from(*c == ')');
            depth == 0
        });
        let end = end.map_or(body.len(), |(n, _)| n);
        out.push(&body[..end]);
        rest = &body[end..];
    }
    out
}

/// Judges each path that `script` names, started in `start`.
fn judge(place: &Place, at: &str, script: &str, start: Option<&str>, seen: &mut Seen) {
    let up = "../".repeat(start.map_or(0, |s| s.split('/').filter(|p| !p.is_empty()).count()));
    let script = place
        .rooted(script)
        .lines()
        .map(|l| match l.trim_start().strip_prefix("cd ") {
            Some(to) => format!(
                "cd {}",
                to.replace(&format!("{ROOT}/"), &up)
                    .replace(ROOT, if up.is_empty() { "." } else { &up })
            ),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    for cmd in shell::commands(&script, start.map(String::from)) {
        for code in inner(&cmd.text) {
            judge(place, at, code, cmd.cwd.as_deref(), seen);
        }
        let all = words(&cmd.text);
        let program = all.iter().position(|w| !w.contains('=') && w != "env" && w != "exec").unwrap_or(0);
        if all.get(program).is_some_and(|p| matches!(p.as_str(), "echo" | "printf")) {
            continue;
        }
        let interpreter = all
            .get(program)
            .is_some_and(|p| matches!(p.as_str(), "bash" | "sh" | "node" | "source" | "."));
        for (n, word) in all.iter().enumerate() {
            let word = word.rsplit('=').next().unwrap_or_default();
            let word = word.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['<', '>']);
            let machines = word.starts_with(['/', '~']) && !word.starts_with(ROOT) || MACHINES.iter().any(|m| word.starts_with(m));
            let names_a_project = n > 0 && matches!(all[n - 1].as_str(), "--project" | "--workspace");
            let to_run = interpreter && n == program + 1 && !word.starts_with('-');
            if word.contains("$(")
                || word.contains("://")
                || word.contains(char::is_whitespace)
                || machines
                || names_a_project
                || !(word.contains('/') || to_run)
            {
                continue;
            }
            let (from, path) = match word.strip_prefix(ROOT) {
                Some(path) => (Some(""), path.trim_start_matches('/')),
                None => (cmd.cwd.as_deref(), word),
            };
            let named = format!("{at}: `{word}`");
            let fixed = !path.contains(['$', '*', '{', '[', '\\']);
            match from
                .and_then(|from| shell::join(from, path).map(|p| (from, place.in_repo(p))))
                .filter(|_| fixed)
            {
                None => seen.unknown.push(named),
                Some((_, p)) if place.tree.has(&p) => seen.found += 1,
                Some((from, _)) => match place
                    .tree
                    .elsewhere(path.trim_start_matches("./").trim_start_matches("../").trim_end_matches('/'))
                {
                    Some(there) => seen
                        .faults
                        .push(format!("{named} isn't in the step's folder `{from}`, but {there} exists")),
                    None => seen.unknown.push(named),
                },
            }
        }
    }
}

fn steps(place: &Place, at: &str, steps: &Yaml, env: &[&Yaml], default: &str, seen: &mut Seen) {
    for step in steps.as_vec().into_iter().flatten() {
        let Some(run) = step["run"].as_str() else { continue };
        let name = step["name"].as_str().or(run.lines().next()).unwrap_or_default();
        let given = env.iter().copied().chain([&step["env"]]).filter_map(Yaml::as_hash).flatten();
        let env: BTreeMap<String, String> = given
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), place.rooted(v.as_str()?))))
            .filter(|(_, v)| !v.contains("${{"))
            .collect();
        let start = place.folder(step["working-directory"].as_str().unwrap_or(default));
        judge(place, &format!("{at}, {name:?}"), &expand_vars(run, &env), start.as_deref(), seen);
    }
}

/// What the steps of one workflow name.
fn workflow(tree: &Tree, spellings: &[String], file: &str, text: &str, seen: &mut Seen) {
    let doc = parse(text);
    let default = |y: &Yaml| y["defaults"]["run"]["working-directory"].as_str().map(String::from);
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        let all = job["steps"].as_vec().into_iter().flatten();
        let checkouts = all.filter(|s| s["uses"].as_str().is_some_and(crate::workflow_steps::is_checkout));
        let place = Place {
            tree,
            spellings,
            checkouts: checkouts.filter_map(|s| s["with"]["path"].as_str().map(String::from)).collect(),
        };
        let folder = default(job).or_else(|| default(&doc)).unwrap_or_default();
        let at = format!("{file}, job {}", id.as_str().unwrap_or("?"));
        steps(&place, &at, &job["steps"], &[&doc["env"], &job["env"]], &folder, seen);
    }
}

fn real_tree() -> Tree {
    let out = paddock_proc::command("git")
        .args(["ls-files"])
        .current_dir(root())
        .output()
        .unwrap();
    Tree::of(String::from_utf8(out.stdout).unwrap().lines().map(String::from))
}

#[test]
fn every_path_that_a_step_names_exists_from_the_steps_folder() {
    let (tree, spellings) = (real_tree(), spellings());
    let mut seen = Seen::default();
    for (file, text) in workflows() {
        workflow(&tree, &spellings, &file, &text, &mut seen);
    }
    for (name, action) in actions() {
        // A shared action's step starts at the root, whatever the default of the job that uses it.
        let place = Place {
            tree: &tree,
            spellings: &spellings,
            checkouts: Vec::new(),
        };
        steps(&place, &format!("action {name}"), &action["runs"]["steps"], &[], "", &mut seen);
    }
    println!(
        "{} paths exist from their step's folder; {} NOT checked",
        seen.found,
        seen.unknown.len()
    );
    seen.unknown.iter().for_each(|u| println!("  not checked: {u}"));
    assert!(seen.found > 100, "only {} paths found: the reading is broken", seen.found);
    assert!(seen.faults.is_empty(), "{}", seen.faults.join("\n"));
}

/// The fault that started this test, put back into the real workflow: the step without its folder, in a job that starts in `crates`.
#[test]
fn a_step_of_the_real_workflow_without_its_folder_is_found() {
    let text = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let at = text.find("- name: The tests' browser (Linux)").expect("the step is gone");
    let planted = format!("{}{}", &text[..at], text[at..].replacen("        working-directory: .\n", "", 1));
    let mut seen = Seen::default();
    workflow(&real_tree(), &spellings(), "ci.yml", &planted, &mut seen);
    let named = |path: &str| {
        seen.faults
            .iter()
            .any(|f| f.starts_with("ci.yml, job crate, \"The tests' browser (Linux)\"") && f.contains(path))
    };
    assert!(named("`conformance/ci/install-test-browser.mjs`"), "{:?}", seen.faults);
    assert!(named("`crates/paddock-chromium/src/chromium.toml`"), "{:?}", seen.faults);
    assert_eq!(seen.faults.len(), 2, "{:?}", seen.faults);
}

/// What `run` names in a job that starts in `folder`: `(found, faults, not checked)`.
fn counted(folder: &str, run: &str) -> (usize, usize, usize) {
    let tree = Tree::of(["dev", "ci/x.mjs", "app/src/a.rs", "app/pin.toml"].map(String::from));
    let text = format!(
        "jobs:\n  a:\n    defaults: {{run: {{working-directory: \"{folder}\"}}}}\n    steps:\n      - uses: actions/checkout@1\n        with: {{path: own}}\n      - run: |\n          {run}\n"
    );
    let mut seen = Seen::default();
    workflow(&tree, &spellings(), "w.yml", &text, &mut seen);
    (seen.found, seen.faults.len(), seen.unknown.len())
}

#[test]
fn a_path_is_found_wrong_or_not_known_from_the_folder_it_is_used_in() {
    for (folder, run, want) in [
        ("", "node ci/x.mjs --pin app/pin.toml", (2, 0, 0)),
        ("app", "node ci/x.mjs --pin app/pin.toml", (0, 2, 0)),
        ("app", "node ../ci/x.mjs --pin=pin.toml > src/a.rs", (2, 0, 0)),
        ("", "node ci/x.mjs src/a.rs", (1, 1, 0)),
        ("app", "bash dev plan", (0, 1, 0)),
        ("app", "x=\"$(bash dev plan)\"", (0, 1, 0)),
        ("app", "bash ../dev plan && cd .. && ./dev plan", (2, 0, 0)),
        ("app", "cd \"$GITHUB_WORKSPACE\" && ./dev plan", (1, 0, 0)),
        ("app", "$GITHUB_WORKSPACE/dev plan", (1, 0, 0)),
        ("app", "$GITHUB_WORKSPACE/src/a.rs", (0, 1, 0)),
        ("own/app", "bash ../dev plan; cat src/a.rs", (2, 0, 0)),
        // Not known is never "found".
        ("${{ inputs.x }}", "node ci/x.mjs", (0, 0, 1)),
        ("", "node ci/$NAME.mjs made/in-the-run.txt", (0, 0, 2)),
        // None of ours: a machine's path, a text, an address, a project's name.
        (
            "app",
            "cat /etc/hosts \"$RUNNER_TEMP/a\" https://a.example/ci/x.mjs 2>/dev/null; echo see ci/x.mjs",
            (0, 0, 0),
        ),
        ("app", "../dev ci tests --workspace app/src", (1, 0, 0)),
    ] {
        assert_eq!(counted(folder, run), want, "in {folder:?}: {run}");
    }
}
