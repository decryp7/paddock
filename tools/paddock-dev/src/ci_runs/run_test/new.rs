// ci-runs-reader: `ci run-test --new`, the tests a branch adds, run on Linux and Windows before the landing
//! `ci run-test --new`: the Rust tests this branch adds, run once on Linux and on Windows from the pushed branch head, before the
//! landing, because twice a new test was green on the Mac and red only in the landing run (a Windows path, root in the Linux
//! container). Each run is the ordinary `ci run-test` of one workspace and one OS; the two systems run one after the other in this
//! version, inside one `--max`.
//!
//! A test is named by its test binary and its path inside the binary (module path from the file path and the `mod` blocks, then the
//! name), never by its bare name: `generated_typescript_is_current` exists 24 times in `crates`. It is new when its file at the head holds
//! a path the same file at the base lacks and no other changed file lost the bare name (a move). Whether a system compiles it out is read
//! from the `#[cfg]` attributes of the function, its enclosing modules and the file (`syn`). Limits: `#[path]` modules, tests a macro
//! generates and a `mod` declared in a file of another folder are not seen; such a test shows as "did not run".
//!
//! Left out, and printed: every other test of a changed file (a changed body, a moved test) and every script test (vitest, Playwright).
//! No test changed at all exits 0; changed test files with nothing to run exit 6, as does anything that could not be measured.

use super::{Os, RunTestArgs, filter};
use crate::git::Git;
use crate::merge_check::testnames;
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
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
    /// The systems that compile it out (`linux`, `windows`).
    pub excluded: Vec<&'static str>,
}

/// What the diff holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The tests to run.
    pub new: Vec<NewTest>,
    /// What is left out, one line each.
    pub left_out: Vec<String>,
}

/// `i` split at the commas that are not inside parentheses.
fn split_top(i: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, 0);
    for (n, c) in i.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&i[from..n]);
                from = n + 1;
            }
            _ => {}
        }
    }
    out.push(&i[from..]);
    out
}

/// The value of a `cfg` expression (no spaces) on `os`; a name this does not know (a feature) counts as compiled in.
fn cfg_on(e: &str, os: &str) -> bool {
    let inner = |p: &str| e.strip_prefix(p).and_then(|r| r.strip_suffix(')'));
    if let Some(i) = inner("not(") {
        !cfg_on(i, os)
    } else if let Some(i) = inner("all(") {
        split_top(i).iter().all(|p| cfg_on(p, os))
    } else if let Some(i) = inner("any(") {
        split_top(i).iter().any(|p| cfg_on(p, os))
    } else {
        match e {
            "unix" => os != "windows",
            "windows" => os == "windows",
            _ => e
                .strip_prefix("target_os=\"")
                .and_then(|r| r.strip_suffix('"'))
                .is_none_or(|v| v == os),
        }
    }
}

/// The `cfg(..)` expressions of `attrs`, spaces removed.
fn cfgs(attrs: &[syn::Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter_map(|a| match &a.meta {
            syn::Meta::List(l) if l.path.is_ident("cfg") => Some(l.tokens.to_string().replace(' ', "")),
            _ => None,
        })
        .collect()
}

/// A test of a file: its path inside the binary and the systems that compile it out.
type Seen = (String, Vec<&'static str>);

fn walk(items: &[syn::Item], prefix: &[String], inherited: &[String], out: &mut Vec<Seen>) {
    let is_test = |a: &[syn::Attribute]| {
        a.iter().any(|a| {
            a.path()
                .segments
                .last()
                .is_some_and(|s| matches!(s.ident.to_string().as_str(), "test" | "rstest" | "test_case"))
        })
    };
    for item in items {
        match item {
            syn::Item::Fn(f) if is_test(&f.attrs) => {
                let all: Vec<String> = inherited.iter().cloned().chain(cfgs(&f.attrs)).collect();
                let skip = ["linux", "windows"]
                    .into_iter()
                    .filter(|os| !all.iter().all(|c| cfg_on(c, os)))
                    .collect();
                out.push((
                    prefix
                        .iter()
                        .cloned()
                        .chain([f.sig.ident.to_string()])
                        .collect::<Vec<_>>()
                        .join("::"),
                    skip,
                ));
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    let all: Vec<String> = inherited.iter().cloned().chain(cfgs(&m.attrs)).collect();
                    let p: Vec<String> = prefix.iter().cloned().chain([m.ident.to_string()]).collect();
                    walk(inner, &p, &all, out);
                }
            }
            _ => {}
        }
    }
}

/// The tests of a Rust file whose module path from the file is `module` (`a::b`, or empty).
fn rust_tests(text: &str, module: &str) -> Result<Vec<Seen>, String> {
    let file = syn::parse_file(text).map_err(|e| format!("does not parse as Rust: {e}"))?;
    let prefix: Vec<String> = module.split("::").filter(|p| !p.is_empty()).map(str::to_string).collect();
    let mut out = Vec::new();
    walk(&file.items, &prefix, &cfgs(&file.attrs), &mut out);
    Ok(out)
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
                return Ok(if let Some(r) = rel.strip_prefix("src/") {
                    Some((dir.to_string(), pkg, module(r)))
                } else if let Some(r) = rel.strip_prefix("tests/") {
                    let (bin, rest) = r.split_once('/').unwrap_or((r.trim_end_matches(".rs"), ""));
                    Some((dir.to_string(), format!("{pkg}::{bin}"), module(rest)))
                } else {
                    None
                });
            }
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
    Ok(None)
}

fn bare(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// A changed Rust file: where it runs and its tests at the base and at the head.
struct Changed {
    path: String,
    place: Option<(String, String)>,
    before: Vec<Seen>,
    after: Vec<Seen>,
}

/// The tests the branch adds between `base` and `head`, and what it leaves out.
pub fn added_tests(git: &Git, base: &str, head: &str) -> Result<Found, String> {
    let (mut found, mut files) = (Found::default(), Vec::new());
    for p in git.changed_paths(base, head)? {
        if p.ends_with(".rs") {
            let place = locate(git, head, &p)?.or(locate(git, base, &p)?);
            let module = place.as_ref().map_or(String::new(), |l| l.2.clone());
            let tests = |rev: &str| -> Result<Vec<Seen>, String> {
                git.text_at(rev, &p)?
                    .map_or(Ok(Vec::new()), |t| rust_tests(&t, &module).map_err(|e| format!("{p}: {e}")))
            };
            let (before, after) = (tests(base)?, tests(head)?);
            if before.is_empty() && after.is_empty() {
                continue;
            }
            if place.is_none() {
                found.left_out.push(format!(
                    "{p}: {} test(s) in a file that is no unit or integration test source",
                    after.len()
                ));
                continue;
            }
            files.push(Changed {
                place: place.map(|l| (l.0, l.1)),
                path: p,
                before,
                after,
            });
        } else if testnames::is_source(&p) {
            let n = git.text_at(head, &p)?.map_or(Ok(Vec::new()), |t| testnames::names(&p, &t))?;
            if !n.is_empty() {
                found.left_out.push(format!("{p}: {} script test(s), not run by nextest", n.len()));
            }
        }
    }
    // The bare names each file lost: a test that appears elsewhere under such a name moved.
    let lost: Vec<BTreeSet<&str>> = files
        .iter()
        .map(|f| {
            f.before
                .iter()
                .map(|(n, _)| bare(n))
                .filter(|n| !f.after.iter().any(|(a, _)| bare(a) == *n))
                .collect()
        })
        .collect();
    for (i, f) in files.iter().enumerate() {
        let Some((ws, binary)) = &f.place else { continue };
        let mut left = 0;
        for (path, skip) in &f.after {
            let moved = lost.iter().enumerate().any(|(j, l)| j != i && l.contains(bare(path)));
            if f.before.iter().any(|(n, _)| n == path) || moved {
                left += 1;
            } else {
                found.new.push(NewTest {
                    ws: ws.clone(),
                    binary: binary.clone(),
                    path: path.clone(),
                    excluded: skip.clone(),
                });
            }
        }
        if left > 0 {
            found.left_out.push(format!(
                "{}: {left} test(s) of a changed file that are not new (a changed body or a move)",
                f.path
            ));
        }
    }
    found.new.sort();
    Ok(found)
}

/// The tests that run on `os` in workspace `ws`, as one filterset: per binary one `test(/^(a|b)$/)` over the exact paths (an anchored
/// alternation keeps it short). `None` when every test of the workspace is compiled out there.
pub fn filter_for(tests: &[&NewTest], ws: &str, os: &str) -> Result<Option<String>, String> {
    let here: Vec<&&NewTest> = tests.iter().filter(|t| t.ws == ws && !t.excluded.contains(&os)).collect();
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
    if clauses.is_empty() {
        return Ok(None);
    }
    filter(&clauses.join(" | ")).map(Some).map_err(|e| format!("{ws} on {os}: {e}"))
}

/// What came of one run, as far as the verdict needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every test of the workspace is compiled out on this system: nothing was dispatched.
    AllExcluded,
    /// The run could not be made or read.
    NotMeasured(String),
    /// A run finished.
    Ran {
        /// The run id.
        run: u64,
        /// `green`, `red` or `not measured`.
        verdict: String,
        /// The (binary, test) pairs its log shows.
        ran: Vec<(String, String)>,
        /// Whether the run tested the commit that was checked.
        same_head: bool,
        /// The failing tests with their first error, for a red run.
        failures: Vec<String>,
    },
}

/// One system and workspace: the tests named for it, the ones it compiles out, and the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// `linux` or `windows`.
    pub os: &'static str,
    /// The workspace folder.
    pub ws: String,
    /// The tests named for this system (`binary path`).
    pub named: Vec<(String, String)>,
    /// The tests this system compiles out.
    pub excluded: Vec<String>,
    /// The outcome.
    pub outcome: Outcome,
}

/// The lines and the exit of the whole command, worst first: red (5) before not measured (6) before ok.
pub fn judge(cells: &[Cell]) -> (Vec<String>, Exit) {
    let (mut lines, mut red, mut bad) = (Vec::new(), false, false);
    for c in cells {
        let head = format!("{} {}", c.os, c.ws);
        match &c.outcome {
            Outcome::AllExcluded => lines.push(format!(
                "{head}: all {} test(s) compiled out by cfg here: not dispatched",
                c.excluded.len()
            )),
            Outcome::NotMeasured(why) => {
                bad = true;
                lines.push(format!("{head}: not measured: {why}"));
            }
            Outcome::Ran {
                run,
                verdict,
                ran,
                same_head,
                failures,
            } => {
                let missing: Vec<&str> = c.named.iter().filter(|n| !ran.contains(n)).map(|n| n.1.as_str()).collect();
                let mut line = format!(
                    "{head}: {verdict} (run {run}): {} of {} ran",
                    c.named.len() - missing.len(),
                    c.named.len()
                );
                if !c.excluded.is_empty() {
                    line.push_str(&format!("; compiled out by cfg: {}", c.excluded.join(", ")));
                }
                if !missing.is_empty() {
                    line.push_str(&format!("; did not run: {}", missing.join(", ")));
                }
                if !same_head {
                    line.push_str("; the run tested another commit than the one checked");
                }
                lines.push(line);
                lines.extend(failures.iter().map(|f| format!("  {f}")));
                red |= verdict == "red";
                bad |= verdict != "green" || !missing.is_empty() || !same_head;
            }
        }
    }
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
    let found = added_tests(&git, &base, &head)
        .map_err(|e| not_measured(e, "Fix the file it names, or run the tests by hand with `ci run-test --filter`."))?;
    let left = found
        .left_out
        .iter()
        .map(|l| format!("left out: {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    if found.new.is_empty() {
        let text = format!(
            "no new Rust test between {base} and the branch head{}",
            if left.is_empty() { String::new() } else { format!("\n{left}") }
        );
        if found.left_out.is_empty() {
            return Ok(Report::new(
                json!({"new": 0}),
                format!("{text}: the branch changes no test, nothing to run"),
            ));
        }
        return Ok(Report::new(
            json!({"new": 0, "left_out": found.left_out}),
            format!("{text}\nnot measured: it changes tests, but none is new"),
        )
        .with_exit(Exit::NotMeasured));
    }
    if found.new.len() > MAX_NEW {
        return Err(not_measured(
            format!("{} new tests, more than the {MAX_NEW} one command runs", found.new.len()),
            "Run the tests by hand with `ci run-test --filter`.",
        ));
    }
    let all: Vec<&NewTest> = found.new.iter().collect();
    let workspaces: BTreeSet<&str> = all.iter().map(|t| t.ws.as_str()).collect();
    let mut cells = Vec::new();
    for ws in workspaces {
        for os in SYSTEMS {
            let on = |t: &&&NewTest| t.ws == ws && !t.excluded.contains(&os.input());
            let named: Vec<(String, String)> = all.iter().filter(on).map(|t| (t.binary.clone(), t.path.clone())).collect();
            let excluded: Vec<String> = all
                .iter()
                .filter(|t| t.ws == ws && t.excluded.contains(&os.input()))
                .map(|t| t.path.clone())
                .collect();
            let mut cell = Cell {
                os: os.input(),
                ws: ws.to_string(),
                named,
                excluded,
                outcome: Outcome::AllExcluded,
            };
            match filter_for(&all, ws, os.input()) {
                Ok(None) => {}
                Err(e) => cell.outcome = Outcome::NotMeasured(e),
                Ok(Some(f)) => {
                    cell.outcome = match max.checked_sub(started.elapsed()).filter(|d| !d.is_zero()) {
                        None => Outcome::NotMeasured("--max passed before this run could start".to_string()),
                        Some(left_time) => run_one(a, os, ws, &f, left_time, &head),
                    };
                }
            }
            cells.push(cell);
        }
    }
    let (mut lines, exit) = judge(&cells);
    lines.extend(found.left_out.iter().map(|l| format!("left out: {l}")));
    Ok(Report::new(json!({"results": lines}), lines.join("\n")).with_exit(exit))
}

/// One ordinary run-test of the workspace on `os`, with the time that is left of `--max`.
fn run_one(a: &RunTestArgs, os: Os, ws: &str, f: &str, left: Duration, head: &str) -> Outcome {
    let sub = RunTestArgs {
        os: Some(os),
        workspace: Some(ws.to_string()),
        filter: Some(f.to_string()),
        app: None,
        spec: None,
        project: None,
        stress: Some(1),
        new: false,
        base: None,
        git_ref: a.git_ref.clone(),
        max: crate::wait::fmt_duration(left),
        repo: a.repo.clone(),
        server: a.server.clone(),
        root: a.root.clone(),
    };
    match super::command(&sub) {
        Err(e) => Outcome::NotMeasured(e.text()),
        Ok(r) => {
            let text = |k: &str| r.data[k].as_str().unwrap_or_default().to_string();
            let tests = r.data["tests"].as_array().cloned().unwrap_or_default();
            let pair = |t: &serde_json::Value| {
                (
                    t["binary"].as_str().unwrap_or_default().to_string(),
                    t["test"].as_str().unwrap_or_default().to_string(),
                )
            };
            let failures = tests
                .iter()
                .flat_map(|t| {
                    let (b, n) = pair(t);
                    t["failures"].as_array().cloned().unwrap_or_default().into_iter().map(move |f| {
                        format!(
                            "{b} {n}: {} {}",
                            f["status"].as_str().unwrap_or("FAIL"),
                            f["error"].as_str().unwrap_or("first error not in the log; read the job log")
                        )
                    })
                })
                .collect();
            Outcome::Ran {
                run: r.data["run"].as_u64().unwrap_or(0),
                verdict: r.data["verdict"]
                    .as_str()
                    .map_or_else(|| "not measured".to_string(), str::to_string),
                ran: tests.iter().map(pair).collect(),
                same_head: text("head") == head,
                failures,
            }
        }
    }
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
    /// `b` (the name exists in `a`: it is new), a `#[cfg(unix)]` test to `a`, a test after a body that ends in `#[cfg(not(windows))]`
    /// statements (the shape of ci_host/links.rs:98: a neighbour's cfg must not excuse it), and moves `old` to another file of `b`.
    fn repo() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("run-new-tests-3", include_str!("new.rs"), |build, _| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            for (k, v) in [("user.name", "t"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
                git_in(build, &["config", k, v]);
            }
            let w = |p: &str, s: &str| {
                std::fs::create_dir_all(build.join(p).parent().unwrap()).unwrap();
                std::fs::write(build.join(p), s).unwrap();
            };
            w("ws/Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n");
            w("ws/a/Cargo.toml", "[package]\nname = \"a\"\n");
            w("ws/b/Cargo.toml", "[package]\nname = \"b\"\n");
            w(
                "ws/a/src/lib.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn same_name() {}\n}\n",
            );
            w("ws/b/src/lib.rs", "#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() {}\n}\n");
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "chore: base"]);
            git_in(build, &["checkout", "-qb", "fix/x"]);
            w(
                "ws/a/src/lib.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn same_name() {}\n    #[cfg(unix)]\n    #[test]\n    fn unix_only() {}\n}\n",
            );
            w(
                "ws/b/src/lib.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn same_name() {}\n    #[test]\n    fn shown() {\n        #[cfg(windows)]\n        assert!(true);\n        #[cfg(not(windows))]\n        assert!(true);\n    }\n    #[test]\n    fn after_it() {}\n}\n",
            );
            w("ws/b/src/other.rs", "#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() {}\n}\n");
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "feat: more"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        d
    }

    #[test]
    fn a_namesake_in_another_package_is_new_a_neighbours_cfg_excuses_nothing_and_a_move_is_not_new() {
        let d = repo();
        let found = added_tests(&Git::new(d.path()), "main", "fix/x").unwrap();
        let ids: Vec<(&str, &str, &str, Vec<&str>)> = found
            .new
            .iter()
            .map(|t| (t.ws.as_str(), t.binary.as_str(), t.path.as_str(), t.excluded.clone()))
            .collect();
        assert_eq!(
            ids,
            [
                ("ws", "a", "tests::unix_only", vec!["windows"]),
                ("ws", "b", "tests::after_it", vec![]),
                ("ws", "b", "tests::same_name", vec![]),
                ("ws", "b", "tests::shown", vec![]),
            ]
        );
        assert!(
            found
                .left_out
                .iter()
                .any(|l| l.contains("ws/b/src/other.rs") && l.contains("1 test")),
            "{:?}",
            found.left_out
        );
        // the positive control: the same ref on both sides changes no test.
        assert_eq!(added_tests(&Git::new(d.path()), "main", "main").unwrap(), Found::default());
    }

    #[test]
    fn a_filter_names_the_binary_and_the_exact_path_and_leaves_out_what_a_system_compiles_out() {
        let t = |b: &str, p: &str, ex: &[&'static str]| NewTest {
            ws: "ws".into(),
            binary: b.into(),
            path: p.into(),
            excluded: ex.to_vec(),
        };
        let (u, s) = (t("a", "tests::unix_only", &["windows"]), t("b", "tests::same_name", &[]));
        let all = [&u, &s];
        assert_eq!(
            filter_for(&all, "ws", "windows").unwrap().unwrap(),
            "(binary_id(=b) & test(/^(tests::same_name)$/))"
        );
        assert!(
            filter_for(&all, "ws", "linux")
                .unwrap()
                .unwrap()
                .starts_with("(binary_id(=a) & test(/^(tests::unix_only)$/)) | ")
        );
        assert_eq!(filter_for(&[&u], "ws", "windows").unwrap(), None);
        let long: Vec<NewTest> = (0..80).map(|i| t("a", &format!("tests::{}_{i}", "x".repeat(40)), &[])).collect();
        assert!(filter_for(&long.iter().collect::<Vec<_>>(), "ws", "linux").is_err());
    }

    #[test]
    fn cfg_expressions_are_read_for_each_system() {
        for (e, linux, windows) in [
            ("unix", true, false),
            ("windows", false, true),
            ("not(windows)", true, false),
            ("all(unix,not(target_os=\"macos\"))", true, false),
            ("any(windows,target_os=\"linux\")", true, true),
            ("feature=\"x\"", true, true),
        ] {
            assert_eq!((cfg_on(e, "linux"), cfg_on(e, "windows")), (linux, windows), "{e}");
        }
    }

    fn cell(outcome: Outcome) -> Cell {
        Cell {
            os: "linux",
            ws: "ws".into(),
            named: vec![("a".into(), "t::x".into()), ("a".into(), "t::y".into())],
            excluded: vec!["t::z".into()],
            outcome,
        }
    }

    fn ran(verdict: &str, got: &[&str], same_head: bool, failures: &[&str]) -> Outcome {
        Outcome::Ran {
            run: 7,
            verdict: verdict.into(),
            ran: got.iter().map(|g| ("a".to_string(), g.to_string())).collect(),
            same_head,
            failures: failures.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn red_wins_over_not_measured_and_a_missing_or_excluded_test_is_said() {
        let green = judge(&[cell(ran("green", &["t::x", "t::y"], true, &[]))]);
        assert_eq!(
            (green.1, green.0[0].as_str()),
            (Exit::Ok, "linux ws: green (run 7): 2 of 2 ran; compiled out by cfg: t::z")
        );
        let missing = judge(&[cell(ran("green", &["t::x"], true, &[]))]);
        assert_eq!(missing.1, Exit::NotMeasured);
        assert!(missing.0[0].ends_with("did not run: t::y"), "{:?}", missing.0);
        let other_head = judge(&[cell(ran("green", &["t::x", "t::y"], false, &[]))]);
        assert_eq!(other_head.1, Exit::NotMeasured);
        let red = judge(&[
            cell(Outcome::NotMeasured("busy".into())),
            cell(ran("red", &["t::x"], true, &["a t::y: FAIL panicked at x"])),
        ]);
        assert_eq!(red.1, Exit::Findings);
        assert_eq!(red.0.last().map(String::as_str), Some("  a t::y: FAIL panicked at x"));
        let excluded = judge(&[cell(Outcome::AllExcluded)]);
        assert_eq!(
            (excluded.1, excluded.0[0].as_str()),
            (Exit::Ok, "linux ws: all 1 test(s) compiled out by cfg here: not dispatched")
        );
    }
}
