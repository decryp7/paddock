//! `ci run-test --new`: the Rust tests this branch adds, run on Linux and on Windows (each repeated 20 times unless `--stress N` says otherwise) from the pushed branch head, before the
//! landing, because twice a new test was green on the Mac and red only in the landing run (a Windows path, root in the Linux
//! container). Each run is the ordinary `ci run-test` of one workspace and one OS; the two systems run one after the other in this
//! version, inside one `--max`.
//!
//! A test is named by its workspace, test binary and path inside the binary (module path from the file path and the `mod` blocks, then
//! the name), never by its bare name: `generated_typescript_is_current` exists 24 times in `crates`. It is new when its file at the head
//! holds a path the same file at the base lacks and no other changed file of the same workspace and binary lost the bare name (a move).
//! Limits: `#[path]` modules and a `mod` declared in a file of another folder are not seen (such a test shows as "did not run"); a changed
//! item macro call in test code (a file under `tests/`, a `#[cfg(test)]` module: `limit_cases!`, `model_test!`, `proptest!`, whatever its
//! text holds) or elsewhere one that holds a test attribute makes tests that cannot be named, so the command ends "not measured: a changed
//! macro call .. that may make tests", exit 6, even when everything else is green. Only item-level calls count, never one in a function body.
//!
//! This is a preview: the full CI run stays the gate. A test goes to the systems its `cfg` attributes do not rule out (`windows`, `unix`,
//! `target_os`, `not`, `all`, `any`, `test`; any other predicate is undecided and rules nothing out, so the doubt shows as a missing
//! test), and the report says where each ran, read from the run's results file (JUnit), never the log text. Red anywhere exits 5; a test
//! that ran on no system, one expected on a system that is not in its results file, or a run that could not be read exits 6 with the
//! name; a test ruled out on a system is listed as "not for" it, never as missing; otherwise 0. Left out, and printed: every
//! unchanged test of a changed file, a move and every script test. No test changed at all exits 0; changed test files with
//! nothing new exit 6.

use super::{Os, RunTestArgs, filter};
use crate::git::Git;
use crate::merge_check::testnames;
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// The most new tests one command runs.
pub const MAX_NEW: usize = 60;

/// The systems the tests run on.
pub const SYSTEMS: [Os; 2] = [Os::Linux, Os::Windows];

/// One test the branch adds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NewTest {
    /// The Cargo workspace folder it runs in.
    pub ws: String,
    /// nextest's binary id (`pkg` for the library, `pkg::it` for `tests/it/..`).
    pub binary: String,
    /// The test's path inside the binary, name included.
    pub path: String,
    /// The systems it is for: those its `cfg` attributes (its own and its modules') do not rule out. A `cfg` this reader cannot decide
    /// (a feature, a `debug_assertions`) rules out nothing, so the doubt shows as a test that "did not run" where it is expected.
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
    git.text(&["merge-base", base, head])
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("no merge base of {base} and {head}: {e}"))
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

/// The tests of workspace `ws` as one filterset: per binary one `test(/^(a|b)$/)` over the exact paths (an anchored alternation keeps
/// it short).
pub fn filter_for(tests: &[&NewTest], ws: &str) -> Result<String, String> {
    let here: Vec<&&NewTest> = tests.iter().filter(|t| t.ws == ws).collect();
    let binaries: BTreeSet<&str> = here.iter().map(|t| t.binary.as_str()).collect();
    let clauses: Vec<String> = binaries
        .iter()
        .map(|b| {
            let alt = here
                .iter()
                .filter(|t| t.binary == *b)
                .map(|t| t.path.as_str())
                .collect::<Vec<_>>()
                .join("|");
            format!("(binary_id(={b}) & test(/^({alt})$/))")
        })
        .collect();
    filter(&clauses.join(" | ")).map_err(|e| format!("{ws}: {e}"))
}

/// What came of one run, as far as the verdict needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The run could not be made or read.
    NotMeasured(String),
    /// The run finished and the filter selected no test: nothing ran on this system (the tests may be compiled out or ignored there).
    NothingRan(u64),
    /// No new test is for this system (its `cfg` rules it out): no run was made.
    NotForSystem,
    /// A run finished.
    Ran {
        /// The run id.
        run: u64,
        /// `green`, `red` or `not measured`.
        verdict: String,
        /// The (binary, test) pairs the results file (JUnit) shows ran.
        ran: Vec<(String, String)>,
        /// Whether the run tested the commit that was checked.
        same_head: bool,
        /// The failing tests with their first error, for a red run.
        failures: Vec<String>,
        /// Why the run is not measured, and each test that could not look with its reason.
        notes: Vec<String>,
    },
}

/// One system and workspace: the tests named and the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// `linux` or `windows`.
    pub os: &'static str,
    /// The workspace folder.
    pub ws: String,
    /// The tests expected on this system (`binary`, `path`): those whose `cfg` does not rule it out.
    pub named: Vec<(String, String)>,
    /// The new tests whose `cfg` rules this system out: listed as not for it, never as missing.
    pub not_for: Vec<(String, String)>,
    /// The outcome.
    pub outcome: Outcome,
}

/// One named test with where it ran and where it is expected: workspace, binary and path, systems it ran on, systems it is for.
type Where<'a> = (&'a str, &'a (String, String), Vec<&'a str>, Vec<&'a str>);

/// The lines and the exit of the whole command: red (5) before not measured (6) before ok. A named test that ran on no system is not
/// measured; one that is missing on a system only is a line of its own, and the last line sums up where the tests ran.
pub fn judge(cells: &[Cell]) -> (Vec<String>, Exit) {
    let (mut lines, mut red, mut bad) = (Vec::new(), false, false);
    for c in cells {
        match &c.outcome {
            Outcome::NotMeasured(why) => {
                bad = true;
                lines.push(format!("{} {}: not measured: {why}", c.os, c.ws));
            }
            Outcome::NothingRan(run) => lines.push(format!(
                "{} {}: nothing ran (run {run}): the filter selected no test there (compiled out or ignored? check)",
                c.os, c.ws
            )),
            Outcome::NotForSystem => lines.push(format!("{} {}: no new test is for this system", c.os, c.ws)),
            Outcome::Ran {
                run,
                verdict,
                ran,
                same_head,
                failures,
                notes,
            } => {
                let n = c.named.iter().filter(|t| ran.contains(t)).count();
                lines.push(format!("{} {}: {verdict} (run {run}): {n} of {} ran", c.os, c.ws, c.named.len()));
                if !same_head {
                    lines.push(format!("{} {}: the run tested another commit than the one checked", c.os, c.ws));
                }
                lines.extend(failures.iter().chain(notes).map(|f| format!("  {f}")));
                red |= verdict == "red";
                bad |= verdict != "green" || !same_head;
            }
        }
        if !c.not_for.is_empty() {
            let names: Vec<String> = c.not_for.iter().map(|t| format!("{} {}", t.0, t.1)).collect();
            lines.push(format!("not for {}: {} (its cfg rules this system out)", c.os, names.join(", ")));
        }
    }
    let ran_on = |c: &Cell, t: &(String, String)| matches!(&c.outcome, Outcome::Ran { ran, .. } if ran.contains(t));
    // Where each named test (by workspace, binary and path) ran, in the order of the cells.
    // Each also carries the systems it is expected on.
    let mut tests: Vec<Where> = Vec::new();
    for c in cells {
        for t in &c.named {
            if !tests.iter().any(|(w, n, _, _)| *w == c.ws && *n == t) {
                let on = cells.iter().filter(|o| o.ws == c.ws && ran_on(o, t)).map(|o| o.os).collect();
                let exp = cells.iter().filter(|o| o.ws == c.ws && o.named.contains(t)).map(|o| o.os).collect();
                tests.push((c.ws.as_str(), t, on, exp));
            }
        }
    }
    // A test every system rules out is for none: not measured, by name.
    let unplaced: Vec<String> = cells
        .iter()
        .flat_map(|c| c.not_for.iter().map(move |t| (c, t)))
        .filter(|(c, t)| !tests.iter().any(|x| x.0 == c.ws && x.1 == *t))
        .map(|(c, t)| format!("{}: {} {}", c.ws, t.0, t.1))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !unplaced.is_empty() {
        bad = true;
        lines.push(format!(
            "for no system (every system is ruled out by its cfg): {}",
            unplaced.join(", ")
        ));
    }
    let shown = |t: &(String, String)| format!("{} {}", t.0, t.1);
    let nowhere: Vec<String> = tests
        .iter()
        .filter(|t| t.2.is_empty())
        .map(|t| format!("{}: {}", t.0, shown(t.1)))
        .collect();
    if !nowhere.is_empty() {
        bad = true;
        lines.push(format!("ran on no system: {}", nowhere.join(", ")));
    }
    for c in cells
        .iter()
        .filter(|c| matches!(c.outcome, Outcome::Ran { .. } | Outcome::NothingRan(_)))
    {
        // Expected here by its cfg and not in the results file: not measured, with its name (a test the reader cannot see compiled out
        // is expected, so the doubt is visible). One that ran nowhere has its own line above.
        let missing: Vec<String> = tests
            .iter()
            .filter(|t| t.0 == c.ws && !t.2.is_empty() && t.3.contains(&c.os) && !t.2.contains(&c.os))
            .map(|t| shown(t.1))
            .collect();
        if !missing.is_empty() {
            bad = true;
            lines.push(format!(
                "not measured on {}: {} (expected there by its cfg, not in the results file: compiled out or ignored?)",
                c.os,
                missing.join(", ")
            ));
        }
    }
    let oses: BTreeSet<&str> = cells.iter().map(|c| c.os).collect();
    let both = tests.iter().filter(|t| t.2.len() == oses.len()).count();
    let mut sum = format!("{} new tests: {both} ran on both systems", tests.len());
    for os in &oses {
        let only = tests.iter().filter(|t| t.2 == [*os] && t.3 == [*os]).count();
        if only > 0 {
            let other: Vec<&str> = oses.iter().filter(|o| *o != os).copied().collect();
            sum.push_str(&format!(", {only} on {os} only (not for {})", other.join(" and ")));
        }
    }
    let short = tests
        .iter()
        .filter(|t| !t.2.is_empty() && t.3.iter().any(|o| !t.2.contains(o)))
        .count();
    if short > 0 {
        sum.push_str(&format!(", {short} not run on every system they are for"));
    }
    if !nowhere.is_empty() {
        sum.push_str(&format!(", {} on no system", nowhere.len()));
    }
    lines.push(sum);
    (
        lines,
        if red {
            Exit::Findings
        } else if bad {
            Exit::NotMeasured
        } else {
            Exit::Ok
        },
    )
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
        .or_else(|| std::env::current_dir().ok().and_then(|d| crate::ci_runs::find_root(&d)))
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let git = Git::new(&root);
    let branch = super::branch(&a.git_ref).map_err(CliError::usage)?;
    let head = git
        .text(&["rev-parse", "HEAD"])
        .map_err(|e| not_measured(e.to_string(), "Run it inside the branch's checkout."))?
        .trim()
        .to_string();
    let pushed = git
        .text(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ])
        .unwrap_or_default();
    if pushed.trim() != head {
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
    let left: Vec<String> = found
        .left_out
        .iter()
        .map(|l| format!("left out: {l}"))
        .chain(found.unseen.iter().map(|l| format!("not measured: {l}")))
        .collect();
    if found.new.is_empty() {
        let text = format!("no new Rust test between {base} and the branch head\n{}", left.join("\n"));
        let exit = if left.is_empty() { Exit::Ok } else { Exit::NotMeasured };
        return Ok(Report::new(json!({"new": 0, "left_out": found.left_out}), text.trim_end()).with_exit(exit));
    }
    if found.new.len() > MAX_NEW {
        return Err(not_measured(
            format!("{} new tests, more than the {MAX_NEW} one command runs", found.new.len()),
            "Run the tests by hand with `ci run-test --filter`.",
        ));
    }
    let all: Vec<&NewTest> = found.new.iter().collect();
    let mut cells = Vec::new();
    for ws in all.iter().map(|t| t.ws.as_str()).collect::<BTreeSet<_>>() {
        // Only the systems a test is for get a run; the two run at the same time, inside the one deadline (run-test.yml's group holds
        // the OS).
        let per_os: Vec<Vec<&NewTest>> = SYSTEMS
            .iter()
            .map(|os| all.iter().copied().filter(|t| t.ws == ws && t.on.contains(&os.input())).collect())
            .collect();
        let head = &head;
        let outcomes: Vec<Outcome> = std::thread::scope(|sc| {
            let handles: Vec<_> = SYSTEMS
                .iter()
                .zip(&per_os)
                .map(|(&os, here)| {
                    (!here.is_empty()).then(|| {
                        let left = max.checked_sub(started.elapsed()).filter(|d| !d.is_zero());
                        sc.spawn(move || match (filter_for(here, ws), left) {
                            (Err(e), _) => Outcome::NotMeasured(e),
                            (_, None) => Outcome::NotMeasured("--max passed before this run could start".to_string()),
                            (Ok(f), Some(time_left)) => run_one(a, os, ws, &f, stress, time_left, head),
                        })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| match h {
                    None => Outcome::NotForSystem,
                    Some(h) => h
                        .join()
                        .unwrap_or_else(|_| Outcome::NotMeasured("the run's thread panicked".to_string())),
                })
                .collect()
        });
        for ((os, outcome), here) in SYSTEMS.iter().zip(outcomes).zip(&per_os) {
            cells.push(Cell {
                os: os.input(),
                ws: ws.to_string(),
                named: here.iter().map(|t| (t.binary.clone(), t.path.clone())).collect(),
                not_for: all
                    .iter()
                    .filter(|t| t.ws == ws && !t.on.contains(&os.input()))
                    .map(|t| (t.binary.clone(), t.path.clone()))
                    .collect(),
                outcome,
            });
        }
    }
    let (judged, exit) = judge(&cells);
    let exit = raise_for_unseen(exit, &found.unseen);
    // What is left out comes first, the summary stays the last line.
    let (summary, middle) = judged
        .split_last()
        .map_or((String::new(), Vec::new()), |(l, m)| (l.clone(), m.to_vec()));
    let lines: Vec<String> = left.into_iter().chain(middle).chain([summary]).collect();
    Ok(Report::new(json!({"results": lines}), lines.join("\n")).with_exit(exit))
}

/// A failure the results file counts and the log does not list (`failed` above the listed `failures` of a test in the report data) is named
/// too: red with no error text, never silent.
fn unlisted_failures(tests: &[Value]) -> Vec<String> {
    let name = |t: &Value, k: &str| t[k].as_str().unwrap_or_default().to_string();
    tests
        .iter()
        .filter(|t| t["failed"].as_u64().unwrap_or(0) > t["failures"].as_array().map_or(0, |f| f.len() as u64))
        .map(|t| {
            format!(
                "{} {}: failed (in the results file, no error text in the log)",
                name(t, "binary"),
                name(t, "test")
            )
        })
        .collect()
}

/// One ordinary run-test of the workspace on `os`, with the time that is left of `--max`.
/// The ordinary `run-test` of one workspace on one system that `--new` makes, repeating the tests `stress` times.
pub(super) fn sub_args(a: &RunTestArgs, os: Os, ws: &str, f: &str, stress: u32, left: Duration) -> RunTestArgs {
    RunTestArgs {
        os: Some(os),
        workspace: Some(ws.to_string()),
        filter: Some(f.to_string()),
        stress: Some(stress),
        rehearsal: false,
        new: false,
        base: None,
        git_ref: a.git_ref.clone(),
        max: crate::wait::fmt_duration(left),
        repo: a.repo.clone(),
        server: a.server.clone(),
        root: a.root.clone(),
    }
}

fn run_one(a: &RunTestArgs, os: Os, ws: &str, f: &str, stress: u32, left: Duration, head: &str) -> Outcome {
    let sub = sub_args(a, os, ws, f, stress, left);
    let r = match super::command(&sub) {
        Ok(r) => r,
        Err(e) => return Outcome::NotMeasured(e.text()),
    };
    let tests = r.data["tests"].as_array().cloned().unwrap_or_default();
    let name = |t: &serde_json::Value, k: &str| t[k].as_str().unwrap_or_default().to_string();
    let red = r.data["verdict"].as_str() == Some("red");
    // What ran is read from the results file (JUnit), never from the log text. A red run whose file is unreadable keeps the log's names:
    // it is red either way.
    let ran: Vec<(String, String)> = match r.data["ran"].as_array() {
        Some(names) => names
            .iter()
            .filter_map(|n| n.as_str())
            .filter_map(|n| n.split_once(' '))
            .map(|(b, t)| (b.to_string(), t.to_string()))
            .collect(),
        None if red => tests.iter().map(|t| (name(t, "binary"), name(t, "test"))).collect(),
        None => {
            let why = r.data["ran"]["unreadable"].as_str().unwrap_or("it is not there");
            return Outcome::NotMeasured(format!("the results file of run {} could not be read: {why}", r.data["run"]));
        }
    };
    let unlisted = unlisted_failures(&tests);
    let failures: Vec<String> = tests
        .iter()
        .flat_map(|t| {
            let id = format!("{} {}", name(t, "binary"), name(t, "test"));
            t["failures"].as_array().cloned().unwrap_or_default().into_iter().map(move |f| {
                format!(
                    "{id}: {} {}",
                    f["status"].as_str().unwrap_or("FAIL"),
                    f["error"].as_str().unwrap_or("first error not in the log; read the job log")
                )
            })
        })
        .chain(unlisted)
        .collect();
    if ran.is_empty() && failures.is_empty() && !red {
        return Outcome::NothingRan(r.data["run"].as_u64().unwrap_or(0));
    }
    Outcome::Ran {
        run: r.data["run"].as_u64().unwrap_or(0),
        verdict: r.data["verdict"]
            .as_str()
            .map_or_else(|| "not measured".to_string(), str::to_string),
        ran,
        same_head: r.data["head"].as_str() == Some(head),
        failures,
        notes: notes(&r.data),
    }
}

/// From the data of one run-test: why it is not measured, each test that could not look with its reason, and that nobody asked when so.
fn notes(data: &Value) -> Vec<String> {
    let texts = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| a.iter().map(|t| t.as_str().unwrap_or_default().to_string()).collect())
            .unwrap_or_default()
    };
    let blind = &data["not_measured"];
    let mut out: Vec<String> = data["verdict"]["not_measured"].as_str().map(str::to_string).into_iter().collect();
    out.extend(
        texts(&blind["tests"])
            .iter()
            .zip(texts(&blind["reasons"]))
            .map(|(test, reason)| format!("{test}: could not look: {reason}")),
    );
    out.extend(blind["unknown"].as_str().map(str::to_string));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn git_in(dir: &Path, args: &[&str]) {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// `main`: a workspace `ws` of the packages `a` (a test `same_name`) and `b` (a test `old`). The branch `fix/x` adds `same_name` to
    /// `b` (the name exists in `a`: it is new), a test to `a`, and moves `old` to another file of `b`.
    fn repo() -> tempfile::TempDir {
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
        // the widened module `cfg` selects the test on both systems
        let widened = found.new.iter().find(|t| t.path == "modcfg::m::t").unwrap();
        assert_eq!(widened.on, ["linux", "windows"]);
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
        let both = vec!["linux", "windows"];
        assert_eq!(on("plain"), both);
        assert_eq!(on("win"), ["windows"]);
        assert_eq!(on("nix"), ["linux"]);
        assert_eq!(on("lin"), ["linux"]);
        assert_eq!(on("not_win"), ["linux"]);
        // `all` is ruled out by one false operand; an undecided one beside a true operand keeps the system.
        assert_eq!(on("win_feat"), ["windows"]);
        assert_eq!(on("unix_feat"), ["linux"]);
        assert_eq!(on("any_feat"), both);
        assert_eq!(on("feat"), both);
        assert_eq!(on("m::in_m"), both);
        assert_eq!(on("m::w::deep"), ["windows"]);
    }

    /// The case of the coordinator's brief: a `cfg(windows)` test that the Windows results file lacks is not measured, by name, and the
    /// same test on Linux is "not for" it, never missing.
    #[test]
    fn a_windows_test_missing_from_the_windows_results_is_not_measured_and_absent_on_linux_is_not_for_it() {
        let linux = |got: &[&str]| cell_for("linux", &["t::x"], &["t::win"], ran("green", got, true, &[]));
        // control: the results file holds it on windows.
        let ok = judge(&[
            linux(&["t::x"]),
            cell_for("windows", &["t::x", "t::win"], &[], ran("green", &["t::x", "t::win"], true, &[])),
        ]);
        assert_eq!(ok.1, Exit::Ok);
        assert!(ok.0.iter().any(|l| l.starts_with("not for linux: a t::win")), "{:?}", ok.0);
        // planted: the windows results lack it.
        let planted = judge(&[
            linux(&["t::x"]),
            cell_for("windows", &["t::x", "t::win"], &[], ran("green", &["t::x"], true, &[])),
        ]);
        assert_eq!(planted.1, Exit::NotMeasured);
        assert!(
            planted
                .0
                .iter()
                .any(|l| l.starts_with("ran on no system: ") && l.contains("a t::win")),
            "{:?}",
            planted.0
        );
    }

    #[test]
    fn a_file_attribute_rules_out_every_test_in_the_file_and_a_macro_with_a_test_is_reported() {
        let unix = "#![cfg(unix)]\n#[test] fn a() {}\nmod m { #[test] fn b() {} }\n";
        let (tests, macros) = rust_tests(unix, "", false).unwrap();
        let tests: Vec<_> = tests.into_iter().map(|t| (t.0, t.1)).collect();
        assert_eq!(tests, [("a".to_string(), vec!["linux"]), ("m::b".to_string(), vec!["linux"])]);
        assert!(macros.is_empty());
        // control: without the file attribute both systems keep them.
        let plain: Vec<_> = rust_tests("#[test] fn a() {}\n", "", false)
            .unwrap()
            .0
            .into_iter()
            .map(|t| (t.0, t.1))
            .collect();
        assert_eq!(plain, [("a".to_string(), vec!["linux", "windows"])]);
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
        let t = |b: &str, p: &str| NewTest {
            ws: "ws".into(),
            binary: b.into(),
            path: p.into(),
            on: vec!["linux", "windows"],
        };
        let (u, s) = (t("a", "tests::x"), t("b", "tests::y"));
        assert_eq!(
            filter_for(&[&u, &s], "ws").unwrap(),
            "(binary_id(=a) & test(/^(tests::x)$/)) | (binary_id(=b) & test(/^(tests::y)$/))"
        );
        let long: Vec<NewTest> = (0..80).map(|i| t("a", &format!("tests::{}_{i}", "x".repeat(40)))).collect();
        assert!(filter_for(&long.iter().collect::<Vec<_>>(), "ws").is_err());
    }

    fn cell(os: &'static str, outcome: Outcome) -> Cell {
        Cell {
            os,
            ws: "ws".into(),
            named: vec![("a".into(), "t::x".into()), ("a".into(), "t::y".into())],
            not_for: Vec::new(),
            outcome,
        }
    }

    /// A cell where only `named` is expected and `not_for` is ruled out by its cfg.
    fn cell_for(os: &'static str, named: &[&str], not_for: &[&str], outcome: Outcome) -> Cell {
        let pairs = |n: &[&str]| n.iter().map(|t| ("a".to_string(), t.to_string())).collect();
        Cell {
            os,
            ws: "ws".into(),
            named: pairs(named),
            not_for: pairs(not_for),
            outcome,
        }
    }

    #[test]
    fn a_failure_only_the_results_file_counts_is_named_without_an_error_text() {
        let tests = vec![
            json!({"binary": "b", "test": "t::listed", "failed": 1, "failures": [{"iteration": 1, "status": "FAIL", "error": "e"}]}),
            json!({"binary": "b", "test": "t::file_only", "failed": 2, "failures": [{"iteration": 1, "status": "FAIL", "error": null}]}),
            json!({"binary": "b", "test": "t::green", "failed": 0, "failures": []}),
        ];
        assert_eq!(
            unlisted_failures(&tests),
            ["b t::file_only: failed (in the results file, no error text in the log)"]
        );
    }

    /// Roadmap 1784: `--new` names the test that could not look and why, and says when a run did not ask.
    #[test]
    fn a_new_test_that_could_not_look_is_named_with_its_reason() {
        let mut cell = cell("linux", ran("not measured", &["t::x", "t::y"], true, &[]));
        let Outcome::Ran { notes: said, .. } = &mut cell.outcome else {
            unreachable!()
        };
        *said = notes(&json!({
            "verdict": {"not_measured": "1 passed, not measured: 1 tests (a t::y)"},
            "not_measured": {"tests": ["a t::y"], "reasons": ["root may read every folder"], "unreadable_lines": 0},
        }));
        let (lines, exit) = judge(&[cell]);
        assert_eq!(exit, Exit::NotMeasured);
        for want in [
            "  1 passed, not measured: 1 tests (a t::y)",
            "  a t::y: could not look: root may read every folder",
        ] {
            assert!(lines.contains(&want.to_string()), "{want:?} missing from {lines:?}");
        }
        assert_eq!(
            notes(&json!({"verdict": "green", "not_measured": {"unknown": "this run did not ask"}})),
            ["this run did not ask"]
        );
        assert!(notes(&json!({"verdict": "green", "not_measured": {"tests": [], "reasons": []}})).is_empty());
    }

    fn ran(verdict: &str, got: &[&str], same_head: bool, failures: &[&str]) -> Outcome {
        let ran = got.iter().map(|g| ("a".to_string(), g.to_string())).collect();
        Outcome::Ran {
            run: 7,
            verdict: verdict.into(),
            ran,
            same_head,
            failures: failures.iter().map(|f| f.to_string()).collect(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn red_wins_a_test_that_ran_nowhere_is_not_measured_and_one_missing_on_a_system_is_a_line() {
        let both = [
            ran("green", &["t::x", "t::y"], true, &[]),
            ran("green", &["t::x", "t::y"], true, &[]),
        ];
        assert_eq!(
            judge(&[cell("linux", both[0].clone()), cell("windows", both[1].clone())]).1,
            Exit::Ok
        );
        // `t::y` is expected on both and ran on linux only: not measured, by name, and the sum is the last line.
        let one = judge(&[
            cell("linux", ran("green", &["t::x", "t::y"], true, &[])),
            cell("windows", ran("green", &["t::x"], true, &[])),
        ]);
        assert_eq!(one.1, Exit::NotMeasured);
        assert!(
            one.0.iter().any(|l| l.starts_with("not measured on windows: a t::y (")),
            "{:?}",
            one.0
        );
        assert_eq!(
            one.0.last().map(String::as_str),
            Some("2 new tests: 1 ran on both systems, 1 not run on every system they are for")
        );
        // `t::y` ran nowhere: not measured.
        let none = judge(&[
            cell("linux", ran("green", &["t::x"], true, &[])),
            cell("windows", ran("green", &["t::x"], true, &[])),
        ]);
        assert_eq!(none.1, Exit::NotMeasured);
        assert!(none.0.contains(&"ran on no system: ws: a t::y".to_string()), "{:?}", none.0);
        // tests that are for linux only: windows has no run at all, is listed as "not for", and the result is ok.
        let unix_only = judge(&[
            cell_for("linux", &["t::x", "t::y"], &[], ran("green", &["t::x", "t::y"], true, &[])),
            cell_for("windows", &[], &["t::x", "t::y"], Outcome::NotForSystem),
        ]);
        assert_eq!(unix_only.1, Exit::Ok);
        assert!(
            unix_only.0.iter().any(|l| l.starts_with("not for windows: a t::x, a t::y")),
            "{:?}",
            unix_only.0
        );
        assert_eq!(
            unix_only.0.last().map(String::as_str),
            Some("2 new tests: 0 ran on both systems, 2 on linux only (not for windows)")
        );
        // expected on windows, and a run there that selected no test: not measured.
        assert_eq!(
            judge(&[
                cell("linux", ran("green", &["t::x", "t::y"], true, &[])),
                cell("windows", Outcome::NothingRan(9))
            ])
            .1,
            Exit::NotMeasured
        );
        // nothing ran on any system: still not measured.
        assert_eq!(
            judge(&[cell("linux", Outcome::NothingRan(8)), cell("windows", Outcome::NothingRan(9))]).1,
            Exit::NotMeasured
        );
        // another commit, or a run that could not be read: not measured.
        assert_eq!(
            judge(&[cell("linux", ran("green", &["t::x", "t::y"], false, &[]))]).1,
            Exit::NotMeasured
        );
        // red anywhere is 5 and prints the failure, even beside a run that could not be read.
        let red = judge(&[
            cell("linux", Outcome::NotMeasured("busy".into())),
            cell("windows", ran("red", &["t::x"], true, &["a t::y: FAIL panicked at x"])),
        ]);
        assert_eq!(red.1, Exit::Findings);
        assert!(red.0.contains(&"  a t::y: FAIL panicked at x".to_string()), "{:?}", red.0);
    }
}
