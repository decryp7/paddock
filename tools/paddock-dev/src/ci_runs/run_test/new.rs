//! `ci run-test --new`: the Rust tests that this branch adds or changes, run from the pushed branch head before the landing, because twice a
//! new test was green on the Mac and red only in the landing run (a Windows path, root in the Linux container). Each run is the ordinary
//! `ci run-test` of one workspace and one system; the systems run side by side, inside one `--max`. What starts where is [`super::work`]'s to
//! say: Linux and Windows, each test 20 times unless `--stress N` says otherwise; macOS only with `--mac`.
//!
//! A test is named by its workspace, test binary and path inside the binary (module path from the file path and the `mod` blocks, then
//! the name), never by its bare name: `generated_typescript_is_current` exists 24 times in `crates`. It is new when its file at the head
//! holds a path the same file at the base lacks and no other changed file of the same workspace and binary lost the bare name (a move).
//! Limits: `#[path]` modules and a `mod` declared in a file of another folder are not seen (nextest's list then says whether the system built it); a changed
//! item macro call in test code (a file under `tests/`, a `#[cfg(test)]` module: `limit_cases!`, `model_test!`, `proptest!`, whatever its
//! text holds) or elsewhere one that holds a test attribute makes tests that cannot be named, so the command ends "not measured: a changed
//! macro call .. that may make tests", exit 6, even when everything else is green. Only item-level calls count, never one in a function body.
//!
//! This is a preview: the full CI run stays the gate. A test goes to the systems its `cfg` attributes do not rule out (`windows`, `unix`,
//! `target_os`, `not`, `all`, `any`, `test`; any other predicate is undecided and rules nothing out). What a system really built comes from
//! nextest's own list ([`crate::nextest_list`]), and what ran from the run's results file (JUnit), never from the log text. So the report says
//! of each test and system ([`At`]): ran, could not look, not built there, ignored there, or built and without a result. Red anywhere exits 5.
//! Not measured, exit 6: a test that ran on no system or has no result, a list or a run that can't be read. A test that could not look counts
//! as measured only on macOS, whose tools are the user's own, and only when another system looked. Left out, and printed: every unchanged
//! test of a changed file, a move and every script test. No test changed at all exits 0; changed test files with nothing new exit 6.

use super::work::{self, Before, Id, Past, Work};
use super::{CouldNotLook, Os, RunReport, RunTestArgs, StressLog, Verdict};
use crate::ci_runs::client::Client;
use crate::git::Git;
use crate::merge_check::testnames;
use crate::nextest_list::{Listing, Place};
use paddock_cli::{CliError, Exit, Report};
use paddock_env::not_measured::Record;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The systems that a test can be for.
const SYSTEMS: [Os; 3] = [Os::Linux, Os::Windows, Os::Macos];

/// One test the branch adds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NewTest {
    /// The Cargo workspace folder it runs in.
    pub ws: String,
    /// nextest's binary id (`pkg` for the library, `pkg::it` for `tests/it/..`).
    pub binary: String,
    /// The test's path inside the binary, name included.
    pub path: String,
    /// The file it stands in.
    pub file: String,
    /// The systems it is for: those its `cfg` attributes (its own and its modules') do not rule out. A `cfg` this reader cannot decide
    /// (a feature, a `debug_assertions`) rules out nothing; nextest's list then says whether the system built it.
    pub on: Vec<&'static str>,
}

/// What makes a test "unchanged": its attributes (a doc comment aside), signature and block as tokens, so a reformatted or recommented
/// test is the same and an edited body, a removed `#[ignore]`, an added `#[should_panic]` or another `#[values]` is not.
fn fingerprint(f: &syn::ItemFn) -> String {
    use quote::ToTokens;
    let attrs: Vec<String> = f
        .attrs
        .iter()
        .filter(|a| !a.path().is_ident("doc"))
        .map(|a| a.to_token_stream().to_string())
        .collect();
    format!("{} {} {}", attrs.join(" "), f.sig.to_token_stream(), f.block.to_token_stream())
}

/// A test path, the systems it is for and its fingerprint (`fingerprint`: attributes without doc comments, signature and block), so an
/// edited test differs and a reformatted or recommented one does not.
type Placed = (String, Vec<&'static str>, String);

/// The value of a `cfg` predicate on `os`: `None` when it cannot be decided here.
fn cfg_value(m: &syn::Meta, os: &str) -> Option<bool> {
    match m {
        syn::Meta::Path(p) => match p.get_ident()?.to_string().as_str() {
            "windows" => Some(os == "windows"),
            "unix" => Some(os != "windows"),
            "test" => Some(true),
            _ => None,
        },
        syn::Meta::NameValue(nv) if nv.path.is_ident("target_os") => match &nv.value {
            syn::Expr::Lit(l) => match &l.lit {
                syn::Lit::Str(v) => Some(v.value() == os),
                _ => None,
            },
            _ => None,
        },
        syn::Meta::NameValue(_) => None,
        syn::Meta::List(l) => {
            let inner = l
                .parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                .ok()?;
            let vals: Vec<Option<bool>> = inner.iter().map(|m| cfg_value(m, os)).collect();
            match l.path.get_ident()?.to_string().as_str() {
                "not" if vals.len() == 1 => vals[0].map(|b| !b),
                "all" if vals.contains(&Some(false)) => Some(false),
                "all" if vals.iter().all(|v| *v == Some(true)) => Some(true),
                "any" if vals.contains(&Some(true)) => Some(true),
                "any" if vals.iter().all(|v| *v == Some(false)) => Some(false),
                _ => None,
            }
        }
    }
}

/// `#[cfg(test)]` (or `#![cfg(test)]`): the item and everything in it is test code. `cfg(not(test))` is not.
fn is_cfg_test(a: &syn::Attribute) -> bool {
    a.path().is_ident("cfg") && matches!(a.parse_args::<syn::Meta>(), Ok(syn::Meta::Path(p)) if p.is_ident("test"))
}

/// The exit once changed macros that hold tests were found: a test a macro makes cannot be named, so what ran says nothing about it and
/// the result is never better than not measured; red stays red.
pub fn raise_for_unseen(exit: Exit, unseen: &[String]) -> Exit {
    if !unseen.is_empty() && exit == Exit::Ok {
        Exit::NotMeasured
    } else {
        exit
    }
}

/// The systems of `on` that the `cfg` attributes in `attrs` do not rule out.
fn narrow(attrs: &[syn::Attribute], on: &[&'static str]) -> Vec<&'static str> {
    on.iter()
        .copied()
        .filter(|os| {
            attrs
                .iter()
                .filter(|a| a.path().is_ident("cfg"))
                .all(|a| a.parse_args::<syn::Meta>().ok().and_then(|m| cfg_value(&m, os)) != Some(false))
        })
        .collect()
}

/// What the diff holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The tests to run.
    pub new: Vec<NewTest>,
    /// What is left out, one line each.
    pub left_out: Vec<String>,
    /// Changed item macros that hold a test attribute, one line each: the tests they generate cannot be seen, so the run is not measured.
    pub unseen: Vec<String>,
}

/// Collects the tests of `items` into `out`; the text of each item macro that holds a test attribute (`proptest! { #[test] fn .. }`: the
/// tests it generates are not seen here) into `macros`.
fn walk(items: &[syn::Item], prefix: &[String], on: &[&'static str], test_code: bool, out: &mut Vec<Placed>, macros: &mut Vec<String>) {
    use crate::merge_check::testnames::is_test;
    for item in items {
        match item {
            // An item-level macro call can make tests (`proptest!`, `limit_cases!`, `model_test!`, `#[tokio::test]` in a macro): in test
            // code every one is reported, whatever its text holds; elsewhere one that holds a test attribute. A call inside a function body
            // is not here (the walk does not enter bodies), and a `macro_rules!` definition makes nothing by itself.
            syn::Item::Macro(m) if !m.mac.path.is_ident("macro_rules") => {
                let text = m.mac.tokens.to_string();
                if test_code || ["[test]", "[rstest", "[test_case"].iter().any(|t| text.contains(t)) {
                    let name = m.mac.path.segments.last().map_or(String::new(), |s| s.ident.to_string());
                    macros.push(format!("{name}! {text}"));
                }
            }
            syn::Item::Fn(f) if is_test(&f.attrs) => {
                out.push((
                    prefix
                        .iter()
                        .cloned()
                        .chain([f.sig.ident.to_string()])
                        .collect::<Vec<_>>()
                        .join("::"),
                    narrow(&f.attrs, on),
                    fingerprint(f),
                ));
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk(
                        inner,
                        &prefix.iter().cloned().chain([m.ident.to_string()]).collect::<Vec<_>>(),
                        &narrow(&m.attrs, on),
                        test_code || m.attrs.iter().any(is_cfg_test),
                        out,
                        macros,
                    );
                }
            }
            _ => {}
        }
    }
}

/// The test paths of a Rust file whose module path from the file is `module` (`a::b`, or empty).
fn rust_tests(text: &str, module: &str, test_code: bool) -> Result<(Vec<Placed>, Vec<String>), String> {
    let file = syn::parse_file(text).map_err(|e| format!("does not parse as Rust: {e}"))?;
    let prefix: Vec<String> = module.split("::").filter(|p| !p.is_empty()).map(str::to_string).collect();
    let mut out = Vec::new();
    let all: Vec<&'static str> = SYSTEMS.iter().map(|o| o.input()).collect();
    // The file's own inner attributes (`#![cfg(unix)]`) rule systems out for every test in it.
    let mut macros = Vec::new();
    walk(
        &file.items,
        &prefix,
        &narrow(&file.attrs, &all),
        test_code || file.attrs.iter().any(is_cfg_test),
        &mut out,
        &mut macros,
    );
    Ok((out, macros))
}

/// Where a file's tests run: workspace folder, test binary id and the file's module path; `None` for a file that is no unit or integration
/// test source (a bench, an example, a build script).
fn locate(git: &Git, rev: &str, path: &str) -> Result<Option<(String, String, String)>, String> {
    let (mut dir, mut package) = (path.rsplit_once('/').map_or("", |(d, _)| d), None::<(String, &str)>);
    while !dir.is_empty() {
        if let Some(t) = git
            .text_at(rev, &format!("{dir}/Cargo.toml"))?
            .and_then(|t| t.parse::<toml::Table>().ok())
        {
            if package.is_none()
                && let Some(n) = t.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str())
            {
                package = Some((n.to_string(), dir));
            }
            if t.contains_key("workspace") {
                let Some((pkg, pkg_dir)) = package else { return Ok(None) };
                let rel = path.strip_prefix(&format!("{pkg_dir}/")).unwrap_or(path);
                let module = |r: &str| {
                    let mut p: Vec<&str> = r.trim_end_matches(".rs").split('/').filter(|c| !c.is_empty()).collect();
                    if matches!(p.last(), Some(&("mod" | "main" | "lib"))) {
                        p.pop();
                    }
                    p.join("::")
                };
                let id = |kind: &str, name: &str| {
                    paddock_repo_graph::CargoTarget {
                        package: pkg.clone(),
                        dir: pkg_dir.to_string(),
                        name: name.to_string(),
                        kinds: vec![kind.to_string()],
                        src_path: String::new(),
                        doctest: false,
                    }
                    .binary_id()
                };
                // The naming is the graph's own (`CargoTarget::binary_id`): `pkg`, `pkg::it`, `pkg::bin/name`. A module of a package that
                // has a binary only is read as the library's: its test shows as "did not run" when that is wrong.
                let (binary, module) = if let Some(r) = rel.strip_prefix("src/bin/") {
                    let (name, rest) = r.split_once('/').unwrap_or((r.trim_end_matches(".rs"), ""));
                    (id("bin", name), module(rest))
                } else if rel == "src/main.rs" {
                    (id("bin", &pkg), String::new())
                } else if let Some(r) = rel.strip_prefix("src/") {
                    (id("lib", &pkg), module(r))
                } else if let Some(r) = rel.strip_prefix("tests/") {
                    let (name, rest) = r.split_once('/').unwrap_or((r.trim_end_matches(".rs"), ""));
                    (id("test", name), module(rest))
                } else {
                    (None, String::new())
                };
                return Ok(binary.map(|b| (dir.to_string(), b, module)));
            }
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
    Ok(None)
}

fn bare(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The commit the branch left `base` at: the diff is taken from there, never from today's `base`, which may hold other people's tests.
pub fn fork_point(git: &Git, base: &str, head: &str) -> Result<String, String> {
    git.merge_base(base, head)?
        .ok_or_else(|| format!("{base} and {head} have no common commit"))
}

/// A changed Rust file: where it runs and its test paths at the base and at the head.
struct Changed {
    path: String,
    place: (String, String),
    before: Vec<Placed>,
    after: Vec<Placed>,
}

/// The tests the branch adds between `base` and `head`, and what it leaves out.
pub fn added_tests(git: &Git, base: &str, head: &str) -> Result<Found, String> {
    let (mut found, mut files) = (Found::default(), Vec::new());
    for p in git.changed_paths(base, head)? {
        if p.ends_with(".rs") {
            let place = locate(git, head, &p)?.or(locate(git, base, &p)?);
            let module = place.as_ref().map_or(String::new(), |l| l.2.clone());
            // A file under a `tests/` folder is test code whatever it holds.
            let in_tests_dir = p.split('/').any(|c| c == "tests");
            let tests = |rev: &str| -> Result<(Vec<Placed>, Vec<String>), String> {
                git.text_at(rev, &p)?.map_or(Ok(Default::default()), |t| {
                    rust_tests(&t, &module, in_tests_dir).map_err(|e| format!("{p}: {e}"))
                })
            };
            let ((before, macros_before), (after, macros_after)) = (tests(base)?, tests(head)?);
            for m in macros_after.iter().filter(|m| !macros_before.contains(m)) {
                let name = m.split_once('!').map_or("", |(n, _)| n);
                found.unseen.push(format!(
                    "{p}: a changed macro call `{name}!` that may make tests ({} characters of macro text)",
                    m.len()
                ));
            }
            match place {
                _ if before.is_empty() && after.is_empty() => {}
                Some((ws, binary, _)) => files.push(Changed {
                    path: p,
                    place: (ws, binary),
                    before,
                    after,
                }),
                None => found.left_out.push(format!(
                    "{p}: {} test(s) in a file that is no unit or integration test source",
                    after.len()
                )),
            }
        } else if testnames::is_source(&p) {
            let n = git.text_at(head, &p)?.map_or(Ok(Vec::new()), |t| testnames::names(&p, &t))?;
            if !n.is_empty() {
                found.left_out.push(format!("{p}: {} script test(s), not run by nextest", n.len()));
            }
        }
    }
    // What each file lost: a test that appears in another file of the same binary with the same name, systems and fingerprint moved;
    // one that was edited on the way is a test like any other change.
    let lost: Vec<Vec<(&str, &Vec<&'static str>, &str)>> = files
        .iter()
        .map(|f| {
            f.before
                .iter()
                .filter(|n| !f.after.iter().any(|a| bare(&a.0) == bare(&n.0)))
                .map(|n| (bare(&n.0), &n.1, n.2.as_str()))
                .collect()
        })
        .collect();
    for (i, f) in files.iter().enumerate() {
        let mut left = 0;
        for (path, on, body) in &f.after {
            let earlier = f.before.iter().find(|b| b.0 == *path);
            // Unchanged: the same fingerprint and no system added (a `cfg` that rules out fewer brings the test to a new system).
            if earlier.is_some_and(|b| b.2 == *body && on.iter().all(|os| b.1.contains(os))) {
                left += 1;
            } else if earlier.is_none()
                && lost.iter().enumerate().any(|(j, l)| {
                    j != i
                        && files[j].place == f.place
                        && l.iter()
                            .any(|(n, lon, lfp)| *n == bare(path) && *lfp == body.as_str() && on.iter().all(|os| lon.contains(os)))
                })
            {
                found.left_out.push(format!("{}: moved test {path} (not new)", f.path));
            } else {
                found.new.push(NewTest {
                    ws: f.place.0.clone(),
                    binary: f.place.1.clone(),
                    path: path.clone(),
                    file: f.path.clone(),
                    on: on.clone(),
                });
            }
        }
        if left > 0 {
            found.left_out.push(format!(
                "{}: {left} test(s) with an unchanged body (helpers they call are not compared)",
                f.path
            ));
        }
    }
    found.new.sort();
    Ok(found)
}

/// The filterset that names exactly `tests`, all of one workspace: each binary with the paths of its tests.
pub fn filter_for(tests: &[NewTest]) -> String {
    let binaries: BTreeSet<&str> = tests.iter().map(|t| t.binary.as_str()).collect();
    let clause = |b: &&str| {
        let here = tests.iter().filter(|t| t.binary == **b);
        let paths: Vec<&str> = here.map(|t| t.path.as_str()).collect();
        format!("(binary_id(={b}) & test(/^({})$/))", paths.join("|"))
    };
    binaries.iter().map(clause).collect::<Vec<_>>().join(" | ")
}

impl NewTest {
    /// The test as nextest names it.
    pub fn id(&self) -> Id {
        (self.binary.clone(), self.path.clone())
    }

    /// Whether its `cfg` lets it be on `os`.
    pub fn is_for(&self, os: Os) -> bool {
        self.on.contains(&os.input())
    }
}

/// What came of the runs of one system and workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The run could not be made or read.
    NotMeasured(String),
    /// No new test is for this system (its `cfg` rules it out): no run was made.
    NotForSystem,
    /// They delete or end things, so they never run on the user's own Mac.
    KeptOff,
    /// An earlier run answers for them, so they are not started again.
    Before(Box<Before>),
    /// A run finished.
    Ran(Box<Seen>),
}

/// What a finished run did with its tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    /// The tests that the results file (JUnit) shows ran.
    pub ran: BTreeSet<Id>,
    /// What the system built, or why that is not known.
    pub built: Result<Listing, String>,
    /// The tests that could not look.
    pub blind: Vec<Record>,
    /// Whether the record of the tests that could not look was read whole. Without it, "ran" doesn't say "looked".
    pub asked: bool,
}

impl Did {
    /// Whether the test said that it could not look.
    pub fn is_blind(&self, (binary, path): &Id) -> bool {
        self.blind.iter().any(|r| super::is_of(r, binary, path))
    }

    fn at(&self, t: &NewTest) -> At {
        if self.ran.contains(&t.id()) {
            return if self.is_blind(&t.id()) { At::Blind } else { At::Ran };
        }
        match self.built.as_ref().map(|l| l.place(&t.binary, &t.path)) {
            Err(_) | Ok(Place::NotAsked) => At::NotKnown,
            Ok(Place::NotBuilt | Place::NoProgram) => At::NotBuilt,
            Ok(Place::Built(case)) if case.ignored => At::Ignored,
            Ok(Place::Built(_)) => At::NoResult,
        }
    }
}

/// What a finished run shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The run id.
    run: u64,
    /// Its verdict.
    verdict: Verdict,
    /// What it did with the tests.
    did: Did,
    /// Nothing else keeps the run from being green ([`RunReport::only_blind`]).
    only_blind: bool,
    /// Whether the run tested the commit that was checked.
    same_head: bool,
    /// The failing tests with their first error.
    failures: Vec<String>,
    /// Why the run is not measured, and each test that could not look with its reason.
    notes: Vec<String>,
}

impl Seen {
    /// Whether the system built nothing that the filter takes: there was nothing to run, and nextest's refusal of an empty run is no failure.
    fn nothing_to_run(&self) -> bool {
        self.did.ran.is_empty() && self.failures.is_empty() && self.did.built.as_ref().is_ok_and(|l| l.taken().next().is_none())
    }
}

/// One system and workspace: the tests named and the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The system.
    pub os: Os,
    /// The workspace folder.
    pub ws: String,
    /// The new tests of the workspace, those that are not for this system too.
    pub named: Vec<NewTest>,
    /// The outcome.
    pub outcome: Outcome,
}

/// What one system did with one new test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum At {
    /// It ran, whatever came of it.
    Ran,
    /// It ran and said that it could not look.
    Blind,
    /// No run was made, because the test's `cfg` rules the system out.
    NotFor,
    /// No run was made, because it deletes or ends things and the system is the user's own Mac.
    KeptOff,
    /// The system didn't build it.
    NotBuilt,
    /// It has `#[ignore]` there.
    Ignored,
    /// It was built, and there is no result of it.
    NoResult,
    /// The run or its list says nothing about it.
    NotKnown,
}

impl Cell {
    /// The cell of `tests`, which are of one workspace and at least one.
    pub fn of(os: Os, tests: Vec<NewTest>, outcome: Outcome) -> Cell {
        Cell {
            os,
            ws: tests.first().map(|t| t.ws.clone()).unwrap_or_default(),
            named: tests,
            outcome,
        }
    }

    /// What its run did, when there is one.
    fn did(&self) -> Option<&Did> {
        match &self.outcome {
            Outcome::NotForSystem | Outcome::KeptOff | Outcome::NotMeasured(_) => None,
            Outcome::Before(b) => Some(&b.did),
            Outcome::Ran(seen) => Some(&seen.did),
        }
    }

    fn at(&self, t: &NewTest) -> At {
        match (self.did(), &self.outcome) {
            (Some(did), _) => did.at(t),
            (None, Outcome::NotForSystem) => At::NotFor,
            (None, Outcome::KeptOff) => At::KeptOff,
            (None, _) => At::NotKnown,
        }
    }

    /// The tests that ran, whatever came of it.
    fn ran(&self) -> impl Iterator<Item = &NewTest> {
        self.named.iter().filter(|t| matches!(self.at(t), At::Ran | At::Blind))
    }

    /// Whether `t` ran here and looked.
    fn looked(&self, t: &NewTest) -> bool {
        self.did().is_some_and(|d| d.asked) && self.named.contains(t) && self.at(t) == At::Ran
    }

    /// The lines that name the tests that did not run here, by what became of them and by file.
    fn absent(&self) -> Vec<String> {
        let mut by: BTreeMap<(At, &str, bool), Vec<&str>> = BTreeMap::new();
        for t in &self.named {
            let ruled_out = !t.is_for(self.os);
            by.entry((self.at(t), t.file.as_str(), ruled_out)).or_default().push(&t.path);
        }
        let os = self.os.input();
        by.into_iter()
            .filter_map(|((at, file, ruled_out), tests)| {
                let (what, why) = match at {
                    // The Mac's left-out tests have a line of their own ([`judge`]).
                    At::Ran | At::Blind | At::KeptOff => return None,
                    At::NotFor => (format!("not for {os}"), "its cfg rules this system out, so nothing was started"),
                    At::NotBuilt if ruled_out => (format!("not built on {os}"), "its cfg rules this system out"),
                    At::NotBuilt => (
                        format!("not built on {os}"),
                        "no cfg in the file says so: look at the `mod` line that brings the file in",
                    ),
                    At::Ignored => (format!("ignored on {os}"), "it has #[ignore] there"),
                    At::NoResult => (
                        format!("not measured on {os}"),
                        "built there, and the results file does not hold it",
                    ),
                    At::NotKnown if ruled_out => return None,
                    At::NotKnown => (format!("not measured on {os}"), "whether it was built there is not known"),
                };
                Some(format!("{what}: {file}: {} ({why})", tests.join(", ")))
            })
            .collect()
    }
}

/// Whether what `cell` lacks may be passed over: it is the user's own Mac, whose tools CI doesn't set up, and each test that could not look
/// there looked on another system.
fn excused(cell: &Cell, only_blind: bool, cells: &[Cell]) -> bool {
    let looked = |t: &NewTest| cells.iter().any(|o| o.looked(t));
    let mut blind = cell.named.iter().filter(|t| cell.at(t) == At::Blind);
    cell.os == Os::Macos && only_blind && blind.all(looked)
}

/// The lines and the exit of the whole command: red (5) before not measured (6) before ok. The last line sums up where the tests ran.
pub fn judge(cells: &[Cell]) -> (Vec<String>, Exit) {
    let (mut lines, mut red, mut bad) = (Vec::new(), false, false);
    for c in cells {
        let at = format!("{} {}", c.os.input(), c.ws);
        match &c.outcome {
            Outcome::NotMeasured(why) => {
                bad = true;
                lines.push(format!("{at}: not measured: {why}"));
            }
            Outcome::NotForSystem => lines.push(format!("{at}: no new test is for this system")),
            Outcome::KeptOff => {
                let names: Vec<&str> = c.named.iter().map(|t| t.path.as_str()).collect();
                lines.push(format!(
                    "{at}: {} left out on the Mac: tests of code that deletes or ends things, which only Linux and Windows run: {}",
                    names.len(),
                    names.join(", ")
                ));
            }
            Outcome::Before(b) => {
                let names: Vec<&str> = c.ran().map(|t| t.path.as_str()).collect();
                lines.push(format!(
                    "{at}: {} ran there before (run {}, {}), not red and unchanged since, so not started again: {}",
                    names.len(),
                    b.run,
                    crate::git::short(&b.head),
                    names.join(", ")
                ));
                let blind = c.named.iter().filter(|t| c.at(t) == At::Blind);
                lines.extend(blind.map(|t| format!("  {} {}: could not look there", t.binary, t.path)));
                bad |= !excused(c, true, cells);
            }
            Outcome::Ran(seen) => {
                let ran = c.ran().count();
                let of = format!("(run {}): {ran} of {} ran", seen.run, c.named.len());
                let accepted = excused(c, seen.only_blind, cells);
                lines.push(match &seen.verdict {
                    _ if seen.nothing_to_run() => format!(
                        "{at}: nothing to run (run {}): it built none of these tests, or ignores them",
                        seen.run
                    ),
                    Verdict::Green => format!("{at}: green {of}"),
                    Verdict::Red => format!("{at}: red {of}"),
                    Verdict::NotMeasured(_) if accepted => {
                        format!("{at}: green {of}; what could not look there looked on another system")
                    }
                    Verdict::NotMeasured(_) => format!("{at}: not measured {of}"),
                });
                if !seen.same_head {
                    lines.push(format!("{at}: the run tested another commit than the one checked"));
                }
                if let Err(why) = &seen.did.built {
                    lines.push(format!("{at}: not measured: which of these tests it built is not known: {why}"));
                }
                if !seen.nothing_to_run() {
                    lines.extend(seen.failures.iter().chain(&seen.notes).map(|f| format!("  {f}")));
                }
                red |= seen.verdict == Verdict::Red && !seen.nothing_to_run();
                bad |= !(seen.verdict == Verdict::Green || seen.nothing_to_run() || accepted) || !seen.same_head || seen.did.built.is_err();
            }
        }
        // A test whose `cfg` rules the system out isn't missed there.
        bad |= c.named.iter().any(|t| match c.at(t) {
            At::NoResult => true,
            At::NotKnown => t.is_for(c.os),
            At::Ran | At::Blind | At::NotFor | At::KeptOff | At::NotBuilt | At::Ignored => false,
        });
        lines.extend(c.absent());
    }
    // Each new test once, with the systems it ran on.
    let mut places: BTreeMap<Vec<&str>, Vec<&NewTest>> = BTreeMap::new();
    let tests: BTreeSet<&NewTest> = cells.iter().flat_map(|c| &c.named).collect();
    for t in &tests {
        let on = cells.iter().filter(|c| c.ran().any(|ran| ran == *t));
        places.entry(on.map(|c| c.os.input()).collect()).or_default().push(t);
    }
    if let Some(nowhere) = places.get(&Vec::new()) {
        bad = true;
        let names: Vec<String> = nowhere.iter().map(|t| format!("{}: {} {}", t.ws, t.binary, t.path)).collect();
        lines.push(format!("ran on no system: {}", names.join(", ")));
    }
    let sums: Vec<String> = places
        .iter()
        .rev()
        .map(|(on, tests)| match &on[..] {
            [] => format!("{} on no system", tests.len()),
            [one] => format!("{} on {one} only", tests.len()),
            on => format!("{} on {}", tests.len(), on.join(", ")),
        })
        .collect();
    lines.push(format!("{} new tests: {}", tests.len(), sums.join("; ")));
    let exit = if red {
        Exit::Findings
    } else if bad {
        Exit::NotMeasured
    } else {
        Exit::Ok
    };
    (lines, exit)
}

/// What a finished run says, for the commit `head` that was checked.
fn outcome_of(report: &RunReport, head: &str) -> Outcome {
    let mut seen = Seen {
        run: report.run,
        verdict: report.verdict.clone(),
        did: Did::of(report),
        only_blind: report.only_blind,
        same_head: report.head == head,
        failures: failures(&report.stress),
        notes: notes(report),
    };
    if let Err(why) = &report.ran {
        if report.verdict == Verdict::Red {
            // It is red either way, so the log's names do.
            seen.did.ran = report.stress.tests.keys().cloned().collect();
        } else if !seen.nothing_to_run() {
            return Outcome::NotMeasured(format!("the results file of run {} could not be read: {why}", report.run));
        }
    }
    Outcome::Ran(Box::new(seen))
}

/// The whole answer: what is left out first, the sum and the Mac's line last.
fn end(found: &Found, works: &[Work], cells: &[Cell], mac: Option<String>) -> (Vec<String>, Exit) {
    let left = found.left_out.iter().map(|l| format!("left out: {l}"));
    let unseen = found.unseen.iter().map(|l| format!("not measured: {l}"));
    let why = works.iter().flat_map(|w| w.why.clone());
    let (judged, exit) = judge(cells);
    let lines = left.chain(unseen).chain(why).chain(judged).chain(mac).collect();
    (lines, raise_for_unseen(exit, &found.unseen))
}

/// Each failure with its first error; one that the results file counts and the log does not list is named too, never silent.
fn failures(stress: &StressLog) -> Vec<String> {
    let mut out = Vec::new();
    for ((binary, test), runs) in &stress.tests {
        for f in &runs.failures {
            let error = f.error.as_deref().unwrap_or("first error not in the log; read the job log");
            out.push(format!("{binary} {test}: {} {error}", f.status));
        }
        if runs.unlisted_failures > 0 {
            out.push(format!("{binary} {test}: failed (in the results file, no error text in the log)"));
        }
    }
    out
}

/// Why the run is not measured, each test that could not look with its reason, and that nobody asked when so.
fn notes(report: &RunReport) -> Vec<String> {
    let mut out = Vec::new();
    if let Verdict::NotMeasured(why) = &report.verdict {
        out.push(why.clone());
    }
    let blind = report.not_measured.tests();
    out.extend(
        blind
            .iter()
            .map(|r| format!("{} {}: could not look: {}", r.package, r.test, r.reason)),
    );
    if !matches!(report.not_measured, CouldNotLook::Asked(_)) {
        out.extend(report.not_measured.unread());
    }
    out
}

fn not_measured(what: String, next: &str) -> CliError {
    CliError::new(Exit::NotMeasured, format!("not measured: {what}")).with_hint(next)
}

/// `ci run-test --new`.
pub fn command(a: &RunTestArgs) -> Result<Report, CliError> {
    let started = Instant::now();
    let max = crate::wait::parse_duration(&a.max).map_err(CliError::usage)?;
    let stress = super::new_stress(a).map_err(CliError::usage)?;
    let root = a
        .root
        .clone()
        .or_else(crate::ci_runs::root_here)
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let git = Git::new(&root);
    let branch = super::branch(&a.git_ref).map_err(CliError::usage)?;
    if a.mac {
        super::refuse_proof_on_mac(Os::Macos, &branch).map_err(CliError::usage)?;
    }
    let head = git
        .text(&["rev-parse", "HEAD"])
        .map_err(|e| not_measured(e.to_string(), "Run it inside the branch's checkout."))?
        .trim()
        .to_string();
    let pushed = git
        .commit_id(&format!("refs/remotes/origin/{branch}"))
        .map_err(|why| not_measured(why, "Run `git status` in the branch's checkout."))?;
    if pushed.as_deref() != Some(head.as_str()) {
        return Err(not_measured(
            format!(
                "origin/{branch} is not the checkout's HEAD ({}): the run tests the pushed commit",
                crate::git::short(&head)
            ),
            "Push the branch as it stands, `git fetch origin`, then run it again.",
        ));
    }
    let base = a.base.clone().unwrap_or_else(|| "origin/main".to_string());
    let fork = fork_point(&git, &base, &head).map_err(|e| not_measured(e, "Fetch the base (`git fetch origin`) and run it again."))?;
    let found = added_tests(&git, &fork, &head)
        .map_err(|e| not_measured(e, "Fix the file it names, or run the tests by hand with `ci run-test --filter`."))?;
    if found.new.is_empty() {
        let left = found.left_out.iter().map(|l| format!("left out: {l}"));
        let unseen = found.unseen.iter().map(|l| format!("not measured: {l}"));
        let left: Vec<String> = left.chain(unseen).collect();
        let text = format!("no new Rust test between {base} and the branch head\n{}", left.join("\n"));
        let exit = if left.is_empty() { Exit::Ok } else { Exit::NotMeasured };
        return Ok(Report::new(json!({"new": 0, "left_out": found.left_out}), text.trim_end()).with_exit(exit));
    }
    let past = {
        let token = crate::ci_runs::token_from(crate::process_env::var("GITEA_TOKEN"))?;
        let mut http = crate::wait::begin(max).http;
        let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
        past(&mut client, a.mac, &git, &branch, &head, &found.new, stress)
    };
    let works = work::works(&found.new, stress, a.mac, &past);
    // Each system goes through its own list of runs, all inside the one deadline: a slow one never holds the others up, and one command takes
    // one place of a system's runner.
    let runs_on = &|work: &Work| -> Vec<Cell> {
        let one = |run: &work::Run| {
            let outcome = match max.checked_sub(started.elapsed()).filter(|d| !d.is_zero()) {
                None => Outcome::NotMeasured("--max passed before this run could start".to_string()),
                Some(left) => match super::run_one(&sub_args(a, work.os, run, left)) {
                    Ok((_, _, report)) => outcome_of(&report, &head),
                    Err(e) => Outcome::NotMeasured(e.text()),
                },
            };
            Cell::of(work.os, run.tests.clone(), outcome)
        };
        work.cells.iter().cloned().chain(work.runs.iter().map(one)).collect()
    };
    let cells: Vec<Cell> = std::thread::scope(|sc| {
        let handles: Vec<_> = works.iter().map(|w| (w.os, sc.spawn(move || runs_on(w)))).collect();
        let lost = |os| work::unknown(os, &found.new, "the thread of this system's runs panicked");
        handles
            .into_iter()
            .flat_map(|(os, h)| h.join().unwrap_or_else(|_| lost(os)))
            .collect()
    });
    // A measurement branch never runs on the Mac, so there is nothing to say of it.
    let mac = (!a.mac && crate::trailers::measurement_refusal(&branch).is_none()).then(|| {
        let base = a.base.as_ref().map(|b| format!(" --base {b}")).unwrap_or_default();
        let command = format!("./dev ci run-test --new --mac{base} --ref {branch} --max {}", a.max);
        work::mac_line(&past.mac, &command)
    });
    let (lines, exit) = end(&found, &works, &cells, mac);
    Ok(Report::new(json!({"results": lines}), lines.join("\n")).with_exit(exit))
}

/// What the earlier runs of the branch did on each system. Linux and Windows are asked only with `--mac`, whose own work is the Mac's: what has
/// a whole result on this commit isn't run again there. What can't be read of them is simply run.
pub(super) fn past(client: &mut Client, mac: bool, git: &Git<'_>, branch: &str, head: &str, tests: &[NewTest], stress: u32) -> Past {
    let mut runs = match work::runs_of(client, branch) {
        Ok(runs) => runs,
        Err(why) => {
            return Past {
                ci: BTreeMap::new(),
                mac: Err(why),
            };
        }
    };
    runs.retain(|r| r.finished());
    let mut ci = BTreeMap::new();
    for os in [Os::Linux, Os::Windows].into_iter().filter(|_| mac) {
        // per-item: the runs of this commit, two or three
        let here = runs.iter().filter(|r| r.head_sha == head).map(|r| work::before(client, r, os));
        let whole = here.filter_map(|b| b.map(|b| b.and_then(|b| b.stands_for(head, stress))).transpose());
        let plan = work::plan(tests, whole, |_| Ok(BTreeSet::new()));
        let not_known = format!("what ran on {} is not known, so all of it runs", os.input());
        ci.extend(crate::log_text::or_warn(plan, &not_known).map(|p| (os.input(), p)));
    }
    // per-item: newest first, and only until each test is decided
    let before = runs.iter().map(|r| work::before(client, r, Os::Macos));
    let mac = work::plan_mac(tests, before.filter_map(Result::transpose), |then| {
        if !git.has_commit(then)? {
            return Err(format!(
                "the commit {then} that ran there is not in this checkout (`git fetch origin {then}`)"
            ));
        }
        let changed = added_tests(git, then, head)?;
        Ok(changed.new.iter().map(NewTest::id).collect())
    });
    Past { ci, mac }
}

/// The ordinary `run-test` on `os` that makes `run`.
pub(super) fn sub_args(a: &RunTestArgs, os: Os, run: &work::Run, left: Duration) -> RunTestArgs {
    RunTestArgs {
        os: Some(os),
        workspace: run.tests.first().map(|t| t.ws.clone()),
        filter: Some(run.filter.clone()),
        stress: Some(run.stress),
        rehearsal: false,
        own_tool: a.own_tool,
        new: false,
        mac: false,
        base: None,
        git_ref: a.git_ref.clone(),
        max: crate::wait::fmt_duration(left),
        repo: a.repo.clone(),
        server: a.server.clone(),
        root: a.root.clone(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::path::Path;

    fn git_in(dir: &Path, args: &[&str]) {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// `main`: a workspace `ws` of the packages `a` (a test `same_name`) and `b` (a test `old`). The branch `fix/x` adds `same_name` to
    /// `b` (the name exists in `a`: it is new), a test to `a`, and moves `old` to another file of `b`.
    pub fn repo() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("run-new-tests-6", include_str!("new.rs"), |build, _| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            for (k, v) in [("user.name", "t"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
                git_in(build, &["config", k, v]);
            }
            let w = |p: &str, s: &str| {
                std::fs::create_dir_all(build.join(p).parent().unwrap()).unwrap();
                std::fs::write(build.join(p), s).unwrap();
            };
            let tests = |names: &[&str]| {
                format!(
                    "#[cfg(test)]\nmod tests {{\n{}}}\n",
                    names
                        .iter()
                        .map(|n| format!("    #[test]\n    fn {n}() {{}}\n"))
                        .collect::<String>()
                )
            };
            w("ws/Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n");
            w("ws/a/Cargo.toml", "[package]\nname = \"a\"\n");
            w("ws/b/Cargo.toml", "[package]\nname = \"b\"\n");
            w("ws/a/src/lib.rs", &tests(&["same_name"]));
            w("ws/b/tests/it/limits.rs", "limit_cases! { one => 1 }\n");
            w(
                "ws/a/src/body.rs",
                "#[test]\nfn edited() {}\n#[test]\nfn kept() {}\n#[test]\nfn doc_only() {}\n#[test]\n#[ignore]\nfn unignored() {}\n#[test]\nfn panics() {}\n#[cfg(unix)]\n#[test]\nfn widened() {}\n",
            );
            w("ws/a/src/modcfg.rs", "#[cfg(unix)]\nmod m {\n    #[test]\n    fn t() {}\n}\n");
            w("ws/a/src/mv_from.rs", "#[test]\nfn moved_same() {}\n#[test]\nfn moved_edit() {}\n");
            w("ws/b/src/lib.rs", &tests(&["old"]));
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "chore: base"]);
            git_in(build, &["checkout", "-qb", "fix/x"]);
            // `old` is also new in package `a`: the move of `old` inside `b` does not make it a move there (another binary).
            w("ws/a/src/lib.rs", &tests(&["same_name", "extra", "old"]));
            w("ws/b/src/lib.rs", &tests(&["same_name"]));
            w("ws/b/src/other.rs", &tests(&["old"]));
            let bare = |n: &str| format!("#[test]\nfn {n}() {{}}\n");
            w("ws/a/src/deep/inner.rs", &bare("deep_one"));
            // only a body changes: `edited` is selected, `kept` (a new comment and spacing only) is not
            w(
                "ws/a/src/body.rs",
                "#[test]\nfn edited() {\n    assert_eq!(1, 1);\n}\n// note\n#[test]\nfn   kept()   {  }\n/// a doc line alone\n#[test]\nfn doc_only() {}\n#[test]\nfn unignored() {}\n#[test]\n#[should_panic]\nfn panics() {}\n#[test]\nfn widened() {}\n",
            );
            // the module's `cfg` is removed: the test is for Windows too, and nothing else about it changed
            w("ws/a/src/modcfg.rs", "mod m {\n    #[test]\n    fn t() {}\n}\n");
            w("ws/a/src/mv_from.rs", "// both tests moved\n");
            w(
                "ws/a/src/mv_to.rs",
                "#[test]\nfn moved_same() {}\n#[test]\nfn moved_edit() {\n    assert!(true);\n}\n",
            );
            w("ws/a/src/deep/mod.rs", &bare("deep_mod"));
            w("ws/a/src/bin/tool.rs", &bare("bin_one"));
            w("ws/b/tests/it/main.rs", &bare("root_it"));
            w("ws/b/tests/it/tree.rs", &bare("it_one"));
            // a row added to a macro that makes tests: the tests it makes cannot be named
            w("ws/b/tests/it/limits.rs", "limit_cases! { one => 1, two => 2 }\n");
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "feat: more"]);
            // main moves on after the fork with a test of its own (the branch must not be credited with it).
            git_in(build, &["checkout", "-q", "main"]);
            w("ws/b/src/later.rs", &tests(&["main_moved_on"]));
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "feat: main moves"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        d
    }

    #[test]
    fn a_namesake_in_another_package_is_new_and_a_move_is_not() {
        let d = repo();
        let git = Git::new(d.path());
        // from the fork point: main's later test is not the branch's, and the base is not today's main.
        let fork = fork_point(&git, "main", "fix/x").unwrap();
        assert_ne!(fork, git.text(&["rev-parse", "main"]).unwrap().trim());
        let found = added_tests(&git, &fork, "fix/x").unwrap();
        let ids: Vec<(&str, &str, &str)> = found
            .new
            .iter()
            .map(|t| (t.ws.as_str(), t.binary.as_str(), t.path.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("ws", "a", "body::edited"),
                ("ws", "a", "body::panics"),
                ("ws", "a", "body::unignored"),
                ("ws", "a", "body::widened"),
                ("ws", "a", "deep::deep_mod"),
                ("ws", "a", "deep::inner::deep_one"),
                ("ws", "a", "modcfg::m::t"),
                ("ws", "a", "mv_to::moved_edit"),
                ("ws", "a", "tests::extra"),
                ("ws", "a", "tests::old"),
                ("ws", "a::bin/tool", "bin_one"),
                ("ws", "b", "tests::same_name"),
                ("ws", "b::it", "root_it"),
                ("ws", "b::it", "tree::it_one"),
            ]
        );
        // the widened module `cfg` selects the test on every system
        let widened = found.new.iter().find(|t| t.path == "modcfg::m::t").unwrap();
        assert_eq!(widened.on, ["linux", "windows", "macos"]);
        assert_eq!(widened.file, "ws/a/src/modcfg.rs");
        assert!(
            found
                .left_out
                .iter()
                .any(|l| l.contains("ws/a/src/mv_to.rs") && l.contains("moved test mv_to::moved_same")),
            "{:?}",
            found.left_out
        );
        assert!(
            found
                .left_out
                .iter()
                .any(|l| l.contains("ws/b/src/other.rs") && l.contains("moved test other::tests::old")),
            "{:?}",
            found.left_out
        );
        // a row added to a `limit_cases!` call under tests/ is reported, whatever its text holds.
        assert_eq!(found.unseen.len(), 1, "{:?}", found.unseen);
        assert!(
            found.unseen[0].starts_with("ws/b/tests/it/limits.rs: a changed macro call `limit_cases!`"),
            "{:?}",
            found.unseen
        );
        // the positive control: the same ref on both sides changes no test.
        assert_eq!(added_tests(&git, "main", "main").unwrap(), Found::default());
    }

    #[test]
    fn a_cfg_rules_out_only_the_systems_it_names_and_an_undecided_one_rules_out_nothing() {
        let src = r#"
            #[test] fn plain() {}
            #[cfg(windows)] #[test] fn win() {}
            #[cfg(unix)] #[test] fn nix() {}
            #[cfg(target_os = "linux")] #[test] fn lin() {}
            #[cfg(not(windows))] #[test] fn not_win() {}
            #[cfg(all(windows, feature = "x"))] #[test] fn win_feat() {}
            #[cfg(all(unix, feature = "x"))] #[test] fn unix_feat() {}
            #[cfg(any(windows, feature = "x"))] #[test] fn any_feat() {}
            #[cfg(feature = "x")] #[test] fn feat() {}
            #[cfg(test)] mod m { #[test] fn in_m() {} #[cfg(windows)] mod w { #[test] fn deep() {} } }
        "#;
        let on = |n: &str| rust_tests(src, "", false).unwrap().0.into_iter().find(|t| t.0 == n).unwrap().1;
        let all = vec!["linux", "windows", "macos"];
        assert_eq!(on("plain"), all);
        assert_eq!(on("win"), ["windows"]);
        assert_eq!(on("nix"), ["linux", "macos"]);
        assert_eq!(on("lin"), ["linux"]);
        assert_eq!(on("not_win"), ["linux", "macos"]);
        // `all` is ruled out by one false operand; an undecided one beside a true operand keeps the system.
        assert_eq!(on("win_feat"), ["windows"]);
        assert_eq!(on("unix_feat"), ["linux", "macos"]);
        assert_eq!(on("any_feat"), all);
        assert_eq!(on("feat"), all);
        assert_eq!(on("m::in_m"), all);
        assert_eq!(on("m::w::deep"), ["windows"]);
    }

    #[test]
    fn a_file_attribute_rules_out_every_test_in_the_file_and_a_macro_with_a_test_is_reported() {
        let unix = "#![cfg(unix)]\n#[test] fn a() {}\nmod m { #[test] fn b() {} }\n";
        let (tests, macros) = rust_tests(unix, "", false).unwrap();
        let tests: Vec<_> = tests.into_iter().map(|t| (t.0, t.1)).collect();
        assert_eq!(
            tests,
            [
                ("a".to_string(), vec!["linux", "macos"]),
                ("m::b".to_string(), vec!["linux", "macos"])
            ]
        );
        assert!(macros.is_empty());
        // control: without the file attribute every system keeps them.
        let plain: Vec<_> = rust_tests("#[test] fn a() {}\n", "", false)
            .unwrap()
            .0
            .into_iter()
            .map(|t| (t.0, t.1))
            .collect();
        assert_eq!(plain, [("a".to_string(), vec!["linux", "windows", "macos"])]);
        // a test inside a macro is not a test the reader can name: it is reported, a macro without one is not.
        let (tests, macros) = rust_tests(
            "proptest! { #[test] fn p(x in 0..9) { } }\nvec![1];\nmacro_rules! m { () => {}; }\n",
            "",
            false,
        )
        .unwrap();
        assert!(tests.is_empty());
        assert_eq!(macros.len(), 1, "{macros:?}");
    }

    #[test]
    fn every_item_level_macro_call_in_test_code_is_reported_and_one_in_a_body_or_a_definition_is_not() {
        let src = "limit_cases! { one => 1, two => 2 }\nmacro_rules! m { () => {}; }\nfn helper() { assert!(true); let _ = vec![1]; }\n";
        // test code: a file under tests/ (or a cfg(test) module) reports the call whatever it holds; the definition and the body calls are not.
        assert_eq!(rust_tests(src, "", true).unwrap().1.len(), 1);
        let module = format!("#[cfg(test)]\nmod t {{ {src} }}\n");
        assert_eq!(rust_tests(&module, "", false).unwrap().1.len(), 1);
        assert_eq!(rust_tests(&format!("#![cfg(test)]\n{src}"), "", false).unwrap().1.len(), 1);
        // elsewhere a call that holds no test attribute is plain code.
        assert!(rust_tests(src, "", false).unwrap().1.is_empty());
        assert!(
            rust_tests("#[cfg(not(test))]\nmod t { limit_cases! { a => 1 } }\n", "", false)
                .unwrap()
                .1
                .is_empty()
        );
    }

    #[test]
    fn a_macro_that_may_make_tests_is_never_better_than_not_measured() {
        let one = ["ws/b/tests/it/limits.rs: a changed macro call `limit_cases!`".to_string()];
        assert_eq!(raise_for_unseen(Exit::Ok, &one), Exit::NotMeasured);
        assert_eq!(raise_for_unseen(Exit::Findings, &one), Exit::Findings, "red stays red");
        assert_eq!(raise_for_unseen(Exit::Ok, &[]), Exit::Ok, "control: no macro, no change");
    }

    #[test]
    fn a_filter_names_the_binary_and_the_exact_path() {
        let t = |b: &str, p: &str| new_test(b, p, &BOTH);
        assert_eq!(
            filter_for(&[t("a", "tests::x"), t("b", "tests::y")]),
            "(binary_id(=a) & test(/^(tests::x)$/)) | (binary_id(=b) & test(/^(tests::y)$/))"
        );
    }

    pub const BOTH: [&str; 2] = ["linux", "windows"];

    pub fn new_test(binary: &str, path: &str, on: &[&'static str]) -> NewTest {
        NewTest {
            ws: "ws".into(),
            binary: binary.into(),
            path: path.into(),
            file: "ws/a/src/t.rs".into(),
            on: on.to_vec(),
        }
    }

    /// nextest's list of the program `a`: `name`, or `name!` for a test with `#[ignore]`.
    pub fn listing(built: &[&str]) -> Listing {
        let case = |t: &&str| {
            let (name, ignored) = t.strip_suffix('!').map_or((*t, false), |n| (n, true));
            let status = if ignored { "mismatch" } else { "matches" };
            (name.to_string(), json!({"ignored": ignored, "filter-match": {"status": status}}))
        };
        let cases: serde_json::Map<_, _> = built.iter().map(case).collect();
        Listing::of(&json!({"test-count": built.len(), "rust-suites": {"a": {"status": "listed", "testcases": cases}}})).unwrap()
    }

    /// The record of a test of `a` that could not look.
    pub fn blind_record(test: &str) -> Record {
        Record {
            test: test.into(),
            package: "a".into(),
            reason: "no browser".into(),
            next: String::new(),
            group: String::new(),
        }
    }

    /// A green run whose system built `built` and ran `ran`.
    fn seen(built: &[&str], ran: &[&str]) -> Seen {
        Seen {
            run: 7,
            verdict: Verdict::Green,
            did: Did {
                ran: ran.iter().map(|t| ("a".to_string(), t.to_string())).collect(),
                built: Ok(listing(built)),
                blind: Vec::new(),
                asked: true,
            },
            only_blind: false,
            same_head: true,
            failures: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn cell(os: Os, named: &[NewTest], outcome: Outcome) -> Cell {
        Cell {
            os,
            ws: "ws".into(),
            named: named.to_vec(),
            outcome,
        }
    }

    fn green(os: Os, named: &[NewTest], built: &[&str], ran: &[&str]) -> Cell {
        cell(os, named, Outcome::Ran(Box::new(seen(built, ran))))
    }

    fn has(lines: &[String], want: &str) {
        assert!(lines.iter().any(|l| l == want), "{want:?} missing from {lines:#?}");
    }

    /// The table of what one system can do with a test that another system ran, and what the whole answer is then.
    #[test]
    fn what_a_system_did_with_a_test_is_read_from_nextests_list() {
        let (x, y) = (new_test("a", "t::x", &BOTH), new_test("a", "t::y", &BOTH));
        let named = [x.clone(), y];
        let linux = || green(Os::Linux, &named, &["t::x", "t::y"], &["t::x", "t::y"]);
        let windows = |built: &[&str], ran: &[&str]| judge(&[linux(), green(Os::Windows, &named, built, ran)]);
        let ok = windows(&["t::x", "t::y"], &["t::x", "t::y"]);
        assert_eq!(ok.1, Exit::Ok, "{:#?}", ok.0);
        has(&ok.0, "windows ws: green (run 7): 2 of 2 ran");
        has(&ok.0, "2 new tests: 2 on linux, windows");
        // The module stands behind a `#[cfg(unix)] mod t;` in another file, which the reader of one file can't see.
        let not_built = windows(&["t::x"], &["t::x"]);
        assert_eq!(not_built.1, Exit::Ok, "it ran on Linux: {:#?}", not_built.0);
        has(
            &not_built.0,
            "not built on windows: ws/a/src/t.rs: t::y (no cfg in the file says so: look at the `mod` line that brings the file in)",
        );
        has(&not_built.0, "2 new tests: 1 on linux, windows; 1 on linux only");
        let ignored = windows(&["t::x", "t::y!"], &["t::x"]);
        assert_eq!(ignored.1, Exit::Ok, "{:#?}", ignored.0);
        has(&ignored.0, "ignored on windows: ws/a/src/t.rs: t::y (it has #[ignore] there)");
        // Built, taken by the filter, and no result: nobody knows what came of it.
        let lost = windows(&["t::x", "t::y"], &["t::x"]);
        assert_eq!(lost.1, Exit::NotMeasured);
        has(
            &lost.0,
            "not measured on windows: ws/a/src/t.rs: t::y (built there, and the results file does not hold it)",
        );
        // The whole file is not built there: nextest refuses an empty run, and that is no failure.
        for verdict in [Verdict::Red, Verdict::NotMeasured("no stress run summary".into())] {
            let mut nothing = seen(&["t::other!"], &[]);
            nothing.verdict = verdict;
            let nothing = judge(&[linux(), cell(Os::Windows, &named, Outcome::Ran(Box::new(nothing)))]);
            assert_eq!(nothing.1, Exit::Ok, "{:#?}", nothing.0);
            has(
                &nothing.0,
                "windows ws: nothing to run (run 7): it built none of these tests, or ignores them",
            );
        }
        // A test that no system ran is not measured, however well its absence is explained.
        let nowhere = judge(&[
            green(Os::Linux, &named, &["t::x"], &["t::x"]),
            green(Os::Windows, &named, &["t::x", "t::y!"], &["t::x"]),
        ]);
        assert_eq!(nowhere.1, Exit::NotMeasured);
        has(&nowhere.0, "ran on no system: ws: a t::y");
        assert_eq!(judge(&[linux()]).1, Exit::Ok, "one system alone: the control of the next");
        assert_eq!(judge(&[cell(Os::Linux, &[x], Outcome::NotForSystem)]).1, Exit::NotMeasured);
    }

    /// Without the list nobody knows what was built, also when every test has a result: a later test could be missing unseen.
    #[test]
    fn a_run_without_a_whole_list_is_not_measured() {
        let named = [new_test("a", "t::x", &BOTH), new_test("a", "t::y", &BOTH)];
        let mut cut = seen(&[], &["t::x"]);
        cut.did.built = Err("the list of tests is no whole JSON".into());
        let (lines, exit) = judge(&[
            green(Os::Linux, &named, &["t::x", "t::y"], &["t::x", "t::y"]),
            cell(Os::Windows, &named, Outcome::Ran(Box::new(cut))),
        ]);
        assert_eq!(exit, Exit::NotMeasured);
        has(
            &lines,
            "windows ws: not measured: which of these tests it built is not known: the list of tests is no whole JSON",
        );
        has(
            &lines,
            "not measured on windows: ws/a/src/t.rs: t::y (whether it was built there is not known)",
        );
    }

    #[test]
    fn a_cfg_in_the_file_is_named_as_the_reason() {
        let named = [new_test("a", "t::x", &BOTH), new_test("a", "t::nix", &["linux"])];
        let (lines, exit) = judge(&[
            green(Os::Linux, &named, &["t::x", "t::nix"], &["t::x", "t::nix"]),
            green(Os::Windows, &named, &["t::x"], &["t::x"]),
        ]);
        assert_eq!(exit, Exit::Ok, "{lines:#?}");
        has(
            &lines,
            "not built on windows: ws/a/src/t.rs: t::nix (its cfg rules this system out)",
        );
        // None of them is for Windows: no run is started for nothing.
        let nix = &named[1..];
        let (lines, exit) = judge(&[
            green(Os::Linux, nix, &["t::nix"], &["t::nix"]),
            cell(Os::Windows, nix, Outcome::NotForSystem),
        ]);
        assert_eq!(exit, Exit::Ok, "{lines:#?}");
        has(
            &lines,
            "not for windows: ws/a/src/t.rs: t::nix (its cfg rules this system out, so nothing was started)",
        );
    }

    #[test]
    fn red_wins_over_not_measured_and_another_commit_is_not_measured() {
        let named = [new_test("a", "t::x", &BOTH)];
        let mut red = seen(&["t::x"], &["t::x"]);
        red.verdict = Verdict::Red;
        red.failures = vec!["a t::x: FAIL panicked at x".into()];
        let (lines, exit) = judge(&[
            cell(Os::Linux, &named, Outcome::NotMeasured("busy".into())),
            cell(Os::Windows, &named, Outcome::Ran(Box::new(red))),
        ]);
        assert_eq!(exit, Exit::Findings);
        has(&lines, "linux ws: not measured: busy");
        has(&lines, "  a t::x: FAIL panicked at x");
        let mut other = seen(&["t::x"], &["t::x"]);
        other.same_head = false;
        assert_eq!(
            judge(&[cell(Os::Linux, &named, Outcome::Ran(Box::new(other)))]).1,
            Exit::NotMeasured
        );
    }

    /// Roadmap 1784: a test that could not look is no pass. On the user's own Mac, whose tools CI doesn't set up, it is let go when the same
    /// test looked on another system and nothing else is wrong with the run.
    #[test]
    fn a_test_that_could_not_look_is_let_go_on_macos_only_when_another_system_looked() {
        let named = [new_test("a", "t::x", &BOTH), new_test("a", "t::y", &BOTH)];
        let blind = |os: Os, only_blind: bool| {
            let mut s = seen(&["t::x", "t::y"], &["t::x", "t::y"]);
            s.verdict = Verdict::NotMeasured("1 passed, not measured: 1 tests (a t::y)".into());
            s.only_blind = only_blind;
            s.notes = vec!["a t::y: could not look: no browser".into()];
            s.did.blind = vec![blind_record("t::y")];
            cell(os, &named, Outcome::Ran(Box::new(s)))
        };
        let looked = |os: Os| green(os, &named, &["t::x", "t::y"], &["t::x", "t::y"]);
        let mut unasked = seen(&["t::x", "t::y"], &["t::x", "t::y"]);
        unasked.did.asked = false;
        let unasked = cell(Os::Linux, &named, Outcome::Ran(Box::new(unasked)));
        for (what, cells, exit) in [
            ("the Mac could not", vec![looked(Os::Linux), blind(Os::Macos, true)], Exit::Ok),
            (
                "something else is wrong there",
                vec![looked(Os::Linux), blind(Os::Macos, false)],
                Exit::NotMeasured,
            ),
            (
                "nobody looked",
                vec![blind(Os::Linux, true), blind(Os::Macos, true)],
                Exit::NotMeasured,
            ),
            (
                "the other system's record was not read",
                vec![unasked, blind(Os::Macos, true)],
                Exit::NotMeasured,
            ),
            ("the Mac alone", vec![blind(Os::Macos, true)], Exit::NotMeasured),
            (
                "a CI machine could not",
                vec![blind(Os::Linux, true), looked(Os::Windows)],
                Exit::NotMeasured,
            ),
        ] {
            let (lines, got) = judge(&cells);
            assert_eq!(got, exit, "{what}: {lines:#?}");
            has(&lines, "  a t::y: could not look: no browser");
        }
    }

    /// A second `--mac`: what ran there and is unchanged counts by its earlier run.
    #[test]
    fn an_earlier_run_on_the_mac_counts_and_its_blind_test_needs_another_system() {
        let named = ["t::x", "t::y", "t::ignored"].map(|p| new_test("a", p, &["linux", "windows", "macos"]));
        let mut did = seen(&["t::x", "t::y", "t::ignored!"], &["t::x", "t::y"]).did;
        did.blind = vec![blind_record("t::y")];
        let earlier = Before {
            run: 7,
            head: "0123456789abcdef".into(),
            did,
            red: BTreeSet::new(),
            passed: BTreeMap::new(),
        };
        let mac = cell(Os::Macos, &named, Outcome::Before(Box::new(earlier)));
        let all = ["t::x", "t::y", "t::ignored"];
        let (lines, exit) = judge(&[mac.clone(), green(Os::Linux, &named, &all, &all)]);
        assert_eq!(exit, Exit::Ok, "{lines:#?}");
        has(
            &lines,
            "macos ws: 2 ran there before (run 7, 012345678), not red and unchanged since, so not started again: t::x, t::y",
        );
        has(&lines, "  a t::y: could not look there");
        has(&lines, "ignored on macos: ws/a/src/t.rs: t::ignored (it has #[ignore] there)");
        assert_eq!(judge(&[mac]).1, Exit::NotMeasured, "nobody looked");
    }

    /// A test that the Mac never runs is named with the number, and Linux's run is enough for it. Alone it ran nowhere.
    #[test]
    fn a_test_kept_off_the_mac_is_named_and_is_no_gap() {
        let named = [new_test("a", "disk::x", &["linux", "windows", "macos"])];
        let kept = cell(Os::Macos, &named, Outcome::KeptOff);
        let (lines, exit) = judge(&[green(Os::Linux, &named, &["disk::x"], &["disk::x"]), kept.clone()]);
        assert_eq!(exit, Exit::Ok, "{lines:#?}");
        has(
            &lines,
            "macos ws: 1 left out on the Mac: tests of code that deletes or ends things, which only Linux and Windows run: disk::x",
        );
        assert_eq!(judge(&[kept]).1, Exit::NotMeasured);
    }

    /// nextest didn't ask the program of a test: nobody knows whether it is there, though it ran elsewhere. One whose `cfg` rules the
    /// system out isn't missed.
    #[test]
    fn a_program_that_was_not_asked_is_not_measured() {
        let list = json!({"test-count": 0, "rust-suites": {"a": {"status": "skipped", "testcases": {}}}});
        for (on, want) in [(&BOTH[..], Exit::NotMeasured), (&["linux"][..], Exit::Ok)] {
            let named = [new_test("a", "t::x", on)];
            let mut other = seen(&[], &["t::else"]);
            other.did.built = Listing::of(&list);
            let windows = cell(Os::Windows, &named, Outcome::Ran(Box::new(other)));
            let (lines, exit) = judge(&[green(Os::Linux, &named, &["t::x"], &["t::x"]), windows]);
            assert_eq!(exit, want, "{on:?}: {lines:#?}");
        }
    }

    /// What a run's report becomes. Each field of the report that decides is changed alone.
    #[test]
    fn a_report_becomes_an_outcome_field_by_field() {
        use paddock_env::not_measured::Read;
        let report = || RunReport {
            run: 7,
            job: None,
            job_url: None,
            job_error: None,
            stress: StressLog::default(),
            artifact: None,
            asked: 1,
            head: "c1".into(),
            counts: super::super::Counts::Results,
            differences: Vec::new(),
            ran: Ok(["a t::x".to_string()].into_iter().collect()),
            not_measured: CouldNotLook::Asked(Read::default()),
            only_blind: false,
            built: Ok(listing(&["t::x"])),
            release_path: None,
            tool: None,
            verdict: Verdict::Green,
        };
        let of = |r: &RunReport| match outcome_of(r, "c1") {
            Outcome::Ran(seen) => *seen,
            other => panic!("{other:?}"),
        };
        assert_eq!(of(&report()), seen(&["t::x"], &["t::x"]), "a green run of this commit");
        let mut r = report();
        r.head = "c0".into();
        assert!(!of(&r).same_head);
        let mut r = report();
        r.only_blind = true;
        assert!(of(&r).only_blind);
        let mut r = report();
        r.built = Err(super::super::Unlisted::NotThere("no list".into()));
        assert_eq!(of(&r).did.built, Err("no list".into()));
        let read = |records: Vec<Record>, unreadable| CouldNotLook::Asked(Read { records, unreadable });
        for (not_measured, asked, blind) in [
            (CouldNotLook::NotAsked, false, 0),
            (CouldNotLook::Unknown("gone".into()), false, 0),
            (read(vec![blind_record("t::x")], 0), true, 1),
            (read(Vec::new(), 1), false, 0),
        ] {
            let mut r = report();
            r.not_measured = not_measured;
            assert_eq!((of(&r).did.asked, of(&r).did.blind.len()), (asked, blind));
        }
        // No results file: a red run gives the log's names, an empty selection nothing, and any other is not measured.
        let mut r = report();
        r.ran = Err("no file".into());
        let gone = "the results file of run 7 could not be read: no file";
        assert_eq!(outcome_of(&r, "c1"), Outcome::NotMeasured(gone.into()));
        r.built = Ok(listing(&["t::x!"]));
        assert!(of(&r).nothing_to_run());
        r.verdict = Verdict::Red;
        let id = ("a".to_string(), "t::x".to_string());
        r.stress.tests.insert(id.clone(), Default::default());
        assert_eq!(of(&r).did.ran, [id].into());
    }

    /// The end of the command: a test that could not be named keeps it from "ok", and the Mac's line is the last.
    #[test]
    fn the_end_names_what_was_left_out_and_is_never_ok_with_an_unseen_test() {
        let named = [new_test("a", "t::x", &BOTH)];
        let cells = [green(Os::Linux, &named, &["t::x"], &["t::x"])];
        let mut found = Found {
            new: named.to_vec(),
            left_out: vec!["f.rs: 3 unchanged".into()],
            unseen: Vec::new(),
        };
        let works = [Work {
            os: Os::Macos,
            runs: Vec::new(),
            cells: Vec::new(),
            why: vec!["macos starts 1".into()],
        }];
        let (lines, exit) = end(&found, &works, &cells, Some("macOS: x".into()));
        assert_eq!(exit, Exit::Ok);
        assert_eq!(lines[..2], ["left out: f.rs: 3 unchanged", "macos starts 1"]);
        assert_eq!(lines.last().map(String::as_str), Some("macOS: x"));
        found.unseen = vec!["g.rs: a macro".into()];
        let (lines, exit) = end(&found, &works, &cells, None);
        assert_eq!(exit, Exit::NotMeasured);
        has(&lines, "not measured: g.rs: a macro");
    }

    #[test]
    fn a_failure_only_the_results_file_counts_is_named_without_an_error_text() {
        let runs = |unlisted: u32, listed: bool| super::super::TestRuns {
            failures: listed
                .then(|| super::super::Failure {
                    iteration: 1,
                    status: "FAIL".into(),
                    error: Some("e".into()),
                })
                .into_iter()
                .collect(),
            unlisted_failures: unlisted,
            ..Default::default()
        };
        let mut stress = StressLog::default();
        for (test, runs) in [
            ("t::listed", runs(0, true)),
            ("t::file_only", runs(1, false)),
            ("t::green", runs(0, false)),
        ] {
            stress.tests.insert(("b".into(), test.into()), runs);
        }
        assert_eq!(
            failures(&stress),
            [
                "b t::file_only: failed (in the results file, no error text in the log)",
                "b t::listed: FAIL e",
            ]
        );
    }
}
