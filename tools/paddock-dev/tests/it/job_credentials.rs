//! Who sees a CI job's credentials (ER-54). A job is judged from its first step that runs code of npm packages, also when that step is inside a
//! shared action or a script of [`SCRIPTS`]: an install (with `--ignore-scripts` too: its packages are imported later), `npx`, `yarn`, `pnpm`, `bun`,
//! `ng`, `npm run`, `cargo tauri`, a program from `node_modules/.bin`, a `./dev` command that starts npm itself ([`dev_starts_npm`]), or `node`
//! after a step that brings `node_modules`. A process a package starts lives until the job ends and can read the starting
//! environment of every later step (`/proc/<pid>/environ`), so what counts is the position, not what a later step runs:
//!
//! - no secret is given to the whole job, to that first step or to any step after it;
//! - from that step on, every `run:` step, those inside shared actions too, sets `ACTIONS_RUNTIME_TOKEN: ''` in its `env:`, without an
//!   exception. `unset` and `env -u` clean only the child: the step's shell keeps the runner's value;
//! - every step that makes `./dev` before the first package step has the download credential; without it the tool would be built from source.
//!   A job with legs that may not download gives it on the other legs only;
//! - a shared action this check can't find or read is a finding: nobody would know what it runs.
//!
//! In every job, whatever it runs, the download credential goes only to the steps that fetch something ([`fetches`]), never to the whole job: tests and
//! foreign build scripts must not see it. The first such step fetches the tool and records the answer for the job (`PADDOCK_DEV_JOB_DOWNLOAD`,
//! conformance/ci/dev-tool-cache.sh), so a later `./dev` needs no key.
//!
//! In every workflow, shared action, script of [`SCRIPTS`] and the launcher `dev`: no line writes one of these tokens to `GITHUB_ENV`, no job passes
//! the download credential on under another name, and a compile cache server starts without them (`./dev` itself starts one through
//! `ci_tool::ToolCall`, whose children get no secret). The compile cache's keys are conformance C141's.
//!
//! Not seen: foreign Rust code (build scripts, macros) does not count as package code in any job, so a build may have another credential than the
//! download's beside it; a script outside [`SCRIPTS`], one that another script calls, and what a `.mjs` file starts. Open:
//! - a `uses:` step of somebody else's action after the packages (upload an artifact, save a cache) has the runner's cache token, and a process left
//!   behind can read it there. That token writes this run's artifacts and its branch's cache, no package;
//! - the launcher's own shell holds its keys while cargo builds `./dev` without them; a process of the same user can read them there;
//! - the host's kept folders with `./dev` and the toolchain, which a package of one job can change for the next. Nobody checks the kept tool's
//!   bytes: it is started and says itself which hash it is for (`is_for_hash` in `dev`), and a forged one can say the same. Branch
//!   `fix/kept-tool-not-writable`, before the first release (docs/adr/amendments/0085-2026-12-21-before-the-first-release.md).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::parse;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use yaml_rust2::Yaml;

/// The shared actions that make the job's `./dev` (fetch or build it), all before code of a package or of the app runs.
const TOOL_ACTIONS: [&str; 3] = ["build-jobs", "job-isolation", "setup-rust"];
const DOWNLOAD: &str = "BUILD_INPUTS_TOKEN";
/// The other shared actions that fetch `./dev` or a tool from the package store.
const FETCHING_ACTIONS: [&str; 5] = ["dev-tool-cache", "minisign", "plan", "run-page", "schedule-skip"];
/// The commands that read the package store themselves.
const STORE_READERS: [&str; 2] = ["./dev bundle tools ", "bash conformance/ci/dev-tool-publish.sh --plan"];
/// The one step, by its job and its name, that does something beside its fetch: it makes `./dev` for the legs and says in the same script what
/// came of it.
const FETCHES_AND_SAYS: (&str, &str) = ("dev-tool-prebuild", "Build ./dev for this tree's hash (never fails the job)");
const CACHE_TOKEN: &str = "ACTIONS_RUNTIME_TOKEN";
const TOKENS: [&str; 3] = ["PADDOCK_DEV_TOKEN", DOWNLOAD, CACHE_TOKEN];

/// The jobs known to run package code; each must be judged, or the check no longer sees them (ER-33).
const EXPECTED: [&str; 3] = ["ci.yml app", "ci.yml conformance", "nightly.yml generators"];

/// Findings that are known, `<what closes it> | <file> <job>: <finding>` a line. A line that matches nothing fails, and a finding the merge base's
/// file does not have is red: the list only shrinks.
const OPEN_LIST: &str = "tools/paddock-dev/tests/it/job_credentials_open.txt";

/// The folders whose scripts the workflows run.
const SCRIPTS: [&str; 3] = ["conformance/ci", "scripts", "apps/debrief/scripts/ci"];

/// The shared actions (`.gitea/actions/<name>/action.yml`) and scripts (by their path, as the steps name them) a step can run.
#[derive(Default)]
pub struct Shared {
    actions: BTreeMap<String, Yaml>,
    scripts: BTreeMap<String, String>,
    /// What `./dev ci run <project>` starts, by project: the commands of its contract.
    contracts: BTreeMap<String, String>,
    /// The text of `./dev`, which starts a compile cache server of its own to build itself.
    launcher: String,
}

/// One `run:` step as the job starts it.
struct Leaf<'a> {
    /// The job's own step it belongs to.
    at: usize,
    /// Its name, after the shared actions it is in.
    name: String,
    step: &'a Yaml,
}

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

impl Shared {
    pub fn of_the_tree() -> Shared {
        let mut out = Shared::default();
        let tree = root();
        out.actions = crate::workflow_steps::actions().clone();
        for dir in [tree.clone(), tree.join("apps")] {
            for folder in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if let Ok(text) = std::fs::read_to_string(folder.join("paddock.ci.json")) {
                    let project = folder.file_name().unwrap().to_string_lossy().into_owned();
                    out.contracts.insert(project, commands(&serde_json::from_str(&text).unwrap()));
                }
            }
        }
        for folder in SCRIPTS {
            for file in std::fs::read_dir(root().join(folder)).unwrap().map(|e| e.unwrap().path()) {
                if file.extension().is_some_and(|e| e == "sh") {
                    let name = format!("{folder}/{}", file.file_name().unwrap().to_string_lossy());
                    // An app's steps name its scripts from the app's folder.
                    let name = name.strip_prefix("apps/debrief/").unwrap_or(&name).to_string();
                    out.scripts.insert(name, std::fs::read_to_string(&file).unwrap());
                }
            }
        }
        out.launcher = std::fs::read_to_string(root().join("dev")).unwrap();
        assert!(
            out.actions.len() > 10 && out.scripts.len() > 5 && out.contracts.len() > 8,
            "the shared actions, scripts and contracts moved"
        );
        out
    }

    /// Whether `run` runs code of npm packages, itself or in a shared script it names. `brought`: `node_modules` is there already.
    fn runs_packages(&self, run: &str, brought: bool) -> bool {
        let starts = |code: &str| installs(code, brought) || dev_starts_npm(code, &self.contracts, brought);
        let code = code_of(run);
        let mut named = self.scripts.iter().filter(|(name, _)| code.contains(name.as_str()));
        starts(&code) || named.any(|(_, text)| starts(&code_of(text)))
    }

    /// The `run:` steps of `steps`, those of the shared actions in their place.
    fn leaves<'a>(&'a self, steps: &'a [Yaml]) -> Vec<Leaf<'a>> {
        let inner = |(at, step): (usize, &'a Yaml)| match local_action(step).and_then(|a| Some((a, self.actions.get(a)?))) {
            Some((action, a)) => {
                let inside = self.leaves(list(&a["runs"]["steps"])).into_iter();
                inside
                    .map(|l| Leaf {
                        at,
                        name: format!("{action}: {}", l.name),
                        step: l.step,
                    })
                    .collect()
            }
            None if step["run"].is_badvalue() => Vec::new(),
            None => vec![Leaf {
                at,
                name: step_name(step).to_string(),
                step,
            }],
        };
        steps.iter().enumerate().flat_map(inner).collect()
    }

    /// The steps that use a local action this check can't find or read. Gitea would run it, with whatever is in it.
    fn unread(&self, steps: &[Yaml]) -> Vec<String> {
        let unknown = |a: &str| self.actions.get(a).is_none_or(|a| a["runs"]["steps"].as_vec().is_none());
        let found = steps.iter().filter(|s| local_action(s).is_some_and(unknown));
        found
            .map(|s| {
                format!(
                    "step {:?} uses an action this check can't find or read",
                    s["uses"].as_str().unwrap_or("?")
                )
            })
            .collect()
    }

    /// The steps from the first one that runs package code on.
    fn exposed_steps<'a>(&'a self, steps: &'a [Yaml]) -> Vec<Leaf<'a>> {
        let brings = |step: &Yaml| {
            let action = local_action(step).and_then(|a| self.actions.get(a));
            mentions(&step["with"], "node_modules") || action.is_some_and(|a| mentions(&a["runs"], "node_modules"))
        };
        let first_brought = steps.iter().position(brings);
        let mut brought = false;
        let mut leaves = self.leaves(steps);
        let first = leaves.iter().position(|l| {
            let run = l.step["run"].as_str().unwrap_or_default();
            brought |= first_brought.is_some_and(|n| n < l.at) || code_of(run).contains("node_modules");
            self.runs_packages(run, brought)
        });
        leaves.split_off(first.unwrap_or(leaves.len()))
    }
}

/// What [`problems`] found, and the jobs that run package code.
pub struct Found {
    pub jobs: Vec<String>,
    pub problems: Vec<String>,
}

fn list(node: &Yaml) -> &[Yaml] {
    node.as_vec().map(Vec::as_slice).unwrap_or_default()
}

/// The shared action a step uses.
fn local_action(step: &Yaml) -> Option<&str> {
    paddock_dev::ci_files::action_name(step["uses"].as_str()?)
}

/// Every command of a contract, one per line. A comment (`$comment`) is none.
fn commands(contract: &serde_json::Value) -> String {
    match contract {
        serde_json::Value::String(s) => format!("{s}\n"),
        serde_json::Value::Array(a) => a.iter().map(commands).collect(),
        serde_json::Value::Object(o) => o.iter().filter(|(k, _)| !k.starts_with('$')).map(|(_, v)| commands(v)).collect(),
        _ => String::new(),
    }
}

/// The words of each command in a shell text, without quotes around them. A command about a program starts none and is left out:
/// `command -v npm`, `echo "npm ci ..."`.
fn words_of(code: &str) -> Vec<Vec<String>> {
    // A message may hold a `;` or a bracket of its own; one with a substitution in it is kept, since that runs.
    let message = Regex::new(r#"\b(echo|printf)(\s+)"((?:[^"\\`]|\\.)*)""#).unwrap();
    let without = |m: &regex::Captures| if m[3].contains("$(") { m[0].to_string() } else { m[1].to_string() };
    // node-caches' summary: `npm` is the name of the line here, not a program.
    let code = message.replace_all(code, without).replace(r#"bash "$r" line npm "$NPM_KEY""#, "");
    let about = |words: &Vec<String>| {
        let first: Vec<&str> = words.iter().take(2).map(String::as_str).collect();
        matches!(first[..], ["echo" | "printf" | "which" | "type", ..] | ["command", "-v" | "-V"])
    };
    let commands = code.split(['\n', ';', '&', '|', '(', ')', '`']);
    commands
        .map(|c| c.split_whitespace().map(|w| w.trim_matches(['"', '\'']).to_string()).collect())
        .filter(|words| !about(words))
        .collect()
}

/// The program a word names: its file name, without Windows' endings.
fn program(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
    [".cmd", ".exe", ".ps1"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

/// Whether a `./dev` command in `code` starts npm or programs of its packages: an install, what makes a worktree ready, the generators,
/// and a project's commands when its contract has any. A project that is not written out may be any of them.
fn dev_starts_npm(code: &str, contracts: &BTreeMap<String, String>, brought: bool) -> bool {
    let starts = |rest: &[&str]| match rest {
        ["deps", "install", ..] | ["gen", "check", ..] | ["worktree", "ready" | "add", ..] => true,
        ["ci", "run", project, ..] => contracts.get(*project).is_none_or(|c| installs(&code_of(c), brought)),
        _ => false,
    };
    let of_dev = |words: &Vec<String>| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        (1..words.len()).any(|n| program(words[n - 1]) == "dev" && starts(&words[n..]))
    };
    words_of(code).iter().any(of_dev)
}

/// `run` without its comment lines, each command on one line.
fn code_of(run: &str) -> String {
    let run = run.replace("\r\n", "\n");
    let code: Vec<&str> = run.lines().filter(|l| !l.trim_start().starts_with('#')).collect();
    code.join("\n").replace("\\\n", " ")
}

/// Whether a shell text runs code of npm packages: a package manager in a way that installs them or starts one, or, once `node_modules` is there,
/// `node`.
fn installs(code: &str, brought: bool) -> bool {
    // What npm does without a package's code. Any other word, or an option's value before it, counts.
    const ONLY_READS: [&str; 7] = ["--version", "-v", "config", "view", "ping", "whoami", "help"];
    words_of(code).iter().any(|words| {
        words.iter().enumerate().any(|(n, w)| {
            let next = words.get(n + 1);
            let runs = || next.is_some_and(|next| !ONLY_READS.contains(&next.as_str()));
            match program(w) {
                "npx" | "yarn" | "pnpm" | "ng" | "bunx" => true,
                "npm" | "bun" => runs(),
                "node" => brought && runs(),
                "cargo" => next.is_some_and(|next| next == "tauri"),
                _ => w.replace('\\', "/").contains("node_modules/.bin/"),
            }
        })
    })
}

fn strings<'a>(node: &'a Yaml, out: &mut Vec<&'a str>) {
    match node {
        Yaml::String(s) => out.push(s),
        Yaml::Array(a) => a.iter().for_each(|n| strings(n, out)),
        Yaml::Hash(h) => h.values().for_each(|n| strings(n, out)),
        _ => {}
    }
}

fn mentions(node: &Yaml, what: &str) -> bool {
    let mut texts = Vec::new();
    strings(node, &mut texts);
    texts.iter().any(|t| t.contains(what))
}

/// The secrets a node names in its expressions, in any spelling (`secrets.X`, `secrets['X']`, all of them at once), and the job's git token. A
/// public key is none, whatever store it is in.
fn secrets(node: &Yaml) -> BTreeSet<String> {
    let mut texts = Vec::new();
    strings(node, &mut texts);
    let expression = Regex::new(r"(?s)\$\{\{(.*?)\}\}").unwrap();
    let secret = Regex::new(r#"\bsecrets\b(?:\s*\.\s*(\w+)|\s*\[\s*['"](\w+)['"]\s*\])?"#).unwrap();
    let job_token = Regex::new(r#"\bgithub\s*(?:\.\s*token\b|\[\s*['"]token['"]\s*\])"#).unwrap();
    let mut out = BTreeSet::new();
    for text in texts {
        for e in expression.captures_iter(text) {
            for s in secret.captures_iter(&e[1]) {
                let name = s.get(1).or(s.get(2)).map_or("every secret", |m| m.as_str());
                if !name.ends_with("_PUBKEY") {
                    out.insert(name.to_string());
                }
            }
            if job_token.is_match(&e[1]) {
                out.insert("github.token".into());
            }
        }
    }
    out
}

fn names(secrets: &BTreeSet<String>) -> String {
    secrets.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

/// A step that comes when package code has run, or runs it, and sees the runner's cache token.
fn cache_token_problem(leaf: &Leaf) -> Option<String> {
    (leaf.step["env"][CACHE_TOKEN].as_str() != Some("")).then(|| {
        format!(
            "step {:?} runs package code or comes after it and sees the runner's cache token: set {CACHE_TOKEN}: '' in its env (unset and env -u leave it in the step's shell)",
            leaf.name
        )
    })
}

fn step_name(step: &Yaml) -> &str {
    ["name", "uses", "run"]
        .iter()
        .find_map(|k| step[*k].as_str())
        .unwrap_or("?")
        .lines()
        .next()
        .unwrap_or("?")
}

/// Whether a step fetches `./dev` or something else from the package store, and does nothing beside it: each of its commands is a [`STORE_READERS`]. The
/// step [`FETCHES_AND_SAYS`] may have other commands, but no build or test.
fn fetches(job: &str, step: &Yaml) -> bool {
    if let Some(action) = local_action(step) {
        return TOOL_ACTIONS.contains(&action) || FETCHING_ACTIONS.contains(&action);
    }
    let code = code_of(step["run"].as_str().unwrap_or_default());
    if (job, step_name(step)) == FETCHES_AND_SAYS {
        return !["cargo ", "ci step ", "ci run "].iter().any(|builds| code.contains(builds));
    }
    let reads = |command: &Vec<String>| STORE_READERS.iter().any(|r| format!("{} ", command.join(" ")).starts_with(r));
    let commands: Vec<Vec<String>> = words_of(&code).into_iter().filter(|words| !words.is_empty()).collect();
    !commands.is_empty() && commands.iter().all(reads)
}

/// What is wrong in one workflow.
pub fn problems(doc: &Yaml, shared: &Shared) -> Found {
    let mut found = Found {
        jobs: Vec::new(),
        problems: Vec::new(),
    };
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        let id = id.as_str().unwrap_or("?");
        let mut say = |what: String| found.problems.push(format!("{id}: {what}"));
        for (name, value) in job["secrets"].as_hash().into_iter().flatten() {
            if secrets(value).contains(DOWNLOAD) && name.as_str() != Some(DOWNLOAD) {
                say(format!("passes {DOWNLOAD} on under the name {name:?}, where no check knows it"));
            }
        }
        let steps = list(&job["steps"]);
        for s in steps {
            text_problems(&format!("step {:?}", step_name(s)), s["run"].as_str().unwrap_or_default())
                .into_iter()
                .for_each(&mut say);
        }
        shared.unread(steps).into_iter().for_each(&mut say);
        // Legs that may not download get no credential for it: the job has a setting of its own.
        let setting = job["env"]["PADDOCK_DEV_DOWNLOAD"].as_str().unwrap_or_default();
        let on_every_leg = |s: &&Yaml| {
            let mut texts = Vec::new();
            strings(&s["env"], &mut texts);
            texts
                .iter()
                .any(|t| secrets(&Yaml::String(t.to_string())).contains(DOWNLOAD) && !t.contains("&& secrets"))
        };
        if !setting.is_empty() {
            for s in steps.iter().filter(on_every_leg) {
                say(format!(
                    "step {:?} gets the download credential on a leg that may not download",
                    step_name(s)
                ));
            }
        }
        let exposed = shared.exposed_steps(steps);
        let mut wide = secrets(&doc["env"]);
        wide.extend(secrets(&job["env"]));
        if wide.contains(DOWNLOAD) || (!wide.is_empty() && !exposed.is_empty()) {
            say(format!("every step sees {}; give it to the steps that need it only", names(&wide)));
        }
        for s in steps.iter().filter(|s| secrets(s).contains(DOWNLOAD) && !fetches(id, s)) {
            say(format!("step {:?} gets the download credential and fetches nothing", step_name(s)));
        }
        let Some(first) = exposed.first().map(|l| l.at) else {
            continue;
        };
        found.jobs.push(id.to_string());
        // A tag's own jobs have no download credential at all: there `./dev` is always built from the tag's source.
        let downloads = steps.iter().any(|s| secrets(s).contains(DOWNLOAD));
        for (n, s) in steps.iter().enumerate() {
            let (name, held) = (step_name(s), secrets(s));
            let action = local_action(s).unwrap_or_default();
            let makes_tool = TOOL_ACTIONS.contains(&action) && s["with"]["mode"].as_str() != Some("release");
            if makes_tool && n < first && downloads && !wide.contains(DOWNLOAD) && !held.contains(DOWNLOAD) {
                say(format!(
                    "{action} makes ./dev without its download credential: it would build the tool from source"
                ));
            }
            let runs = |l: &Leaf| l.at == n && shared.runs_packages(l.step["run"].as_str().unwrap_or_default(), true);
            if !held.is_empty() && exposed.iter().any(runs) {
                say(format!("step {name:?} runs package code and gets {}", names(&held)));
            } else if !held.is_empty() && n > first {
                say(format!("step {name:?} gets {} after package code has run", names(&held)));
            }
        }
        for leaf in &exposed {
            // A shared action's step: what the job gives the action is judged above, what the step takes itself here.
            let own = secrets(&leaf.step["env"]);
            if !own.is_empty() && !std::ptr::eq(leaf.step, &steps[leaf.at]) {
                say(format!("step {:?} gets {} after package code has run", leaf.name, names(&own)));
            }
            cache_token_problem(leaf).into_iter().for_each(&mut say);
        }
    }
    found
}

/// Jobs that build `./dev` from source although they may download it: `<file> <job>`. All are Debrief's and run only while Debrief is active
/// (docs/ci-active-apps.toml); they run `./dev` under a compiler that the store has no tool for. The list only shrinks.
const BUILDS_ITS_TOOL: [&str; 4] = [
    "debrief-bench.yml bench",
    "debrief-bench.yml store-bench",
    "debrief-corpus.yml evtx",
    "debrief-fuzz.yml fuzz",
];

/// Whether `step`, a step of a shared action, doesn't run where `caller` uses the action: it runs only without an input that `caller` gives.
/// An expression counts as given; should it be empty, the job builds the tool, which costs time only. Not for a question about secrets.
fn stays_out(caller: &Yaml, step: &Yaml) -> bool {
    let without = |input: &str| {
        step["if"]
            .as_str()
            .is_some_and(|i| i.trim() == format!("${{{{ inputs.{input} == '' }}}}"))
    };
    let given = caller["with"].as_hash().into_iter().flatten();
    given
        .filter_map(|(k, v)| Some((k.as_str()?, v.as_str()?)))
        .any(|(k, v)| !v.is_empty() && without(k))
}

/// The jobs of a workflow that start `./dev` and whose first step to do so has no key for the store: they build the tool from source, about 3
/// minutes each. A job that never downloads (`PADDOCK_DEV_DOWNLOAD: "0"`, the checks before a release) does that on purpose. Returns how many
/// jobs start `./dev` and the names of those without the key.
fn without_the_key(doc: &Yaml, shared: &Shared) -> (usize, Vec<String>) {
    let starts_dev = Regex::new(r#"(?:^|[\s"'/])\.?/?dev["']?\s"#).unwrap();
    let (mut seen, mut out) = (0, Vec::new());
    for (id, job) in doc["jobs"].as_hash().into_iter().flatten() {
        let steps = list(&job["steps"]);
        let first = shared
            .leaves(steps)
            .into_iter()
            .find(|l| !stays_out(&steps[l.at], l.step) && starts_dev.is_match(&code_of(l.step["run"].as_str().unwrap_or_default())));
        let Some(first) = first else { continue };
        seen += 1;
        let never = |y: &Yaml| y["env"]["PADDOCK_DEV_DOWNLOAD"].as_str() == Some("0");
        let held = [&doc["env"], &job["env"], &steps[first.at]]
            .iter()
            .any(|y| secrets(y).contains(DOWNLOAD));
        if !held && !never(doc) && !never(job) {
            out.push(id.as_str().unwrap_or("?").to_string());
        }
    }
    (seen, out)
}

/// The lines that write a token into the job's environment file.
fn token_to_later_steps(run: &str) -> Vec<String> {
    let code = code_of(run);
    let written = Regex::new(&format!(r"\b(?:{})\b\S*(?:=|<<)", TOKENS.join("|"))).unwrap();
    let file = code.contains("GITHUB_ENV");
    let prints = |l: &&str| ["echo", "printf", "cat"].iter().any(|w| l.contains(w)) || l.contains("GITHUB_ENV");
    code.lines()
        .filter(|l| file && prints(l) && written.is_match(l))
        .map(|l| l.trim().to_string())
        .collect()
}

/// The lines that start a compile cache server with this step's tokens: it lives until the job ends.
fn server_with_tokens(code: &str) -> Vec<String> {
    let server = "sccache --start-server";
    let clean = |line: &str| {
        let before = line.split(server).next().unwrap_or_default();
        ["PADDOCK_DEV_TOKEN", CACHE_TOKEN]
            .iter()
            .all(|t| before.contains(&format!(" -u {t}")))
    };
    let code = code_of(code);
    let lines = code.lines().filter(|l| l.contains(server) && !clean(l));
    lines
        .map(|l| {
            format!(
                "the compile cache server lives until the job ends and keeps this step's tokens: {}",
                l.trim()
            )
        })
        .collect()
}

/// The variables that `./dev` takes away from cargo and the cache's server when it builds itself.
fn hidden_from_builds(launcher: &str) -> Vec<&str> {
    let line = launcher.lines().find_map(|l| l.strip_prefix("hidden_from_builds='"));
    line.and_then(|l| l.strip_suffix('\'')).unwrap_or_default().split(' ').collect()
}

/// `dev` is a shell script and can't read the one list of credentials, so it has the names itself.
#[test]
fn the_launcher_hides_every_variable_that_is_named_as_a_credential() {
    let launcher = Shared::of_the_tree().launcher;
    let hidden = hidden_from_builds(&launcher);
    let missing: Vec<&str> = [&["PADDOCK_DEV_TOKEN"][..], &paddock_env::secret_names::NAMED]
        .concat()
        .into_iter()
        .filter(|n| !hidden.contains(n))
        .collect();
    assert!(missing.is_empty(), "add these names to `hidden_from_builds` in ./dev: {missing:?}");
    let harmless: Vec<&&str> = hidden.iter().filter(|n| !paddock_env::secret_names::is_secret_name(n)).collect();
    assert!(
        harmless.is_empty(),
        "`hidden_from_builds` in ./dev takes these away, and they are no credentials: {harmless:?}"
    );
}

/// What is wrong in the shared actions, the scripts and the launcher themselves.
fn shared_problems(shared: &Shared) -> Vec<String> {
    let mut out = Vec::new();
    for (name, action) in &shared.actions {
        let steps = list(&action["runs"]["steps"]);
        out.extend(shared.unread(steps).into_iter().map(|p| format!("{name}: {p}")));
        out.extend(
            shared
                .exposed_steps(steps)
                .iter()
                .filter_map(cache_token_problem)
                .map(|p| format!("{name}: {p}")),
        );
        out.extend(
            steps
                .iter()
                .flat_map(|s| text_problems(name, s["run"].as_str().unwrap_or_default())),
        );
    }
    out.extend(shared.scripts.iter().flat_map(|(name, text)| text_problems(name, text)));
    // The launcher writes the names once and gives them to `env` as `$hide`.
    let hide: String = hidden_from_builds(&shared.launcher).iter().map(|n| format!("-u {n} ")).collect();
    out.extend(text_problems("dev", &shared.launcher.replace("$hide ", &hide)));
    out
}

/// What is wrong in a shell text, whoever runs it.
fn text_problems(name: &str, text: &str) -> Vec<String> {
    let tokens = token_to_later_steps(text)
        .into_iter()
        .map(|l| format!("{name}: hands a token to every later step: {l}"));
    tokens
        .chain(server_with_tokens(text).into_iter().map(|l| format!("{name}: {l}")))
        .collect()
}

#[test]
fn no_workflow_shows_a_credential_to_the_packages_it_runs() {
    let shared = Shared::of_the_tree();
    let (mut jobs, mut bad) = (BTreeSet::new(), shared_problems(&shared));
    for (file, text) in crate::workflow_steps::workflows() {
        let found = problems(&parse(&text), &shared);
        jobs.extend(found.jobs.iter().map(|j| format!("{file} {j}")));
        bad.extend(found.problems.iter().map(|p| format!("{file} {p}")));
    }
    let open = open_findings(&std::fs::read_to_string(root().join(OPEN_LIST)).unwrap());
    let gone: Vec<_> = open.iter().filter(|p| !bad.contains(p)).collect();
    bad.retain(|b| !open.contains(b));
    assert_eq!(bad, Vec::<String>::new());
    assert!(gone.is_empty(), "no longer found, remove it from {OPEN_LIST}: {gone:?}");
    let missed: Vec<_> = EXPECTED.iter().filter(|e| !jobs.contains(**e)).collect();
    assert!(missed.is_empty(), "not judged: {missed:?}; judged: {jobs:?}");
}

/// Nightly 12570 built `./dev` in six jobs, 19 minutes of Linux work: C100 had no key, and the five fuzz jobs ran `./dev` under the nightly
/// compiler, for which the store has no tool.
#[test]
fn every_job_that_starts_dev_can_fetch_it() {
    let shared = Shared::of_the_tree();
    let (mut seen, mut found) = (0, Vec::new());
    for (file, text) in crate::workflow_steps::workflows() {
        let (n, jobs) = without_the_key(&parse(&text), &shared);
        seen += n;
        found.extend(jobs.into_iter().map(|j| format!("{file} {j}")));
    }
    assert!(seen > 40, "only {seen} jobs start ./dev: the scan is broken");
    assert_eq!(
        found, BUILDS_ITS_TOOL,
        "give the job's first step that starts ./dev `PADDOCK_DEV_TOKEN: ${{{{ secrets.BUILD_INPUTS_TOKEN }}}}`; a job that has it now leaves BUILDS_ITS_TOOL"
    );
}

/// The control: the real nightly and fuzz workflows without their key, and a job that takes it only after its first `./dev`.
#[test]
fn a_job_without_the_key_is_found() {
    let shared = Shared::of_the_tree();
    let found = |text: &str| without_the_key(&parse(text), &shared).1;
    let texts: BTreeMap<String, String> = crate::workflow_steps::workflows().into_iter().collect();
    let key = "PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}";
    assert_eq!(found(&texts["app-fuzz.yml"].replace(key, "A: b")), ["fuzz"]);
    assert!(found(&texts["nightly.yml"].replace(key, "A: b")).contains(&"c100".to_string()));
    let job = |first: &str, second: &str| {
        format!(
            "jobs:\n  a:\n    steps:\n      - run: ./dev x\n        env: {{ {first} }}\n      - run: ./dev y\n        env: {{ {second} }}\n"
        )
    };
    let with = "T: '${{ secrets.BUILD_INPUTS_TOKEN }}'";
    assert_eq!(found(&job("", with)), ["a"]);
    assert!(found(&job(with, "")).is_empty());
}

/// The findings of the list's text, without what closes them.
fn open_findings(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
    lines
        .map(|l| {
            let (closes, finding) = l
                .split_once(" | ")
                .unwrap_or_else(|| panic!("no `<what closes it> | <finding>`: {l}"));
            assert!(!closes.trim().is_empty(), "{l}");
            finding.to_string()
        })
        .collect()
}

/// The list against the merge base, with the function every shrink-only list uses (`write_jobs.rs` does the same for the five open places).
#[test]
fn the_open_findings_never_grow() {
    use paddock_dev::check::baseline::{Growth, growth};
    let root = root();
    let base = super::check::live_base(&root);
    let added = |list: &str| {
        growth(
            &root,
            &base,
            OPEN_LIST,
            &open_findings(list),
            &|t| Ok(open_findings(t)),
            &String::clone,
            None,
        )
    };
    let list = std::fs::read_to_string(root.join(OPEN_LIST)).unwrap();
    let (commit, fresh) = match added(&list) {
        Growth::Added { base, fresh, .. } => (base, fresh),
        Growth::Unmeasured(why) => {
            paddock_testkit::not_measured!(&format!("the list of open findings is not compared: {}", why.reason()));
        }
    };
    // The change that brings the list has nothing to compare with.
    let before = paddock_dev::git::Git::new(&root)
        .text(&["ls-tree", "--name-only", &commit, OPEN_LIST])
        .unwrap();
    if !before.trim().is_empty() && !fresh.is_empty() {
        let user = paddock_dev::check::growth_approval::approved_for_a_test(&root, "job_credentials_open", &fresh);
        assert!(
            user.is_ok(),
            "a new open finding: repair it instead: {}. {user:?}",
            fresh.join(", ")
        );
    }
    let with = |line: &str| match added(&format!("{list}{line}\n")) {
        Growth::Added { fresh: now, .. } => now.into_iter().filter(|p| !fresh.contains(p)).collect::<Vec<_>>(),
        Growth::Unmeasured(why) => panic!("{}", why.reason()),
    };
    assert_eq!(with("a plan | x.yml y: z"), ["x.yml y: z"]);
}

/// The shapes that must be found in an invented job.
#[test]
fn each_way_to_show_or_lose_a_credential_is_found() {
    let shared = Shared {
        actions: BTreeMap::from([
            ("build-jobs".to_string(), parse("runs: { steps: [] }\n")),
            ("job-isolation".to_string(), parse("runs: { steps: [] }\n")),
            ("setup-rust".to_string(), parse("runs: { steps: [] }\n")),
            ("group/nested".to_string(), parse("runs: { steps: [{ run: npm ci }] }\n")),
            ("in-node".to_string(), parse("runs: { using: node20, main: a.js }\n")),
            (
                "ui-install".to_string(),
                parse("runs:\n  steps:\n    - run: npm ci\n      env: { ACTIONS_RUNTIME_TOKEN: '' }\n"),
            ),
            (
                "late".to_string(),
                parse("runs:\n  steps:\n    - name: Count\n      run: ./count\n"),
            ),
            (
                "late-token".to_string(),
                parse(
                    "runs:\n  steps:\n    - name: Ask\n      run: ./ask\n      env: { ACTIONS_RUNTIME_TOKEN: '', T: \"${{ github.token }}\" }\n",
                ),
            ),
        ]),
        scripts: BTreeMap::from([(
            "conformance/ci/bundle.sh".to_string(),
            "set -e\n(cd \"$root\" && npm ci)\n".to_string(),
        )]),
        contracts: BTreeMap::from([
            ("ui".to_string(), "npm run lint\n".to_string()),
            ("crates".to_string(), "cargo fmt --all --check\n".to_string()),
            ("tools".to_string(), "node --test tools/test/*.test.mjs\n".to_string()),
        ]),
        launcher: String::new(),
    };
    let token = "env: { PADDOCK_DEV_TOKEN: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }";
    let bracket = "env: { PADDOCK_DEV_TOKEN: \"${{ secrets['BUILD_INPUTS_TOKEN'] }}\" }";
    let empty = "env: { ACTIONS_RUNTIME_TOKEN: '' }";
    // A job: its own env, then one step per (env or with, run or uses).
    let job = |job_env: &str, steps: &[(&str, &str)]| {
        let mut t = format!("jobs:\n  a:\n    {job_env}\n    steps:\n");
        for (extra, what) in steps {
            t += &format!("      - {what}\n");
            t += &if extra.is_empty() {
                String::new()
            } else {
                format!("        {extra}\n")
            };
        }
        t
    };
    let seen = |text: &str| {
        let found = problems(&parse(text), &shared);
        (found.jobs.len(), found.problems.join(" | "))
    };
    let tool = (token, "uses: ./.gitea/actions/build-jobs");
    let release = ("with: { mode: release }", "uses: ./.gitea/actions/job-isolation");
    let (install, weak) = ((empty, "run: npm ci"), ("", "run: env -u ACTIONS_RUNTIME_TOKEN npm ci"));
    for good in [
        job("", &[tool, install, release]),
        job(
            "",
            &[
                tool,
                ("", "run: ./dev audit npm"),
                ("", "uses: ./.gitea/actions/late"),
                install,
                (empty, "run: ./dev ci run ui lint"),
            ],
        ),
        job(
            "",
            &[
                tool,
                ("", "run: echo \"Next (or later; npm ci)\" && command -v npm && npm --version"),
                (token, "run: ./dev bundle tools x"),
                ("", "run: node scripts/plan.mjs"),
                install,
            ],
        ),
        job("", &[tool, ("", "uses: ./.gitea/actions/ui-install")]),
    ] {
        assert_eq!(seen(&good), (1, String::new()), "{good}");
    }
    let no_packages = job(
        "",
        &[
            ("", "run: cargo test"),
            ("", "run: node scripts/plan.mjs"),
            ("", "run: npm config get cache"),
        ],
    );
    assert_eq!(
        seen(&no_packages),
        (0, String::new()),
        "a job that runs no package code and shows no key"
    );
    let other = "env: { KEY: \"${{ secrets.SIGNING_KEY }}\" }";
    for (text, want) in [
        (job(token, &[install]), "every step sees BUILD_INPUTS_TOKEN"),
        // The key of the store, in a job without package code: its tests and foreign build scripts.
        (job(token, &[("", "run: cargo test")]), "every step sees BUILD_INPUTS_TOKEN"),
        (job(bracket, &[("", "run: cargo test")]), "every step sees BUILD_INPUTS_TOKEN"),
        (job("", &[tool, (token, "run: cargo test")]), "fetches nothing"),
        (job("", &[tool, (token, "run: ./dev ci run crates fmt")]), "fetches nothing"),
        (
            job("", &[tool, (token, "run: \"./dev bundle tools x\\ncargo test\"")]),
            "fetches nothing",
        ),
        (
            job("", &[tool, (token, "run: \"./dev bundle tools x\\nbash scripts/build.sh\"")]),
            "fetches nothing",
        ),
        (
            job("", &[tool, (token, "run: ./dev bundle tools x && bash scripts/build.sh")]),
            "fetches nothing",
        ),
        (job(bracket, &[install]), "every step sees BUILD_INPUTS_TOKEN"),
        (job(other, &[install]), "every step sees SIGNING_KEY"),
        (
            job("env: { ALL: \"${{ toJSON(secrets) }}\" }", &[install]),
            "every step sees every secret",
        ),
        (
            job("", &[tool, (token, "run: npm ci")]),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (job("", &[(other, "run: npm ci")]), "runs package code and gets SIGNING_KEY"),
        (
            job("", &[(other, "run: bash conformance/ci/bundle.sh")]),
            "runs package code and gets SIGNING_KEY",
        ),
        (
            job("", &[(other, "uses: ./.gitea/actions/ui-install")]),
            "runs package code and gets SIGNING_KEY",
        ),
        (
            job("", &[tool, (token, "run: ./dev audit npm && npm ci")]),
            "runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        (job("", &[tool, (token, "run: ./dev audit npm"), install]), "fetches nothing"),
        (
            job("", &[tool, install, (token, "run: ./dev ci run crates fmt")]),
            "after package code has run",
        ),
        (
            job("", &[install, ("env: { T: \"${{ github.token }}\" }", "run: ./x")]),
            "gets github.token after",
        ),
        (
            job(
                "",
                &[
                    ("", "uses: ./.gitea/actions/build-jobs"),
                    (token, "uses: ./.gitea/actions/setup-rust"),
                    install,
                ],
            ),
            "without its download credential",
        ),
        (job("", &[tool, ("", "run: npm ci")]), "sees the runner's cache token"),
        (job("", &[tool, weak]), "sees the runner's cache token"),
        (
            job("", &[("", "run: \"unset ACTIONS_RUNTIME_TOKEN; npm ci\"")]),
            "sees the runner's cache token",
        ),
        (job("", &[("", "run: npm install")]), "sees the runner's cache token"),
        (job("", &[("", "run: command npm ci")]), "sees the runner's cache token"),
        (job("", &[("", "run: echo \"a; b\" && npm ci")]), "sees the runner's cache token"),
        (job("", &[("", "run: echo \"a; $(npm ci)\"")]), "sees the runner's cache token"),
        // By position: a step that runs no package code itself, in the job or in a shared action, at any path of the kit.
        (
            job("", &[install, ("", "run: ls")]),
            "step \"ls\" runs package code or comes after it",
        ),
        (job("", &[install, ("", "uses: ./.gitea/actions/late")]), "step \"late: Count\""),
        (
            job("", &[install, ("", "uses: ./.paddock/.gitea/actions/late")]),
            "step \"late: Count\"",
        ),
        (job("", &[install, (empty, "uses: ./.gitea/actions/late")]), "step \"late: Count\""),
        (
            job("", &[install, ("", "uses: ./.gitea/actions/late-token")]),
            "step \"late-token: Ask\" gets github.token",
        ),
        (
            job("", &[(other, "uses: ./.paddock/.gitea/actions/ui-install")]),
            "runs package code and gets SIGNING_KEY",
        ),
        // An action nobody read: not there, not below `.gitea/actions`, a `/` at its end, or one that is no list of steps.
        (job("", &[("", "uses: ./.gitea/actions/gone")]), "can't find or read"),
        (job("", &[("", "uses: ./tools/setup-rust")]), "can't find or read"),
        (job("", &[("", "uses: ./.gitea/actions/late/")]), "can't find or read"),
        (job("", &[("", "uses: ../late")]), "can't find or read"),
        (job("", &[("", "uses: ./.gitea/actions/in-node")]), "can't find or read"),
        (
            job("", &[("", "uses: ./.gitea/actions/group/nested")]),
            "sees the runner's cache token",
        ),
        // A leg that may not download.
        (
            job(
                "env: { PADDOCK_DEV_DOWNLOAD: \"${{ matrix.os != 'ubuntu-latest' && '0' || '' }}\" }",
                &[tool],
            ),
            "on a leg that may not download",
        ),
        (
            job("env: { PADDOCK_DEV_DOWNLOAD: \"0\" }", &[tool]),
            "on a leg that may not download",
        ),
        // Its packages are imported later.
        (job("", &[("", "run: npm ci --ignore-scripts")]), "sees the runner's cache token"),
        (job("", &[("", "run: \"npm \\\\\\n  ci\"")]), "sees the runner's cache token"),
        // No install: the packages came another way.
        (job("", &[("", "run: npm run build")]), "sees the runner's cache token"),
        (job("", &[("", "run: ng build")]), "sees the runner's cache token"),
        (job("", &[("", "run: yarn")]), "sees the runner's cache token"),
        (job("", &[("", "run: pnpm test")]), "sees the runner's cache token"),
        (job("", &[("", "run: ./dev deps install")]), "sees the runner's cache token"),
        (
            job(
                "",
                &[
                    ("with: { path: ui/node_modules }", "uses: actions/cache@v4"),
                    ("", "run: node a.mjs"),
                ],
            ),
            "step \"node a.mjs\"",
        ),
        (
            job("", &[("", "run: ln -s /kept/node_modules . && node a.mjs")]),
            "sees the runner's cache token",
        ),
        (job("", &[(token, "run: sccache --start-server")]), "the compile cache server"),
        (job("", &[("", "run: npm --prefix ui i")]), "sees the runner's cache token"),
        (
            job("", &[("", "run: (cd ui && npx --yes a-tool)")]),
            "sees the runner's cache token",
        ),
        (
            job(
                "",
                &[(token, "run: echo \"PADDOCK_DEV_TOKEN=$PADDOCK_DEV_TOKEN\" >> \"$GITHUB_ENV\"")],
            ),
            "hands a token to every later step",
        ),
        (
            "jobs:\n  a:\n    uses: ./.gitea/workflows/b.yml\n    secrets: { OTHER: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }\n".to_string(),
            "under the name",
        ),
    ] {
        let (_, got) = seen(&text);
        assert!(got.contains(want), "want {want:?}, found {got:?} in\n{text}");
    }
}

/// What counts as package code, command by command.
#[test]
fn the_commands_that_start_package_code_are_known() {
    let contracts = BTreeMap::from([
        ("ui".to_string(), "npm run lint\n".to_string()),
        ("crates".to_string(), "cargo test\n".to_string()),
        ("tools".to_string(), "node --test a.mjs\n".to_string()),
    ]);
    let shared = Shared {
        contracts,
        ..Shared::default()
    };
    for (run, alone, brought) in [
        ("npm.cmd ci", true, true),
        ("C:\\node\\npm.cmd ci", true, true),
        ("bun install", true, true),
        ("bun --version", false, false),
        ("bunx a-tool", true, true),
        ("cargo tauri build", true, true),
        ("cargo build --locked", false, false),
        ("ui/node_modules/.bin/ng build", true, true),
        ("\"$PWD/node_modules/.bin/eslint\" .", true, true),
        ("./dev ci run ui lint", true, true),
        ("./dev ci run crates tests", false, false),
        ("./dev ci run tools tests", false, true),
        ("./dev ci run \"$APP\" checks", true, true),
        ("./dev packages publish", false, false),
        ("./dev gen check --all", true, true),
        ("./dev worktree ready --needs node-modules", true, true),
        ("./dev deps install", true, true),
        ("./dev plan origin/main", false, false),
        ("./dev audit npm", false, false),
        ("echo \"Next: run ./dev deps install\"", false, false),
        ("node a.mjs", false, true),
    ] {
        let got = (shared.runs_packages(run, false), shared.runs_packages(run, true));
        assert_eq!(got, (alone, brought), "{run}");
    }
    // A comment in a contract starts nothing.
    let contract = serde_json::json!({ "$comment": "npm ci", "npm": "app", "checks": ["cargo test", "npm test"] });
    assert_eq!(commands(&contract), "app\ncargo test\nnpm test\n");
}

/// The same on the real files: each change that takes a protection away is found.
#[test]
fn a_protection_taken_from_a_real_workflow_or_action_is_found() {
    let flows: BTreeMap<String, String> = crate::workflow_steps::workflows().into_iter().collect();
    let clean = "          ACTIONS_RUNTIME_TOKEN: ''\n        run: ./dev ci step --name \"Install\" --kind setup -- npm ci\n";
    let token = "          PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n";
    let tests = "      - name: Tests\n        env:\n          ACTIONS_RUNTIME_TOKEN: ''\n        run: ./dev ci run conformance tests";
    let tests_of_debrief = "      - name: Tests (workspace)\n        env:\n";
    let app = "# The read credential of ./dev's download is set on";
    let shared = Shared::of_the_tree();
    for (file, from, to, want) in [
        (
            "ci.yml",
            clean.to_string(),
            "          X: ''\n        run: ./dev ci step --name \"Install\" --kind setup -- npm ci\n".to_string(),
            "sees the runner's cache token",
        ),
        (
            "ci.yml",
            "          ACTIONS_RUNTIME_TOKEN: ''\n        run: ./dev ci run conformance paddock --kind check\n".to_string(),
            "          X: ''\n        run: ./dev ci run conformance paddock --kind check\n".to_string(),
            "conformance: step \"Paddock itself (applicable checks)\" runs package code or comes after it",
        ),
        (
            "ci.yml",
            tests.to_string(),
            tests.replace("        env:\n", &format!("        env:\n{token}")),
            "step \"Tests\" runs package code and gets BUILD_INPUTS_TOKEN",
        ),
        // A job that runs no package code: its tests see the key of the whole job, or of their own step.
        (
            "nightly.yml",
            "\n  c100:\n".to_string(),
            "\n  c100:\n    env: { T: \"${{ secrets.BUILD_INPUTS_TOKEN }}\" }\n".to_string(),
            "c100: every step sees BUILD_INPUTS_TOKEN",
        ),
        (
            "debrief.yml",
            tests_of_debrief.to_string(),
            format!("{tests_of_debrief}{token}"),
            "rust-test: step \"Tests (workspace)\" gets the download credential and fetches nothing",
        ),
        // The one step that may say something beside its fetch: a test in it is found, and so is its name in another job.
        (
            "ci.yml",
            "          bash dev ci build-jobs 1 2>\"$blog\"\n".to_string(),
            "          bash dev ci build-jobs 1 2>\"$blog\"\n          cargo test\n".to_string(),
            "dev-tool-prebuild: step \"Build ./dev for this tree's hash (never fails the job)\" gets the download credential and fetches nothing",
        ),
        (
            "ci.yml",
            "\n  dev-tool-prebuild:\n".to_string(),
            "\n  another:\n".to_string(),
            "another: step \"Build ./dev for this tree's hash (never fails the job)\" gets the download credential and fetches nothing",
        ),
        (
            "ci.yml",
            app.to_string(),
            format!("PADDOCK_DEV_DOWNLOAD: ${{{{ matrix.os != 'ubuntu-latest' && '0' || '' }}}}\n      {app}"),
            "app: step \"./.gitea/actions/build-jobs\" gets the download credential on a leg that may not download",
        ),
        (
            "ci.yml",
            "uses: ./.gitea/actions/setup-rust\n".to_string(),
            "uses: ./.gitea/actions/setup-rust2\n".to_string(),
            "step \"./.gitea/actions/setup-rust2\" uses an action this check can't find or read",
        ),
    ] {
        let text = &flows[file];
        assert!(text.contains(&from), "{file} no longer has {from:?}");
        let found = problems(&parse(&text.replacen(&from, &to, 1)), &shared).problems;
        assert!(found.iter().any(|p| p.contains(want)), "{file}: want {want:?}, found {found:?}");
    }
    {
        let (action, from, to, want) = ("app-gates", "ACTIONS_RUNTIME_TOKEN: ''", "X: ''", "app-gates: step");
        let text = std::fs::read_to_string(root().join(format!(".gitea/actions/{action}/action.yml"))).unwrap();
        assert!(text.contains(from), "{action} no longer has {from:?}");
        let mut changed = Shared::of_the_tree();
        changed.actions.insert(action.to_string(), parse(&text.replace(from, to)));
        let found = shared_problems(&changed);
        assert!(found.iter().any(|p| p.contains(want)), "{action}: want {want:?}, found {found:?}");
    }
    // The launcher's own build server.
    let mut changed = Shared::of_the_tree();
    let clean = "env $hide sccache --start-server";
    assert!(changed.launcher.contains(clean));
    changed.launcher = changed.launcher.replace(clean, "sccache --start-server");
    let found = shared_problems(&changed);
    assert!(
        found.len() == 1 && found[0].starts_with("dev: the compile cache server"),
        "{found:?}"
    );
}
