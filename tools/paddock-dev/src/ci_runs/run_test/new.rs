// ci-runs-reader: `ci run-test --new`, the tests a branch adds, run on Linux and Windows before the landing
//! `ci run-test --new`: the Rust tests this branch adds or renames, run once on Linux and on Windows from the pushed branch head,
//! before the landing, because twice a new test was green on the Mac and red only in the landing run (a Windows path, root in the Linux
//! container). The names come from the merge check's reader ([`crate::merge_check`]'s `testnames`, `syn`), the changed files from
//! `Git::changed_paths`; each run is the ordinary `ci run-test` of one workspace and one OS, one after the other in this version.
//!
//! This version knows added and renamed tests only (a test whose body changed is not named), Rust only (scripts are no nextest tests),
//! and the tests a macro generates are not seen. Nothing found is said and exits 0; more than [`MAX_NEW`] names, a filter that is too
//! long, a file that cannot be read, a test outside any Cargo workspace or a branch that is not pushed as it stands is not measured (exit 6).

use super::{Os, RunTestArgs, filter};
use crate::git::Git;
use crate::merge_check::testnames;
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// The most new tests one command runs; more is a branch to split or a run of the whole plan.
pub const MAX_NEW: usize = 60;

/// The systems the tests run on.
pub const SYSTEMS: [Os; 2] = [Os::Linux, Os::Windows];

/// The folder of the Cargo workspace that holds `path` at `rev`: the nearest folder above it whose `Cargo.toml` has `[workspace]`.
fn workspace_of(git: &Git, rev: &str, path: &str) -> Result<Option<String>, String> {
    let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    while !dir.is_empty() {
        if let Some(t) = git.text_at(rev, &format!("{dir}/Cargo.toml"))?
            && t.parse::<toml::Table>().is_ok_and(|t| t.contains_key("workspace"))
        {
            return Ok(Some(dir.to_string()));
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
    Ok(None)
}

/// The systems a test is compiled out of, from the `#[cfg(..)]` lines just above its `fn` (lexical: a cfg on a module or the file is not
/// seen, so such a test missing on a system is reported as missing, never as excluded).
fn cfg_excluded(text: &str, name: &str) -> Vec<&'static str> {
    let lines: Vec<&str> = text.lines().collect();
    let Some(at) = lines.iter().position(|l| l.contains(&format!("fn {name}("))) else {
        return Vec::new();
    };
    let attrs: String = lines[at.saturating_sub(6)..at]
        .iter()
        .filter(|l| l.trim_start().starts_with("#[cfg("))
        .copied()
        .collect();
    let any = |ws: &[&str]| ws.iter().any(|w| attrs.contains(w));
    let mut out = Vec::new();
    if any(&[
        "cfg(unix)",
        "cfg(target_os = \"linux\")",
        "cfg(target_os = \"macos\")",
        "cfg(not(windows))",
        "cfg(not(target_os = \"windows\"))",
    ]) {
        out.push("windows");
    }
    if any(&[
        "cfg(windows)",
        "cfg(target_os = \"windows\")",
        "cfg(target_os = \"macos\")",
        "cfg(not(unix))",
        "cfg(not(target_os = \"linux\"))",
    ]) {
        out.push("linux");
    }
    out
}

/// New tests by workspace: each name with the systems it is compiled out of.
pub type Added = BTreeMap<String, BTreeMap<String, Vec<&'static str>>>;

/// The Rust tests at `head` that `base` lacks in the changed files, by workspace and with the systems each is compiled out of (a name
/// that only moved between changed files is not new). A path outside every workspace is an error: its tests would be left out unsaid.
pub fn added_tests(git: &Git, base: &str, head: &str) -> Result<Added, String> {
    let paths: Vec<String> = git.changed_paths(base, head)?.into_iter().filter(|p| p.ends_with(".rs")).collect();
    let mut before = BTreeSet::new();
    let mut after: Vec<(String, String, Vec<&'static str>)> = Vec::new();
    for p in &paths {
        if let Some(text) = git.text_at(base, p)? {
            before.extend(testnames::names(p, &text)?);
        }
        if let Some(text) = git.text_at(head, p)? {
            let names = testnames::names(p, &text)?;
            if names.is_empty() {
                continue;
            }
            let ws = workspace_of(git, head, p)?.ok_or_else(|| format!("{p} is in no Cargo workspace at the branch head"))?;
            after.extend(names.into_iter().map(|n| {
                let skip = cfg_excluded(&text, &n);
                (ws.clone(), n, skip)
            }));
        }
    }
    let mut out = Added::new();
    for (ws, n, skip) in after {
        if !before.contains(&n) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.entry(ws).or_default().insert(n, skip);
        }
    }
    Ok(out)
}

/// One run per workspace: its folder and the filterset that selects the names by the end of the test path (`(^|::)a|b$`; the module is not
/// known here, so a same-named old test may run too, which only costs time). Over [`MAX_NEW`] names or a too long filter is an error.
pub fn plan(added: &Added) -> Result<Vec<(String, String)>, String> {
    let total: usize = added.values().map(BTreeMap::len).sum();
    if total > MAX_NEW {
        return Err(format!(
            "{total} added tests, more than the {MAX_NEW} one command runs: run the plan's tests with a landing trial instead"
        ));
    }
    added
        .iter()
        .map(|(ws, names)| {
            let alt = names.keys().cloned().collect::<Vec<_>>().join("|");
            filter(&format!("test(/(^|::)({alt})$/)"))
                .map(|f| (ws.clone(), f))
                .map_err(|e| format!("{ws}: {e}"))
        })
        .collect()
}

/// What one system ran of the named tests: the line, and whether it is a failure to measure. `ran` are the test names the run's log shows.
/// A name compiled out of `os` (see [`cfg_excluded`]) is said as such, not as missing; no test at all is not measured unless every name
/// is compiled out there.
pub fn coverage(names: &BTreeMap<String, Vec<&'static str>>, os: &str, ran: &[String]) -> (String, bool) {
    let ran_it = |n: &str| ran.iter().any(|r| r == n || r.ends_with(&format!("::{n}")));
    let (mut missing, mut excluded, mut ok) = (Vec::new(), Vec::new(), 0);
    for (n, skip) in names {
        match (ran_it(n), skip.contains(&os)) {
            (true, _) => ok += 1,
            (false, true) => excluded.push(n.as_str()),
            (false, false) => missing.push(n.as_str()),
        }
    }
    let mut line = format!("{ok} of {} ran", names.len());
    if !excluded.is_empty() {
        line.push_str(&format!("; compiled out on {os} by cfg: {}", excluded.join(", ")));
    }
    if !missing.is_empty() {
        line.push_str(&format!("; did not run: {}", missing.join(", ")));
    }
    (line, ok == 0 && excluded.len() < names.len() || !missing.is_empty())
}

fn not_measured(what: String, next: &str) -> CliError {
    CliError::new(Exit::NotMeasured, format!("not measured: {what}")).with_hint(next)
}

/// `ci run-test --new`.
pub fn command(a: &RunTestArgs) -> Result<Report, CliError> {
    let root = a
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| crate::ci_runs::find_root(&d)))
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let git = Git::new(&root);
    let branch = super::branch(&a.git_ref).map_err(CliError::usage)?;
    let head = git
        .text(&["rev-parse", "HEAD"])
        .map_err(|e| not_measured(e, "Run it inside the branch's checkout."))?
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
    let added = added_tests(&git, &base, &head)
        .map_err(|e| not_measured(e, "Fix the file it names, or run the tests by hand with `ci run-test --filter`."))?;
    let runs = plan(&added).map_err(|e| not_measured(e, "Run the tests by hand with `ci run-test --filter`."))?;
    if runs.is_empty() {
        return Ok(Report::new(
            json!({"added": 0}),
            format!("no added or renamed Rust test between {base} and the branch head: nothing to run"),
        ));
    }
    let (mut lines, mut exit) = (Vec::new(), Exit::Ok);
    for (ws, f) in &runs {
        for os in SYSTEMS {
            let sub = RunTestArgs {
                os: Some(os),
                workspace: Some(ws.clone()),
                filter: Some(f.clone()),
                app: None,
                spec: None,
                project: None,
                stress: Some(1),
                new: false,
                base: None,
                git_ref: a.git_ref.clone(),
                max: a.max.clone(),
                repo: a.repo.clone(),
                server: a.server.clone(),
                root: a.root.clone(),
            };
            let (line, e) = match super::command(&sub) {
                Ok(r) => {
                    let ran: Vec<String> = r.data["tests"]
                        .as_array()
                        .map(|t| t.iter().filter_map(|t| t["test"].as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    let (what, bad) = coverage(&added[ws], os.input(), &ran);
                    let e = if bad && matches!(r.exit, Exit::Ok) {
                        Exit::NotMeasured
                    } else {
                        r.exit
                    };
                    let verdict = r.data["verdict"].as_str().unwrap_or("not measured");
                    (format!("{} {ws}: {verdict} (run {}): {what}", os.input(), r.data["run"]), e)
                }
                Err(e) => (format!("{} {ws}: not measured: {}", os.input(), e.text()), Exit::NotMeasured),
            };
            lines.push(line);
            exit = match (&exit, &e) {
                (Exit::Ok, _) => e,
                (Exit::Findings, Exit::NotMeasured) => Exit::NotMeasured,
                _ => exit,
            };
        }
    }
    Ok(Report::new(json!({"workspaces": runs.len(), "results": lines}), lines.join("\n")).with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn git_in(dir: &Path, args: &[&str]) {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    }

    /// `main` with a workspace `ws` (test `old_one` in `lib.rs`, a file `notes.txt`); the branch `fix/x` adds `new_one`, moves `old_one` to
    /// another file, adds a test outside nextest's reach (`not_a_test`) and changes the text file.
    fn repo() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("run-new-tests", include_str!("new.rs"), |build, _| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            git_in(build, &["config", "user.name", "t"]);
            git_in(build, &["config", "user.email", "t@example.invalid"]);
            git_in(build, &["config", "commit.gpgsign", "false"]);
            let w = |p: &str, s: &str| {
                std::fs::create_dir_all(build.join(p).parent().unwrap()).unwrap();
                std::fs::write(build.join(p), s).unwrap();
            };
            w("ws/Cargo.toml", "[workspace]\nmembers = []\n");
            w("ws/src/lib.rs", "#[test]\nfn old_one() {}\n");
            w("notes.txt", "a\n");
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "chore: base"]);
            git_in(build, &["checkout", "-qb", "fix/x"]);
            w("ws/src/lib.rs", "#[test]\nfn new_one() {}\nfn not_a_test() {}\n");
            w("ws/src/other.rs", "#[test]\nfn old_one() {}\n");
            w("notes.txt", "b\n");
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-qm", "feat: more"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        d
    }

    #[test]
    fn only_the_tests_the_branch_adds_are_named_by_workspace_and_a_moved_one_is_not_new() {
        let d = repo();
        let git = Git::new(d.path());
        let added = added_tests(&git, "main", "fix/x").unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added["ws"].keys().collect::<Vec<_>>(), ["new_one"]);
        // positive control: hiding the signal (the same ref on both sides) finds nothing.
        assert!(added_tests(&git, "main", "main").unwrap().is_empty());
        assert_eq!(plan(&added).unwrap(), [("ws".to_string(), "test(/(^|::)(new_one)$/)".to_string())]);
    }

    #[test]
    fn more_than_the_most_or_a_filter_that_is_too_long_is_not_planned() {
        let many: BTreeMap<String, Vec<&str>> = (0..=MAX_NEW).map(|i| (format!("t{i}"), Vec::new())).collect();
        assert!(plan(&BTreeMap::from([("ws".to_string(), many)])).unwrap_err().contains("more than"));
        let long: BTreeMap<String, Vec<&str>> = (0..50).map(|i| (format!("{}_{i}", "x".repeat(60)), Vec::new())).collect();
        assert!(plan(&BTreeMap::from([("ws".to_string(), long)])).is_err());
    }

    #[test]
    fn what_ran_is_compared_with_the_names_and_a_cfg_exclusion_is_said_as_such() {
        let names: BTreeMap<String, Vec<&'static str>> =
            BTreeMap::from([("a".into(), vec![]), ("only_unix".into(), vec!["windows"]), ("c".into(), vec![])]);
        let ran = ["m::a".to_string(), "c".to_string()];
        assert_eq!(
            coverage(&names, "linux", &ran),
            ("2 of 3 ran; did not run: only_unix".to_string(), true)
        );
        assert_eq!(
            coverage(&names, "windows", &ran),
            ("2 of 3 ran; compiled out on windows by cfg: only_unix".to_string(), false)
        );
        // nothing ran: not measured, unless every name is compiled out there.
        assert!(coverage(&names, "windows", &[]).1);
        let all: BTreeMap<String, Vec<&'static str>> = BTreeMap::from([("u".into(), vec!["windows"])]);
        assert!(!coverage(&all, "windows", &[]).1);
        // the cfg lines above a fn are read, a module's are not.
        assert_eq!(cfg_excluded("#[cfg(unix)]\n#[test]\nfn u() {}\n", "u"), ["windows"]);
        assert!(cfg_excluded("#[test]\nfn u() {}\n", "u").is_empty());
    }
}
