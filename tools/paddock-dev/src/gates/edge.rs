//! The thin edge of C100: reads the checkout into the pure core's inputs.

use super::ci::Sources;
pub use crate::check::base_register::register_read;
use crate::check::base_register::register_to_compare;
use crate::ci_files;
use paddock_env::{There, there};
use std::fs;
use std::path::Path;

fn read(p: &Path) -> Result<String, String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The folders in `dir`, by name; none when it is not there.
fn folders(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let found = match there(fs::read_dir(dir)) {
        There::Yes(found) => found,
        There::No => return Ok(Vec::new()),
        There::NotKnown(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut v = Vec::new();
    for e in found {
        let path = e.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.metadata().map_err(|e| format!("{}: {e}", path.display()))?.is_dir() {
            v.push(path);
        }
    }
    v.sort();
    Ok(v)
}

/// Whether something is at `p`.
fn is_there(p: &Path) -> Result<bool, String> {
    p.try_exists().map_err(|e| format!("{}: {e}", p.display()))
}

/// Reads the workflows, the shared actions and `apps/*/paddock.ci.json` below `root`.
pub fn load_sources(root: &Path) -> Result<Sources, String> {
    let mut s = Sources::default();
    if is_there(&root.join(ci_files::WORKFLOWS))? {
        let found = ci_files::workflows(root)?.into_iter();
        s.workflows = found
            .map(|(name, text)| (format!("{}/{name}", ci_files::WORKFLOWS), text))
            .collect();
    }
    if is_there(&root.join(ci_files::ACTIONS))? {
        let found = ci_files::actions(root)?.into_iter();
        s.actions = found.map(|(name, text)| (format!("{}/{name}", ci_files::ACTIONS), text)).collect();
    }
    for app in folders(&root.join("apps"))? {
        let name = app.file_name().unwrap_or_default().to_string_lossy().to_string();
        let p = app.join("paddock.ci.json");
        if is_there(&p)? {
            s.contracts.insert(name, read(&p)?);
        }
    }
    for project in crate::ci_run::contract::ROOT_PROJECTS {
        let p = root.join(project).join("paddock.ci.json");
        if is_there(&p)? {
            s.root_contracts.insert(project.to_string(), read(&p)?);
        }
    }
    let tools = root.join(".gitea/exit-tools.toml");
    if is_there(&tools)? {
        s.exit_tools = read(&tools)?;
    }
    Ok(s)
}

use super::register::Version;
use super::tree::Tree;
use crate::input_hash::{Exec, Real};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The tracked files of a checkout, read from disk on demand.
pub struct GitTree {
    root: PathBuf,
    names: Vec<String>,
    unread: RefCell<BTreeMap<String, String>>,
}

impl GitTree {
    /// Lists the tracked files with `git ls-files`.
    pub fn open(root: &Path) -> Result<GitTree, String> {
        let out = Real.run("git", &["ls-files", "-z"], root, None).map_err(|e| e.message)?;
        let mut names: Vec<String> = out.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect();
        names.sort();
        names.dedup();
        Ok(GitTree {
            root: root.to_path_buf(),
            names,
            unread: RefCell::default(),
        })
    }
}

impl Tree for GitTree {
    fn files(&self) -> &[String] {
        &self.names
    }

    fn read(&self, path: &str) -> Option<String> {
        match there(fs::read_to_string(self.root.join(path))) {
            There::Yes(text) => Some(text),
            There::No => None,
            There::NotKnown(why) => {
                self.unread.borrow_mut().insert(path.to_string(), why.to_string());
                None
            }
        }
    }

    fn unread(&self) -> Vec<(String, String)> {
        self.unread.borrow().iter().map(|(file, why)| (file.clone(), why.clone())).collect()
    }
}

/// `Some(::error:: line)` when `root` is a sparse checkout that lacks folders the gates read (local runs only: CI checks out sparse
/// on purpose). One implementation, [`crate::check::util::full_checkout`], which also serves conformance and `dev plan`.
pub fn sparse_problem(root: &Path) -> Option<String> {
    crate::check::util::full_checkout::problem(root, &|n| crate::process_env::var(n))
}

const JS_HOST: &str = "conformance/bin/paddock-conformance.mjs";

const MISSING_CONFORMANCE: &str = "::error::conformance/ is not in this checkout, or not whole, and its contract gives the JavaScript host checks to run. Fix: run `git sparse-checkout disable` for a full checkout, or restore the folder; new worktrees from `./dev worktree add` are full checkouts.";

/// Whether the JavaScript host is asked. It is gone for good only when the contract gives it nothing to run; a file that is merely
/// missing is an error, never an empty answer. One that cannot be looked at is asked, and node says why.
fn has_js_host(root: &Path) -> Result<bool, String> {
    if !matches!(there(root.join(JS_HOST).metadata()), There::No) {
        return Ok(true);
    }
    if matches!(there(crate::ci_run::contract::path_of(root, "conformance").metadata()), There::No) {
        return Err(MISSING_CONFORMANCE.to_string());
    }
    match crate::ci_run::contract::conformance_args_at(root)? {
        None => Ok(false),
        Some(_) => Err(MISSING_CONFORMANCE.to_string()),
    }
}

/// The `::error::` line inside a failed run's message (tool name and exit text around it dropped), if there is one.
pub fn error_line(message: &str) -> Option<String> {
    message.find("::error::").map(|i| message[i..].trim().to_string())
}

/// Every conformance check as JSON (`list --json`): the JavaScript host's list, while there is one, plus the checks only the Rust host has
/// (pair P3, ADR 0022 amendment 2026-11-19: their source is `tools/paddock-dev/src/check/c<n>.rs`). C100 counts them as checks like any
/// other. A failure that printed an `::error::` line returns just that line; the node hint is added only when node could not be started or
/// printed nothing useful.
pub fn conformance_list(root: &Path) -> Result<String, String> {
    let js = if has_js_host(root)? {
        Real.run("node", &[JS_HOST, "list", "--json"], root, None)
            .map_err(|e| error_line(&e.message).unwrap_or_else(|| format!("{} (node must be on PATH)", e.message)))?
    } else {
        "[]".to_string()
    };
    Ok(with_rust_checks(
        &js,
        &crate::check::conformance::list_checks(&crate::check::registry()),
    ))
}

/// The subcommands of `./dev conformance` as JSON, for the docs that name them.
pub fn conformance_commands() -> String {
    serde_json::json!(crate::check::conformance::COMMANDS).to_string()
}

/// `js` (the JavaScript host's `list --json`) with the entries of `rust` whose id it lacks, in id order. Text that is not a JSON
/// array is returned as it is: the reader names that problem.
fn with_rust_checks(js: &str, rust: &serde_json::Value) -> String {
    // conformance: dropped-error — the reader of the list says what is wrong with this text
    let Ok(serde_json::Value::Array(mut all)) = serde_json::from_str::<serde_json::Value>(js) else {
        return js.to_string();
    };
    let have: std::collections::BTreeSet<String> = all.iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
    all.extend(
        rust.as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["id"].as_str().is_some_and(|id| !have.contains(id)))
            .cloned(),
    );
    let number = |c: &serde_json::Value| {
        c["id"]
            .as_str()
            .and_then(|i| i.trim_start_matches('C').parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    };
    all.sort_by_key(number);
    serde_json::Value::Array(all).to_string()
}

/// What the checks of the register's NEW `[[report_only]]` entries find on the real tree (rule 118): one run of the
/// Rust host, `./dev conformance --app paddock --only <id> --json`, which is the one reader of a check's findings, and the JavaScript host
/// for an id only it has. Only the new entries run (one or two), never the old ones.
pub fn new_entry_findings(
    root: &Path,
    register_text: Option<&str>,
    base_text: Option<&str>,
) -> std::collections::BTreeMap<String, super::register::Count> {
    // conformance: dropped-error — `evaluate` reports a register that can't be compared, the branch's and the base's; without one no entry is new
    let parse = |t: Option<&str>| t.and_then(|t| super::register::parse_base(t).ok());
    let (reg, base) = (parse(register_text), parse(base_text));
    let Some(reg) = reg else { return Default::default() };
    super::register::new_report_only_ids(&reg, base.as_ref())
        .into_iter()
        .map(|id| {
            let count = count_findings(root, &id);
            (id, count)
        })
        .collect()
}

/// The findings of check `id` over the whole tree, or why they could not be counted.
fn count_findings(root: &Path, id: &str) -> super::register::Count {
    let argv: Vec<String> = ["--app", "paddock", "--root", &root.to_string_lossy(), "--only", id, "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let env = |n: &str| crate::process_env::var(n);
    let code = crate::check::conformance::run(&argv, &mut out, &mut err, &env, false);
    let (out, err) = (
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    );
    // 0 clean, 1 findings: it looked. 2 is usage: an id the Rust host lacks goes to the JavaScript host, which says "unknown check" for
    // an id that is no check at all (a register or port entry).
    if code == 2 && err.contains("unknown check") {
        return match has_js_host(root) {
            Ok(true) => count_findings_js(root, id),
            Ok(false) => super::register::Count::NotACheck,
            Err(why) => super::register::Count::NotMeasured(why),
        };
    }
    parse_count(code, &out, &err)
}

/// [`count_findings`] in the JavaScript host, run through the bounded runner so that its exit status (1: findings) and its report both
/// reach us ([`Real::run`] turns a non-zero exit into an error and drops standard output).
fn count_findings_js(root: &Path, id: &str) -> super::register::Count {
    use super::register::Count;
    let mut cmd = paddock_proc::command("node");
    cmd.args([JS_HOST, "--app", "paddock", "--only", id, "--json"]).current_dir(root);
    let out = match paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded()) {
        Ok(o) => o,
        Err(e) => return Count::NotMeasured(first_line(&e.to_string())),
    };
    count_of(&out)
}

/// What the JavaScript host said.
fn count_of(out: &paddock_proc::Output) -> super::register::Count {
    use super::register::Count;
    let paddock_proc::Outcome::Exited(status) = out.outcome else {
        return Count::NotMeasured(format!("it {}", out.unfinished().unwrap_or_default()));
    };
    // Both streams decide: a part may lack a finding, or the word that there is no such check.
    let (text, err) = match (out.stdout().text(), out.stderr().text()) {
        (Ok(text), Ok(err)) => (text, err),
        (Err(cut), _) | (_, Err(cut)) => return Count::NotMeasured(cut.to_string()),
    };
    if err.contains("unknown check") {
        return Count::NotACheck;
    }
    parse_count(status.code().unwrap_or(-1), &text, &err)
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("no output").trim().to_string()
}

/// The count in a host's `--json` report; `code` is its exit status (0 and 1 looked, anything else did not: ER-33).
pub fn parse_count(code: i32, out: &str, err: &str) -> super::register::Count {
    use super::register::Count;
    if !matches!(code, 0 | 1) {
        return Count::NotMeasured(format!("exit {code}: {}", first_line(err)));
    }
    match serde_json::from_str::<serde_json::Value>(out.trim()).map(|v| v["findings"].as_array().map(Vec::len)) {
        Ok(Some(n)) => Count::Findings(n),
        Ok(None) => Count::NotMeasured("its --json report has no findings list".to_string()),
        Err(why) => Count::NotMeasured(format!("its --json report is no JSON: {why}")),
    }
}

/// The merge base of what `base` means now ([`crate::base_ref::resolve`]: never a stale local ref, user decision 336) and HEAD, or
/// `base`'s own commit when the two share no history; the cause when `base` cannot be resolved.
fn merge_base(root: &Path, base: &str) -> Result<String, String> {
    let tip = crate::base_ref::resolve(root, base)?;
    Ok(crate::git::Git::new(root).merge_base(&tip, "HEAD")?.unwrap_or(tip))
}

/// The `--format` that gives a commit's trailers as git's own parser reads them (ER-42: the one reader, `merge_check::trailers`).
fn trailers_format() -> String {
    format!("--format={}", crate::trailers::TRAILERS_FORMAT)
}

/// The same for the branch's commits together, each led by its sha: the output is empty only when there is no commit, so a branch whose
/// commits carry no trailer still gets its version (and its date moves are found without a trailer).
fn head_format() -> String {
    format!("--format=%H%n{}", crate::trailers::TRAILERS_FORMAT)
}

/// The history of `docs/gates.toml` that date moves are judged against (§3.1), oldest first: every commit of the register along the
/// first parent of the merge base with `base` (a merge into main is one version, carrying the messages of what it brings in), then one more version for HEAD whose message is the messages of all the branch's
/// commits to the register together. A branch that creates the register, or moves several dates over several commits, is judged by
/// its net effect and the trailers anywhere in its commits; the commits already on the base are judged one by one.
pub fn register_history(root: &Path, base: &str) -> Result<Vec<Version>, String> {
    let mb = merge_base(root, base)?;
    let list = Real
        .run(
            "git",
            &["log", "--first-parent", "--reverse", "--format=%H", &mb, "--", "docs/gates.toml"],
            root,
            None,
        )
        .map_err(|e| e.message)?;
    let mut out: Vec<Version> = Vec::new();
    for sha in list.lines() {
        // A commit that deleted the register has no version; one whose register cannot be read is an error, never a skip.
        let Some(text) = register_read(root, sha)? else { continue };
        let mut trailers = Real
            .run("git", &["log", "-1", &trailers_format(), sha], root, None)
            .map_err(|e| format!("git log {sha}: {}", e.message))?;
        // A merge is one version: it carries the messages of the register commits it brings in (`sha^1..sha`).
        if crate::git::Git::new(root).commit_id(&format!("{sha}^2"))?.is_some() {
            let brought = Real
                .run(
                    "git",
                    &["log", &trailers_format(), &format!("{sha}^1..{sha}"), "--", "docs/gates.toml"],
                    root,
                    None,
                )
                .map_err(|e| format!("git log {sha}^1..{sha}: {}", e.message))?;
            trailers.push('\n');
            trailers.push_str(&brought);
        }
        out.push(Version {
            sha: sha.to_string(),
            trailers,
            text,
        });
    }
    if !out.is_empty() {
        let messages = Real
            .run(
                "git",
                &["log", &head_format(), &format!("{mb}..HEAD"), "--", "docs/gates.toml"],
                root,
                None,
            )
            .map_err(|e| e.message)?;
        if !messages.trim().is_empty()
            && let Some(text) = register_read(root, "HEAD")?
        {
            out.push(Version {
                sha: "HEAD".into(),
                trailers: messages,
                text,
            });
        }
    }
    Ok(out)
}

/// What the planner said per file, or why it could not.
type Answers = Result<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>, String>;

/// The names of ci.yml's plan job outputs a plan turns on (what C100 compares with a check's planned lines): `crates`, `ui`,
/// `conformance`, `tools`, `icons`, `paddock_dev`, `c99` and `any_app`.
pub fn outputs_of(plan: &serde_json::Value) -> std::collections::BTreeSet<String> {
    let on = |k: &str| plan[k].as_bool().unwrap_or(false);
    let mut out: std::collections::BTreeSet<String> = ["crates", "ui", "conformance", "tools", "icons"]
        .into_iter()
        .filter(|k| on(k))
        .map(String::from)
        .collect();
    for (key, name) in [("paddockDev", "paddock_dev"), ("c99", "c99")] {
        if on(key) {
            out.insert(name.into());
        }
    }
    if plan["apps"].as_array().is_some_and(|a| !a.is_empty()) {
        out.insert("any_app".into());
    }
    out
}

/// The planner's answers from `./dev plan` itself, in this process: the graphs are read once (`cargo metadata` of every
/// workspace), then one plan per file (the graph planner's), with no workflow narrowing and no file content (a change of the file alone).
pub struct RustPlanner {
    root: PathBuf,
    answers: std::cell::RefCell<Option<Answers>>,
}

impl RustPlanner {
    /// A planner over the repository at `root`.
    pub fn new(root: &Path) -> RustPlanner {
        RustPlanner {
            root: root.to_path_buf(),
            answers: std::cell::RefCell::new(None),
        }
    }
}

impl super::gating::Planner for RustPlanner {
    fn prefetch(&self, files: &[String]) {
        let started = std::time::Instant::now();
        let history = paddock_repo_graph::GitHistory::new(&self.root);
        let run = crate::plan::read_graph(&self.root, &history)
            .map_err(|e| {
                format!(
                    "the planner could not read the graphs for {} files after {} ms: {e}",
                    files.len(),
                    started.elapsed().as_millis()
                )
            })
            .and_then(|graph| {
                crate::plan::planned_each(&self.root, &history, &graph, files)
                    .map(|plans| files.iter().cloned().zip(plans.iter().map(outputs_of)).collect())
                    .map_err(|e| format!("the planner could not plan the {} files: {e}", files.len()))
            });
        *self.answers.borrow_mut() = Some(run);
    }

    fn failure(&self) -> Option<String> {
        self.answers.borrow().as_ref().and_then(|r| r.as_ref().err().cloned())
    }

    fn marks(&self, file: &str) -> Option<std::collections::BTreeSet<String>> {
        match self.answers.borrow().as_ref()? {
            Ok(m) => m.get(file).cloned(),
            // conformance: dropped-error — `failure` gives it to the caller, whose finding names it
            Err(_) => None,
        }
    }
}

/// The planner `dev gates check` and `dev gates list` ask (one constructor for both, so a test can see which planner it is).
pub fn planner(root: &Path) -> RustPlanner {
    RustPlanner::new(root)
}

/// The register at the merge base of `base` and HEAD, so that a branch is compared with the commit it started from and a growing
/// ratchet is caught before the merge (on main itself the base is HEAD, and the nightly has nothing to compare). Falls back to the
/// register at `base` itself when there is no merge base.
///
/// # Errors
/// It is not known what stands there, and why.
pub fn base_register(root: &Path, base: &str) -> Result<String, String> {
    let rev = merge_base(root, base)?;
    // A revision that exists but has no register: the branch creates it, so there is no list that could have grown.
    Ok(register_to_compare(root, &rev)?.unwrap_or_else(|| "version = 1\n".to_string()))
}

#[cfg(test)]
mod tests {
    /// A report that came only in part may lack a finding, or the word that there is no such check.
    #[test]
    fn a_report_that_came_only_in_part_is_not_measured() {
        use crate::gates::register::Count;
        use paddock_proc::{Outcome, Output};
        let ran = |code| Output::fake(Outcome::fake_exit(code), r#"{"findings":[]}"#, "");
        assert_eq!(super::count_of(&ran(0)), Count::Findings(0));
        for cut in [ran(0).cut_stdout(), ran(0).cut_stderr(), ran(1).held(), ran(2).cut_stderr()] {
            let got = super::count_of(&cut);
            assert!(matches!(&got, Count::NotMeasured(why) if why.contains(" output")), "{got:?}");
        }
    }

    #[test]
    fn a_file_of_the_tree_that_cannot_be_read_is_remembered_with_the_reason() {
        let d = tempfile::tempdir().unwrap();
        let tree = GitTree {
            root: d.path().to_path_buf(),
            names: Vec::new(),
            unread: Default::default(),
        };
        std::fs::create_dir(d.path().join("folder")).unwrap();
        std::fs::write(d.path().join("bytes"), [0xff, 0xfe]).unwrap();
        assert_eq!(tree.read("gone"), None);
        assert!(tree.unread().is_empty(), "control: a missing one is no error");
        assert_eq!((tree.read("folder"), tree.read("bytes")), (None, None));
        let names: Vec<String> = tree.unread().into_iter().map(|(file, _)| file).collect();
        assert_eq!(names, ["bytes", "folder"]);
    }

    #[test]
    fn a_hosts_report_is_counted_only_when_it_looked() {
        use crate::gates::register::Count;
        assert_eq!(parse_count(0, r#"{"findings":[]}"#, ""), Count::Findings(0));
        assert_eq!(parse_count(1, r#"{"findings":[{},{}]}"#, ""), Count::Findings(2));
        for code in [2, 6, 7] {
            assert!(
                matches!(parse_count(code, r#"{"findings":[]}"#, "why"), Count::NotMeasured(_)),
                "exit {code} did not look"
            );
        }
        let of = |report: &str| match parse_count(0, report, "") {
            Count::NotMeasured(why) => why,
            other => panic!("{other:?}"),
        };
        assert!(of("not json").contains("is no JSON"));
        assert!(of("{}").contains("no findings list"));
    }

    #[test]
    fn the_rust_hosts_checks_join_the_list_and_the_javascript_one_wins_a_shared_id() {
        let js = r#"[{"id":"C06","file":"a.mjs"},{"id":"C139","file":"b.mjs"}]"#;
        let rust = serde_json::json!([{"id": "C39", "file": "c39.rs"}, {"id": "C139", "file": "c139.rs"}]);
        let merged: serde_json::Value = serde_json::from_str(&super::with_rust_checks(js, &rust)).unwrap();
        let ids: Vec<(&str, &str)> = merged
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["id"].as_str().unwrap(), c["file"].as_str().unwrap()))
            .collect();
        assert_eq!(ids, [("C06", "a.mjs"), ("C39", "c39.rs"), ("C139", "b.mjs")]);
        assert_eq!(super::with_rust_checks("not json", &rust), "not json");
    }

    use super::*;

    /// User decision 336, caller class "gates" (the register history and the base register): a stale `main` still gives the remote's tip
    /// as the merge base. Red before the resolver: it was the stale ref's commit.
    #[test]
    fn the_merge_base_of_the_register_reads_is_the_remotes_tip_not_a_stale_main() {
        let s = crate::base_ref::fixture::stale();
        for base in ["origin/main", "main"] {
            assert_eq!(merge_base(&s.clone, base).unwrap(), s.tip, "base {base}");
        }
    }

    fn git(root: &Path, args: &[&str]) {
        let out = crate::git_env::git().arg("-C").arg(root).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A register with one ratchet whose target release is `target`: the one thing a commit may move only with the user's trailer.
    fn entry(target: &str) -> String {
        format!(
            "version = 1\n[[ratchet]]\nid = \"C13\"\napp = \"debrief\"\nnot_yet = [\"a\"]\nowner = \"o\"\ntarget = \"{target}\"\napproved = \"user\"\n"
        )
    }

    #[test]
    fn a_checkout_without_conformance_is_told_to_disable_the_sparse_checkout_not_given_a_node_error() {
        let dir = tempfile::tempdir().unwrap();
        let e = conformance_list(dir.path()).unwrap_err();
        assert!(
            e.contains("::error::") && e.contains("conformance/") && e.contains("git sparse-checkout disable"),
            "{e}"
        );
        assert!(!e.contains("node must be on PATH"), "{e}");
    }

    /// Without the JavaScript host the Rust host's checks are the list, but only when the contract gives the other one nothing to run.
    #[test]
    fn the_rust_host_answers_alone_only_when_the_contract_gives_the_other_one_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conformance")).unwrap();
        let contract = |only: &str| {
            let text = format!(r#"{{"conformance": {{"app": "p", "root": ".", "only": [{only}], "strict": [], "rust": ["C39"]}}}}"#);
            std::fs::write(dir.path().join("conformance/paddock.ci.json"), text).unwrap();
        };
        contract("");
        let list = conformance_list(dir.path()).unwrap();
        assert!(list.contains(r#""id":"C39""#) && !list.contains(".mjs"), "{list}");
        assert_eq!(count_findings(dir.path(), "C9999"), super::super::register::Count::NotACheck);
        contract(r#""C23""#);
        assert!(conformance_list(dir.path()).unwrap_err().contains("not in this checkout"));
        let count = count_findings(dir.path(), "C9999");
        assert!(matches!(count, super::super::register::Count::NotMeasured(_)), "{count:?}");
        contract("7");
        assert!(conformance_list(dir.path()).unwrap_err().contains("invalid check id"));
    }

    #[test]
    fn main_judges_each_merge_as_one_version_and_a_direct_move_without_a_trailer_fails() {
        use crate::gates::register::ratchet_history;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git_c = |args: &[&str]| git(root, &[&init[..], args].concat());
        let write = |review: &str| {
            std::fs::create_dir_all(root.join("docs")).unwrap();
            std::fs::write(root.join("docs/gates.toml"), entry(review)).unwrap();
        };
        git(root, &["init", "-q", "-b", "main"]);
        write("debrief-v1.2.0");
        git(root, &["add", "."]);
        git_c(&["commit", "-q", "-m", "feat: register"]);
        // a branch moves the date twice (the first commit alone has no trailer; the net move has one)
        git(root, &["checkout", "-q", "-b", "topic"]);
        write("debrief-v1.3.0");
        git_c(&["commit", "-q", "-am", "docs: re-plan"]);
        write("debrief-v1.4.0");
        git_c(&[
            "commit",
            "-q",
            "-am",
            "docs: re-plan again",
            "-m",
            "Gates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.4.0; approved: user",
        ]);
        git(root, &["checkout", "-q", "main"]);
        git_c(&["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"]);
        // on main the merge is ONE version carrying the messages it brings in
        let h = register_history(root, "main").unwrap();
        assert_eq!(h.len(), 2, "{:?}", h.iter().map(|v| &v.trailers).collect::<Vec<_>>());
        assert!(ratchet_history(&h).is_empty(), "{:?}", ratchet_history(&h));
        // a later direct commit on main that moves the date without a trailer is caught
        write("debrief-v1.3.5");
        git_c(&["commit", "-q", "-am", "docs: quiet move"]);
        let h = register_history(root, "main").unwrap();
        assert_eq!(h.len(), 3);
        assert!(
            ratchet_history(&h).iter().any(|p| p.message.contains("without a `Gates-date:")),
            "{:?}",
            ratchet_history(&h)
        );
    }

    #[test]
    fn git_reads_the_trailers_so_a_line_in_prose_or_in_a_subject_approves_nothing() {
        use crate::gates::register::ratchet_history_by_commit;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git_c = |args: &[&str]| git(root, &[&init[..], args].concat());
        let write = |text: String| {
            std::fs::create_dir_all(root.join("docs")).unwrap();
            std::fs::write(root.join("docs/gates.toml"), text).unwrap();
        };
        git(root, &["init", "-q", "-b", "main"]);
        write(entry("debrief-v1.2.0"));
        git(root, &["add", "."]);
        git_c(&["commit", "-q", "-m", "feat: register"]);
        // three moves, each with the approval line written another way: inside prose, as the subject, and as a real trailer
        let t = |old: &str, new: &str| format!("Gates-date: C13 debrief {old} -> {new}; approved: user");
        let moves = [
            (
                "debrief-v1.2.0",
                "debrief-v1.2.1",
                "docs: one".to_string(),
                format!("The line {} is how a move is approved.", t("debrief-v1.2.0", "debrief-v1.2.1")),
            ),
            (
                "debrief-v1.2.1",
                "debrief-v1.2.2",
                t("debrief-v1.2.1", "debrief-v1.2.2"),
                String::new(),
            ),
            (
                "debrief-v1.2.2",
                "debrief-v1.2.3",
                "docs: three".to_string(),
                format!("why\n\n{}", t("debrief-v1.2.2", "debrief-v1.2.3")),
            ),
        ];
        for (_, new, subject, body) in &moves {
            write(entry(new));
            git_c(&["commit", "-q", "-am", subject, "-m", body]);
        }
        let h = register_history(root, "main").unwrap();
        let problems = ratchet_history_by_commit(&h);
        let flagged: Vec<&str> = h
            .iter()
            .map(|v| v.sha.as_str())
            .filter(|sha| problems.iter().any(|(commit, _)| commit == sha))
            .collect();
        let shas = Real.run("git", &["log", "--reverse", "--format=%H"], root, None).unwrap();
        let shas: Vec<&str> = shas.lines().collect();
        assert_eq!(
            flagged,
            [shas[1], shas[2]],
            "prose and subject approve nothing, the real trailer does: {problems:?}"
        );
    }

    #[test]
    fn a_branch_whose_commits_carry_no_trailer_still_has_its_version_so_its_date_move_is_found() {
        use crate::gates::register::ratchet_history;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git_c = |args: &[&str]| git(root, &[&init[..], args].concat());
        let write = |text: String| {
            std::fs::create_dir_all(root.join("docs")).unwrap();
            std::fs::write(root.join("docs/gates.toml"), text).unwrap();
        };
        git(root, &["init", "-q", "-b", "main"]);
        write(entry("debrief-v1.2.0"));
        git(root, &["add", "."]);
        git_c(&["commit", "-q", "-m", "feat: register"]);
        git(root, &["checkout", "-q", "-b", "topic"]);
        write(entry("debrief-v1.3.0"));
        git_c(&["commit", "-q", "-am", "docs: re-plan"]);
        let h = register_history(root, "main").unwrap();
        assert_eq!(h.last().map(|v| v.sha.as_str()), Some("HEAD"), "{h:?}");
        assert!(
            ratchet_history(&h).iter().any(|p| p.message.contains("without a `Gates-date:")),
            "{:?}",
            ratchet_history(&h)
        );
    }

    #[test]
    fn a_trailer_of_a_later_branch_commit_is_still_a_trailer_in_the_joined_messages() {
        use crate::gates::register::ratchet_history;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let git_c = |args: &[&str]| git(root, &[&init[..], args].concat());
        let write = |text: String| {
            std::fs::create_dir_all(root.join("docs")).unwrap();
            std::fs::write(root.join("docs/gates.toml"), text).unwrap();
        };
        git(root, &["init", "-q", "-b", "main"]);
        write(entry("debrief-v1.2.0"));
        git(root, &["add", "."]);
        git_c(&["commit", "-q", "-m", "feat: register"]);
        git(root, &["checkout", "-q", "-b", "topic"]);
        // an earlier commit of the branch touches the register without moving a date, the later one moves it with its trailer
        write(format!("{}# note\n", entry("debrief-v1.2.0")));
        git_c(&["commit", "-q", "-am", "docs: a note"]);
        write(format!("{}# note\n", entry("debrief-v1.3.0")));
        git_c(&[
            "commit",
            "-q",
            "-am",
            "docs: re-plan",
            "-m",
            "Gates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: user",
        ]);
        let h = register_history(root, "main").unwrap();
        assert!(
            ratchet_history(&h).is_empty(),
            "{:?} in {:?}",
            ratchet_history(&h),
            h.last().map(|v| &v.trailers)
        );
    }

    /// Main's register got broken: the branch that repairs it is compared with the one before, not with a text that no reader knows.
    #[test]
    fn the_base_of_a_repair_is_the_newest_register_that_can_be_read() {
        use paddock_testkit::git_fixture;
        let built = git_fixture::template("gates-broken-base", include_str!("edge.rs"), |b, _| {
            let commit = |message: &str| {
                let me = [
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ];
                git(b, &[&me[..], &["commit", "-q", "-m", message]].concat());
            };
            git(b, &["init", "-q", "-b", "main"]);
            git_fixture::lf_only(b);
            std::fs::create_dir_all(b.join("docs")).unwrap();
            for text in ["version = 1\n# whole\n", "[["] {
                std::fs::write(b.join("docs/gates.toml"), text).unwrap();
                git(b, &["add", "."]);
                commit("register");
            }
            git(b, &["checkout", "-q", "--orphan", "broken"]);
            commit("broken from the start");
            git(b, &["checkout", "-q", "-b", "repair", "main"]);
        });
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_fixture::copy_tree(&built, root);
        let (base, said) = crate::log_text::heard(|| base_register(root, "main"));
        assert_eq!(base.as_deref(), Ok("version = 1\n# whole\n"));
        assert!(said.contains("::warning::") && said.contains("not valid TOML"), "{said}");
        assert!(said.contains("can grow back unseen"), "{said}");
        // No version that can be read: an error, and never an empty register.
        git(root, &["checkout", "-q", "broken"]);
        let why = base_register(root, "broken").unwrap_err();
        assert!(why.contains("so is every version before it"), "{why}");
    }

    #[test]
    fn a_branch_is_compared_with_its_merge_base_not_with_the_moved_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        let commit = |msg: &str| git(root, &[&init[..], &["commit", "-q", "-am", msg]].concat());
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/gates.toml"), "version = 1\n# base\n").unwrap();
        git(root, &["add", "."]);
        commit("base");
        git(root, &["checkout", "-q", "-b", "topic"]);
        // main moves on after the branch was cut
        git(root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("docs/gates.toml"), "version = 1\n# main moved\n").unwrap();
        commit("main moves");
        git(root, &["checkout", "-q", "topic"]);
        // good: the merge base is the commit the branch started from
        assert_eq!(base_register(root, "main").unwrap(), "version = 1\n# base\n");
        // bad (what the plain base would give): main's later text
        assert_eq!(register_read(root, "main").unwrap().unwrap(), "version = 1\n# main moved\n");
        // no such revision: nothing to compare with, the caller reports "not measured"
        assert!(base_register(root, "nope").is_err());
        // a revision without a register (the branch creates it): an empty register, nothing could have grown
        git(root, &["checkout", "-q", "--orphan", "bare"]);
        git(root, &["rm", "-rfq", "."]);
        std::fs::write(root.join("x"), "x").unwrap();
        git(root, &["add", "x"]);
        git(root, &[&init[..], &["commit", "-q", "-m", "bare"]].concat());
        assert_eq!(base_register(root, "bare").as_deref(), Ok("version = 1\n"));
        git(root, &["checkout", "-q", "topic"]);
        // the history: the base's commits one by one, then HEAD with the messages of the branch's commits together
        std::fs::write(root.join("docs/gates.toml"), "version = 1\n# topic one\n").unwrap();
        commit("first move");
        std::fs::write(root.join("docs/gates.toml"), "version = 1\n# topic two\n").unwrap();
        git(
            root,
            &[
                &init[..],
                &[
                    "commit",
                    "-q",
                    "-am",
                    "second move",
                    "-m",
                    "Gates-date: x 2026-01-01 -> 2026-02-01; approved: coordinator",
                ],
            ]
            .concat(),
        );
        let h = register_history(root, "main").unwrap();
        assert_eq!(h.len(), 2, "{h:?}");
        assert_eq!(h[0].text, "version = 1\n# base\n");
        assert_eq!(h[1].sha, "HEAD");
        // git's own trailer parser gives the trailers (ER-42), never the prose of the messages
        assert!(
            h[1].trailers.contains("Gates-date: x 2026-01-01") && !h[1].trailers.contains("first move"),
            "{:?}",
            h[1].trailers
        );
        // a branch that creates the register has no history to judge
        assert!(register_history(root, "nope").is_err() || register_history(root, "nope").unwrap().is_empty());
    }

    /// A `blob:none` clone has every commit and listing but only HEAD's file contents; its remote then goes away (the server is out of
    /// reach). The register's old versions cannot be read, and `register_history` must say so, never return the versions it could read
    /// (ER-33: the C100 ratchet check would pass without having looked).
    #[test]
    fn a_register_version_that_cannot_be_read_is_not_measured_never_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        std::fs::create_dir_all(origin.join("docs")).unwrap();
        let commit = |msg: &str| git(&origin, &[&init[..], &["commit", "-q", "-am", msg]].concat());
        git(&origin, &["init", "-q", "-b", "main"]);
        git(&origin, &["config", "uploadpack.allowFilter", "true"]);
        git(&origin, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        for n in 1..=3 {
            std::fs::write(origin.join("docs/gates.toml"), entry(&format!("debrief-v1.{n}.0"))).unwrap();
            git(&origin, &["add", "."]);
            commit(&format!("docs: register {n}"));
        }
        let tip = Real.run("git", &["rev-parse", "HEAD"], &origin, None).unwrap().trim().to_string();
        let url = format!("file://{}", origin.display());
        // With the remote reachable the old versions are fetched on demand: all three read.
        git(dir.path(), &["clone", "-q", "--filter=blob:none", &url, "reachable"]);
        assert_eq!(register_history(&dir.path().join("reachable"), &tip).unwrap().len(), 3);
        // A second clone, then the server goes away: only HEAD's contents are local.
        let clone = dir.path().join("gone");
        git(dir.path(), &["clone", "-q", "--filter=blob:none", &url, "gone"]);
        git(&clone, &["remote", "set-url", "origin", "file:///no/such/server"]);
        let why = register_history(&clone, &tip).expect_err("two of three versions are unreadable: not measured, not a shorter history");
        assert!(why.contains("NOT MEASURED") && why.contains("ci old-versions"), "{why}");
        // The branch's own version is missing, and those of main are there.
        let write = |text: &str| {
            std::fs::write(origin.join("docs/gates.toml"), text).unwrap();
            commit("docs: register");
        };
        write(&entry("debrief-v1.4.0"));
        let reachable = dir.path().join("reachable");
        git(&reachable, &["fetch", "-q", "origin"]);
        git(&reachable, &["remote", "set-url", "origin", "file:///no/such/server"]);
        git(&reachable, &["update-ref", "HEAD", "refs/remotes/origin/main"]);
        let why = register_history(&reachable, &tip).expect_err("the branch's version is unreadable");
        assert!(why.contains("the register at HEAD is NOT MEASURED"), "{why}");
        // The version before a broken one can't be read: which list was there is not known, and the one before that is not taken for it.
        write("[[ # one");
        write("[[ # two");
        git(dir.path(), &["clone", "-q", "--filter=blob:none", &url, "broken"]);
        let broken = dir.path().join("broken");
        git(&broken, &["remote", "set-url", "origin", "file:///no/such/server"]);
        let why = register_to_compare(&broken, "HEAD").unwrap_err();
        assert!(why.contains("NOT MEASURED"), "{why}");
    }

    /// A commit that really deleted the register has no version: that is not an error.
    #[test]
    fn a_commit_that_deleted_the_register_has_no_version_and_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let init = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/gates.toml"), entry("debrief-v1.1.0")).unwrap();
        git(root, &["add", "."]);
        git(root, &[&init[..], &["commit", "-q", "-m", "one"]].concat());
        git(root, &["rm", "-q", "docs/gates.toml"]);
        git(root, &[&init[..], &["commit", "-q", "-m", "delete"]].concat());
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/gates.toml"), entry("debrief-v1.2.0")).unwrap();
        git(root, &["add", "."]);
        git(root, &[&init[..], &["commit", "-q", "-m", "three"]].concat());
        assert_eq!(register_history(root, "main").unwrap().len(), 2);
        assert_eq!(register_read(root, "HEAD~1").unwrap(), None);
    }

    #[test]
    fn the_outputs_of_a_plan_are_the_plan_job_names() {
        let plan = serde_json::json!({"crates": true, "ui": false, "tools": true, "paddockDev": true, "c99": false, "ciImage": true, "apps": ["x"]});
        let got: Vec<String> = outputs_of(&plan).into_iter().collect();
        assert_eq!(got, ["any_app", "crates", "paddock_dev", "tools"]);
        assert!(outputs_of(&serde_json::json!({"apps": []})).is_empty());
    }
}
