//! `./dev check secrets` (roadmap 703): the one search for secrets with gitleaks, for a push and for CI's gitleaks job (ER-62).
//! `.gitea/actions/gitleaks/action.yml` owns the version: the action fetches that release, this command reads the version from it, and a
//! machine without it has not looked (exit 6); nothing is downloaded here.
//!
//! CI searches the whole tree and the branch's commits. A push searches the commits, also what a merge commit adds itself.

use crate::ci_tool::{Ran, ToolCall};
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The action that names the version.
pub const ACTION: &str = ".gitea/actions/gitleaks/action.yml";
/// The options of each search. With `-l error` the program writes to its error output only what went wrong.
pub const OPTIONS: &[&str] = &[
    "--config",
    ".gitleaks.toml",
    "--redact=100",
    "--no-banner",
    "--exit-code",
    "1",
    "-l",
    "error",
    "-f",
    "json",
];

/// One finding: where, and by which rule. The value is never read (`--redact=100`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The file.
    pub file: String,
    /// The line.
    pub line: u64,
    /// The rule of gitleaks.
    pub rule: String,
    /// The commit.
    pub commit: String,
}

/// The version that `action` pins.
pub fn pinned(action: &str) -> Option<&str> {
    action
        .lines()
        .find_map(|l| l.trim().strip_prefix("VERSION="))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The findings in a report of gitleaks (`-f json`).
pub fn parse(report: &str) -> Result<Vec<Found>, String> {
    let rows: Vec<Value> = serde_json::from_str(report).map_err(|e| e.to_string())?;
    let text = |r: &Value, key: &str| r[key].as_str().unwrap_or("?").to_string();
    Ok(rows
        .iter()
        .map(|r| Found {
            file: text(r, "File"),
            line: r["StartLine"].as_u64().unwrap_or(0),
            rule: text(r, "RuleID"),
            commit: match r["Commit"].as_str() {
                Some(c) if !c.is_empty() => c.chars().take(10).collect(),
                _ => "none, in the tree".to_string(),
            },
        })
        .collect())
}

/// What is searched.
#[derive(Debug, Clone, Copy)]
pub enum Part<'a> {
    /// The files as they are checked out.
    Tree,
    /// The commits `<base>..<tip>`.
    Commits(&'a str),
}

/// What one search came to. gitleaks ends with 0 when it found nothing and with 1 when it did; anything else, an end that its report does
/// not match, or anything on its error output has not looked: where git fails or warns, gitleaks stops reading and still ends well with an
/// empty report.
pub fn judge(ran: &Result<Ran, String>, report: Option<&str>) -> Result<Vec<Found>, String> {
    if let Ok(said) = ran.as_ref().map(|r| r.stderr.trim())
        && let Some(line) = said.lines().next()
    {
        return Err(format!("gitleaks did not read all of it: {line}"));
    }
    if let Some(why) = crate::ci_tool::probe_failure("gitleaks", ran) {
        let found = report.and_then(|r| parse(r).ok()).unwrap_or_default();
        return if found.is_empty() { Err(why) } else { Ok(found) };
    }
    match report.map(parse) {
        Some(Ok(found)) if found.is_empty() => Ok(found),
        _ => Err("gitleaks ended well without an empty report".into()),
    }
}

/// Whether the `git log` that gitleaks read from came to its own good end, by the events that git writes about itself (`GIT_TRACE2_EVENT`,
/// <https://git-scm.com/docs/api-trace2>). gitleaks says nothing about a git that died, and an empty answer looks clean. Its count of commits
/// does not tell either: it leaves out those without a change of text.
fn git_ended(events: &str) -> Result<(), String> {
    let events: Vec<Value> = events.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let is_log = |e: &&Value| e["event"] == "start" && e["argv"].as_array().is_some_and(|words| words.iter().any(|w| w == "log"));
    let log = events.iter().find(is_log).ok_or("gitleaks started no git that reads the commits")?;
    match events.iter().find(|e| e["event"] == "exit" && e["sid"] == log["sid"]) {
        Some(end) if end["code"] == 0 => Ok(()),
        Some(end) => Err(format!("the git that gitleaks read from ended with exit {}", end["code"])),
        None => Err("the git that gitleaks read from died before its end, so not all commits were read".into()),
    }
}

/// The gitleaks of `version`: the one on the search path, or the one kept beside the build folders ([`crate::places::local_tool`]).
fn program(root: &Path, version: &str, env: &HashMap<String, String>, log: &mut Vec<u8>) -> Result<String, String> {
    let get = |k: &str| env.get(k).cloned();
    let kept = crate::places::local_tool(root, &get, "gitleaks", version).map(|p| p.to_string_lossy().into_owned());
    for tool in ["gitleaks".to_string()].into_iter().chain(kept.clone()) {
        // per-item: at most two programs.
        let ran = ToolCall::new(&tool).args(["version"]).cwd(root).run(env, log);
        if ran.is_ok_and(|r| r.success && r.stdout.trim() == version) {
            return Ok(tool);
        }
    }
    Err(format!(
        "no gitleaks {version} on this machine (looked on the PATH and at {})",
        kept.unwrap_or_else(|| "no kept folder: the dev-targets folder is not known".into())
    ))
}

/// Searches `part` of the repository at `root`.
pub fn search(root: &Path, part: Part<'_>, env: &HashMap<String, String>) -> Result<Vec<Found>, String> {
    search_with(root, part, env, crate::git::driver_exe().as_deref())
}

/// [`search`] with `drivers` as the program of the merge drivers. git makes each merge again to show what the merge commit adds, and starts
/// them for it. The ones a checkout is set to go through its `./dev`, which first builds a tool that is not there and says so on the error
/// output: gitleaks takes that for a fault of git and stops reading.
fn search_with(root: &Path, part: Part<'_>, env: &HashMap<String, String>, drivers: Option<&str>) -> Result<Vec<Found>, String> {
    let action = std::fs::read_to_string(root.join(ACTION)).map_err(|e| format!("{ACTION} could not be read: {e}"))?;
    let version = pinned(&action).ok_or_else(|| format!("{ACTION} names no VERSION="))?;
    let mut log = Vec::new();
    let tool = program(root, version, env, &mut log)?;
    let dir = tempfile::tempdir().map_err(|e| format!("no folder for the report: {e}"))?;
    let report = dir.path().join("report.json");
    let (mode, commits) = match part {
        Part::Tree => ("dir", None),
        // `remerge`: what a merge commit holds beyond git's own merge of its parents, which a plain log never shows.
        Part::Commits(range) => ("git", Some(format!("--log-opts=--diff-merges=remerge {range}"))),
    };
    let events = dir.path().join("git-events.json");
    let mut call = ToolCall::new(tool).env("GIT_TRACE2_EVENT", events.to_string_lossy());
    for (key, value) in drivers.map(driver_env).unwrap_or_default() {
        call = call.env(key, value);
    }
    let ran = call
        .args([mode, "."])
        .args(OPTIONS.iter().copied())
        .args(["-r".to_string(), report.to_string_lossy().into_owned()])
        .args(commits)
        .cwd(root)
        .run(env, &mut log);
    let found = judge(&ran, std::fs::read_to_string(&report).ok().as_deref())?;
    if found.is_empty() && matches!(part, Part::Commits(_)) {
        git_ended(&std::fs::read_to_string(&events).unwrap_or_default())?;
    }
    Ok(found)
}

/// How many commits `range` has.
fn commits(root: &Path, range: &str) -> Result<String, String> {
    let count = crate::worktree::git::git_at(root).text(&["rev-list", "--count", range]);
    count
        .map(|n| n.trim().to_string())
        .map_err(|e| format!("the commits {range} could not be counted: {e}"))
}

/// The merge drivers of the program `exe`, for the git that gitleaks starts, each without its error output: a driver that leaves a conflict
/// says so there, and gitleaks stops reading at any word it gets from git. Nothing is hidden by it, because a merge whose driver failed shows
/// more lines and not fewer, and what git and gitleaks say themselves still arrives.
///
/// Every failure of a driver is a plain conflict for git. An exit above 128 would crash it (a segmentation fault in git 2.98) before it shows
/// one commit, and gitleaks calls the empty answer clean.
fn driver_env(exe: &str) -> Vec<(String, String)> {
    let mut env = crate::merge_drivers::config_env(exe);
    for (key, value) in &mut env {
        // The shell that git starts a driver through takes this form on every system.
        if key.starts_with("GIT_CONFIG_VALUE_") {
            value.push_str(" 2>/dev/null || exit 1");
        }
    }
    env
}

/// A value that looks like a token, built from parts so that no file of this repository holds one.
fn planted_value() -> String {
    ["glpat", "-abcdefghijklmnopqrst"].concat()
}

/// A line that holds it.
fn planted() -> String {
    format!("token = \"{}\"\n", planted_value())
}

/// The positive control (ER-33): in a repository of its own, a planted value is found in the tree and in a commit, and a range that is not
/// there is not called clean. Run by CI's job before its search.
pub fn control(root: &Path, env: &HashMap<String, String>) -> Result<(), String> {
    let action = std::fs::read_to_string(root.join(ACTION)).map_err(|e| format!("{ACTION} could not be read: {e}"))?;
    let dir = tempfile::tempdir().map_err(|e| format!("no folder for the control: {e}"))?;
    let there = dir.path();
    let git = |args: &[&str]| {
        let settings = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=no-hooks",
        ];
        let all: Vec<&str> = settings.iter().chain(args).copied().collect();
        crate::worktree::git::git_at(there)
            .text(&all)
            .map_err(|e| format!("the control's repository: {e}"))
    };
    let write = |file: &str, text: &str| std::fs::write(there.join(file), text).map_err(|e| format!("the control's file {file}: {e}"));
    git(&["init", "-q"])?;
    std::fs::create_dir_all(there.join(ACTION).parent().unwrap_or(there)).map_err(|e| e.to_string())?;
    write(ACTION, &action)?;
    write(".gitleaks.toml", "[extend]\nuseDefault = true\n")?;
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "start"])?;
    write("planted.txt", &planted())?;
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "planted"])?;
    // The kept program belongs to this repository; the control's own has no folder for it.
    let mut env = env.clone();
    let get = |k: &str| env.get(k).cloned();
    if let Ok(kept) = crate::places::dev_targets(root, &get) {
        env.insert(crate::places::DEV_TARGETS_ENV.into(), kept.display().to_string());
    }
    // To the exit code, on the path of the command: a search that finds and a command that ends well would be a green job with a secret.
    for (tree, range) in [(true, None), (false, Some("HEAD~1..HEAD"))] {
        // per-item: the two ways of searching.
        let ran = report(there, tree, range, &env).map_err(|e| format!("the control: {}", e.message))?;
        if ran.exit != Exit::Findings || ran.text.lines().count() != 1 || ran.text.contains(planted_value().as_str()) {
            return Err(format!(
                "the control's planted value did not fail the search once, unshown (tree: {tree}, range: {range:?}): exit {}",
                ran.exit.code()
            ));
        }
    }
    match report(there, false, Some("no-such-branch..HEAD"), &env) {
        Err(e) if e.exit == Exit::NotMeasured => Ok(()),
        _ => Err("the control's missing range was not said to be unsearched".into()),
    }
}

/// `./dev check secrets [--control] [--tree] [--range <base>..<tip>]`.
pub fn command(root: Option<PathBuf>, tree: bool, range: Option<&str>, with_control: bool) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    if !tree && range.is_none() {
        return Err(CliError::new(
            Exit::Usage,
            "check secrets: nothing to search. Next: give --tree, --range <base>..<tip> or both",
        ));
    }
    let env: HashMap<String, String> = paddock_env::vars().collect();
    if with_control {
        control(&root, &env).map_err(not_measured)?;
    }
    report(&root, tree, range, &env)
}

fn not_measured(why: String) -> CliError {
    CliError::new(
        Exit::NotMeasured,
        format!(
            "check secrets: not measured: {why}. Next: a missing program: put the gitleaks release that {ACTION} pins there (check its SHA-256; it is never downloaded here); else read the message"
        ),
    )
}

/// The search of the tree, of `range` or of both, with the exit that says what it came to.
fn report(root: &Path, tree: bool, range: Option<&str>, env: &HashMap<String, String>) -> Result<Report, CliError> {
    let parts: Vec<Part<'_>> = tree.then_some(Part::Tree).into_iter().chain(range.map(Part::Commits)).collect();
    let mut found = Vec::new();
    for part in parts {
        // per-item: at most the tree and one range.
        found.extend(search(root, part, env).map_err(not_measured)?);
    }
    let rows: Vec<Value> = found
        .iter()
        .map(|f| json!({ "file": f.file, "line": f.line, "rule": f.rule, "commit": f.commit }))
        .collect();
    let json = json!({ "tree": tree, "range": range, "found": rows });
    if found.is_empty() {
        let mut what: Vec<String> = tree.then(|| "the tree".into()).into_iter().collect();
        if let Some(range) = range {
            what.push(format!(
                "the commits {range} ({} commits)",
                commits(root, range).map_err(not_measured)?
            ));
        }
        return Ok(Report::new(json, format!("gitleaks: nothing in {}", what.join(" and "))));
    }
    let lines: Vec<String> = found
        .iter()
        .map(|f| {
            format!(
                "::error file={},line={}::gitleaks rule {} (commit {}). A real secret: stop, tell the owner, who revokes it first. A test value: build it from parts, also in the commit that brought it",
                f.file, f.line, f.rule, f.commit
            )
        })
        .collect();
    Ok(Report::new(json, lines.join("\n")).with_exit(Exit::Findings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(success: bool, how: &str) -> Result<Ran, String> {
        Ok(Ran {
            success,
            how: how.into(),
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    const ONE: &str = r#"[{"File":"a.rs","StartLine":3,"RuleID":"jwt","Commit":"0123456789abcdef","Secret":"REDACTED"}]"#;

    #[test]
    fn only_an_end_that_its_report_matches_has_looked() {
        assert_eq!(judge(&ran(true, "exit 0"), Some("[]")), Ok(vec![]));
        let found = judge(&ran(false, "exit 1"), Some(ONE)).unwrap();
        assert_eq!((found[0].line, found[0].commit.as_str()), (3, "0123456789"));
        for (end, report) in [
            (ran(true, "exit 0"), None),
            (ran(true, "exit 0"), Some("no json")),
            (ran(true, "exit 0"), Some(ONE)),
            (ran(false, "exit 1"), None),
            (ran(false, "exit 1"), Some("[]")),
            (Err("no such file".into()), None),
        ] {
            assert!(judge(&end, report).is_err(), "{end:?} {report:?}");
        }
    }

    /// A repository of its own with this one's action and the default rules, and the environment in which the search there finds this
    /// repository's kept program.
    struct Sample {
        dir: tempfile::TempDir,
        start: String,
        env: HashMap<String, String>,
    }

    impl Sample {
        fn new() -> Sample {
            let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let mut env: HashMap<String, String> = paddock_env::vars().collect();
            let action = std::fs::read_to_string(real.join(ACTION)).unwrap();
            let get = |k: &str| env.get(k).cloned();
            if let Ok(dt) = crate::places::dev_targets(&real, &get) {
                env.insert(crate::places::DEV_TARGETS_ENV.into(), dt.display().to_string());
            }
            let mut sample = Sample {
                dir: tempfile::tempdir().unwrap(),
                start: String::new(),
                env,
            };
            sample.git(&["init", "-q", "-b", "main"]);
            // No name is guessed: where git cannot, a merge would end before its conflict.
            sample.git(&["config", "user.useConfigOnly", "true"]);
            std::fs::create_dir_all(sample.root().join(ACTION).parent().unwrap()).unwrap();
            std::fs::write(sample.root().join(".gitleaks.toml"), "[extend]\nuseDefault = true\n").unwrap();
            sample.start = sample.commit(ACTION, &action);
            sample
        }

        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn git(&self, args: &[&str]) -> String {
            self.try_git(args).unwrap().trim().to_string()
        }

        /// Merges `side`, which conflicts, and ends the merge by hand with `text` in `file`. Returns the merge commit.
        fn end_by_hand(&self, file: &str, text: &str) -> String {
            // It fails for a conflict, and also where it cannot begin: the two parents tell.
            assert!(self.try_git(&["merge", "-q", "side"]).is_err(), "the two lines conflict");
            let merge = self.commit(file, text);
            let parents = self.git(&["rev-parse", "HEAD^@"]);
            assert_eq!(parents.lines().count(), 2, "a merge commit: {parents}");
            merge
        }

        fn try_git(&self, args: &[&str]) -> Result<String, String> {
            let settings = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "core.hooksPath=no-hooks",
            ];
            let all: Vec<&str> = settings.iter().chain(args).copied().collect();
            crate::worktree::git::git_at(self.root()).text(&all).map_err(|e| e.to_string())
        }

        fn commit(&self, file: &str, text: &str) -> String {
            std::fs::write(self.root().join(file), text).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", file]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// Why the pinned program cannot be run here, if it cannot.
        fn without_the_program(&self) -> Option<String> {
            let action = std::fs::read_to_string(self.root().join(ACTION)).unwrap();
            program(self.root(), pinned(&action).unwrap(), &self.env, &mut Vec::new()).err()
        }
    }

    /// The positive control on the real program: a value in a commit is found even after a later commit removes it, and the range
    /// without it is clean.
    #[test]
    fn the_pinned_gitleaks_finds_a_value_in_the_commits_of_a_range() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let clean = s.commit("a.txt", "nothing here\n");
        let added = s.commit("token.txt", &planted());
        std::fs::remove_file(s.root().join("token.txt")).unwrap();
        let removed = s.commit("b.txt", "gone again\n");
        assert_eq!(
            search(s.root(), Part::Commits(&format!("{}..{clean}", s.start)), &s.env),
            Ok(vec![])
        );
        let found = search(s.root(), Part::Commits(&format!("{}..{removed}", s.start)), &s.env).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].file.as_str(), found[0].rule.as_str()), ("token.txt", "gitlab-pat"));
        assert!(added.starts_with(&found[0].commit), "{found:?} {added}");
    }

    /// git ends a range it cannot read with a message, and gitleaks then ends well with an empty report, having read nothing.
    #[test]
    fn a_range_that_is_not_there_has_not_looked() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let looked = search(s.root(), Part::Commits("no-such-branch..HEAD"), &s.env);
        assert!(looked.is_err(), "{looked:?}");
    }

    /// What is typed while a conflict is resolved stands in no commit of either side.
    #[test]
    fn a_value_that_a_merge_commit_adds_itself_is_found() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        s.git(&["checkout", "-q", "-b", "side"]);
        s.commit("line.txt", "of the side\n");
        s.git(&["checkout", "-q", "main"]);
        s.commit("line.txt", "of main\n");
        let merge = s.end_by_hand("line.txt", &planted());
        let found = search(s.root(), Part::Commits(&format!("{}..{merge}", s.start)), &s.env).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(merge.starts_with(&found[0].commit), "{found:?} {merge}");
    }

    /// The merge is made again by the tool's own program and not by the checkout's `./dev`, which may have to be built first and says so.
    #[cfg(unix)]
    #[test]
    fn a_merge_is_made_again_without_the_drivers_of_the_checkout() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let ours = s.root().join("ours.sh");
        std::fs::write(&ours, "#!/bin/sh\ncat \"$5\" >> \"$4\"\n").unwrap();
        std::fs::set_permissions(&ours, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        s.commit(".gitattributes", "notes.md merge=lessons\n");
        let dev = "echo 'dev: building' >&2; cat %B >> %A; true";
        s.git(&["config", "merge.lessons.driver", dev]);
        s.git(&["checkout", "-q", "-b", "side"]);
        s.commit("notes.md", "of the side\n");
        s.git(&["checkout", "-q", "main"]);
        s.commit("notes.md", "of main\n");
        s.git(&["merge", "-q", "--no-edit", "side"]);
        let range = format!("{}..HEAD", s.start);
        let look = |drivers| search_with(s.root(), Part::Commits(&range), &s.env, drivers);
        assert!(look(None).is_err_and(|why| why.contains("dev: building")), "the control");
        assert_eq!(look(ours.to_str()), Ok(vec![]));
    }

    /// Shell lines of a driver that starts and leaves a conflict, as ours do where a person has to choose.
    const CONFLICT: &str = "echo 'lists-driver: 1 conflict(s)' >&2; exit 1";

    impl Sample {
        /// A merge of `notes.md`, a file of a driver, that a person ended by writing `text`. The range with it, and its commit.
        fn merged_by_hand(&self, text: &str) -> (String, String) {
            self.commit(".gitattributes", "notes.md merge=lists\n");
            self.git(&["checkout", "-q", "-b", "side"]);
            self.commit("notes.md", "of the side\n");
            self.git(&["checkout", "-q", "main"]);
            self.commit("notes.md", "of main\n");
            let merge = self.end_by_hand("notes.md", text);
            (format!("{}..{merge}", self.start), merge)
        }

        /// A program that runs `lines` as a merge driver: `$4` is our file, which receives the result, and `$5` theirs.
        fn driver(&self, lines: &str) -> String {
            let file = self.root().join(".git/driver.sh");
            paddock_testkit::exe::write_program(&file, format!("#!/bin/sh\n{lines}\n")).unwrap();
            file.to_str().unwrap().replace('\\', "/")
        }
    }

    /// Runs on every system: git starts a driver through a shell, on Windows its own, and the form that keeps the driver silent holds
    /// there. What the merge commit adds stays in git's answer, and git has nothing to say on its error output.
    #[test]
    fn git_shows_what_a_merge_adds_and_the_driver_is_silent() {
        let s = Sample::new();
        let (range, _) = s.merged_by_hand("typed by hand\n");
        let exe = s.driver(CONFLICT);
        let look = |env: Vec<(String, String)>| {
            let mut call = ToolCall::new("git")
                .args(["log", "-p", "--diff-merges=remerge", &range])
                .cwd(s.root());
            for (key, value) in env {
                call = call.env(key, value);
            }
            call.run(&s.env, &mut Vec::new()).unwrap()
        };
        let loud = look(crate::merge_drivers::config_env(&exe));
        assert!(loud.stderr.contains("1 conflict(s)"), "the control, the driver runs: {loud:?}");
        let silent = look(driver_env(&exe));
        assert!(silent.success && silent.stderr.is_empty(), "{silent:?}");
        assert!(silent.stdout.contains("+typed by hand"), "{silent:?}");
    }

    /// A driver that leaves a conflict says so on its error output. That is its answer and no fault of git.
    #[test]
    fn a_merge_that_was_solved_by_hand_is_read_to_its_end() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let (range, _) = s.merged_by_hand("both lines\n");
        let exe = s.driver(CONFLICT);
        assert_eq!(search_with(s.root(), Part::Commits(&range), &s.env, Some(&exe)), Ok(vec![]));
    }

    /// Whatever becomes of the driver, a value that the merge commit adds is found, or the search says that it did not look.
    #[test]
    fn a_value_in_a_merge_is_never_missed_because_of_its_driver() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let (range, merge) = s.merged_by_hand(&planted());
        let look = |exe: &str| search_with(s.root(), Part::Commits(&range), &s.env, Some(exe));
        let found = look(&s.driver(CONFLICT)).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(merge.starts_with(&found[0].commit), "{found:?} {merge}");
        for (what, lines) in [
            ("ends well without a word", "exit 0"),
            ("half a result, then an error", "printf 'of ma' > \"$4\"; echo half >&2; exit 1"),
            ("an empty result, then an error", ": > \"$4\"; exit 2"),
            ("no result at all", "rm \"$4\"; exit 1"),
            ("ends as by a signal", "kill -9 $$"),
            ("an exit above 128", "exit 200"),
            ("talks on its standard output", "echo 'took ours'; exit 0"),
        ] {
            let looked = look(&s.driver(lines));
            eprintln!("{what}: {looked:?}");
            assert_ne!(looked, Ok(vec![]), "{what}");
        }
        let gone = s.root().join("no-such-program");
        let looked = look(gone.to_str().unwrap());
        eprintln!("cannot start: {looked:?}");
        assert_ne!(looked, Ok(vec![]), "cannot start");
    }

    /// git's own words still stop the search: here a version of a file is missing.
    #[test]
    fn a_fault_of_git_itself_has_not_looked() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let (range, merge) = s.merged_by_hand("both lines\n");
        let exe = s.driver(CONFLICT);
        let blob = s.git(&["rev-parse", &format!("{merge}:notes.md")]);
        std::fs::remove_file(s.root().join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
        let looked = search_with(s.root(), Part::Commits(&range), &s.env, Some(&exe));
        assert!(looked.as_ref().is_err_and(|why| why.contains(&blob)), "{looked:?}");
    }

    /// gitleaks calls it clean when its git dies without a word, before the first commit or behind some of them.
    #[cfg(unix)]
    #[test]
    fn a_git_that_dies_without_a_word_has_not_looked() {
        let mut s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let tip = s.commit("a.txt", "nothing here\n");
        let range = format!("{}..{tip}", s.start);
        let bin = s.root().join(".git/bin");
        std::fs::create_dir(&bin).unwrap();
        let path = s.env["PATH"].clone();
        s.env.insert("PATH".into(), format!("{}:{path}", bin.display()));
        for (what, end, clean) in [
            ("the control: it goes on", "", true),
            ("before the first commit", "kill -9 $$", false),
            (
                "behind some of them",
                "GIT_TRACE2_EVENT=0 git \"$@\" | head -c 60; kill -9 $$",
                false,
            ),
        ] {
            // The real one stands behind this folder on the path.
            let lines = format!("#!/bin/sh\nPATH=${{PATH#*:}}\ncase \" $* \" in *' log '*) {end}\n;; esac\nexec git \"$@\"\n");
            paddock_testkit::exe::write_program(bin.join("git"), lines).unwrap();
            let looked = search(s.root(), Part::Commits(&range), &s.env);
            assert_eq!(looked.is_ok(), clean, "{what}: {looked:?}");
        }
    }

    #[test]
    fn git_has_read_a_range_when_it_wrote_its_own_good_end() {
        let start = |sid: &str, argv: &str| format!(r#"{{"event":"start","sid":"{sid}","argv":["git","-C",".",{argv}]}}"#);
        let exit = |sid: &str, code: i32| format!(r#"{{"event":"exit","sid":"{sid}","code":{code}}}"#);
        let (log, other) = (start("a", r#""log","-p""#), start("b", r#""ls-remote""#));
        for (lines, read) in [
            (vec![log.clone(), exit("a", 0), other.clone(), exit("b", 128)], true),
            (vec![log.clone(), other.clone(), exit("b", 0)], false),
            (vec![log.clone(), exit("a", 128)], false),
            (vec![other, exit("b", 0)], false),
            (vec![log, "no json".into()], false),
            (vec![], false),
        ] {
            let judged = git_ended(&lines.join("\n"));
            assert_eq!(judged.is_ok(), read, "{lines:?}: {judged:?}");
        }
    }

    /// Nothing found among some commits and no commits at all are two answers.
    #[test]
    fn a_clean_answer_says_how_many_commits_it_looked_at() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let one = s.commit("a.txt", "nothing here\n");
        s.git(&["commit", "-q", "--allow-empty", "-m", "no change"]);
        for (range, said) in [
            (format!("{}..HEAD", s.start), "(2 commits)"),
            (format!("{one}..{one}"), "(0 commits)"),
        ] {
            let text = report(s.root(), false, Some(&range), &s.env).unwrap().text;
            assert!(text.contains(said), "{text}");
        }
    }

    /// Another version than CI's is not the check: the machine has not looked, and says where the right one belongs.
    #[cfg(unix)]
    #[test]
    fn another_version_of_the_program_has_not_looked() {
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("gitleaks");
        std::fs::write(&fake, "#!/bin/sh\necho 8.0.0\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let env = HashMap::from([
            ("PATH".to_string(), format!("{}:/bin:/usr/bin", d.path().display())),
            (
                crate::places::DEV_TARGETS_ENV.to_string(),
                d.path().join("dt").display().to_string(),
            ),
        ]);
        let look = |version: &str| program(d.path(), version, &env, &mut Vec::new());
        assert_eq!(look("8.0.0"), Ok("gitleaks".to_string()), "the control: that version is taken");
        let why = look("8.30.1").unwrap_err();
        assert!(why.contains("no gitleaks 8.30.1") && why.contains("tools-local"), "{why}");
    }

    /// Anything on the error output is a search that did not read everything, whatever its end and report say.
    #[test]
    fn a_word_on_the_error_output_is_not_looked() {
        for (success, report) in [(true, "[]"), (false, ONE)] {
            let mut said = ran(success, "exit").unwrap();
            said.stderr = "ERR stderr is not empty\n".into();
            let judged = judge(&Ok(said), Some(report));
            assert!(judged.as_ref().is_err_and(|why| why.contains("stderr is not empty")), "{judged:?}");
        }
    }

    /// The control of CI's job passes with the pinned program.
    #[test]
    fn the_control_finds_what_it_planted() {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if let Some(why) = Sample::new().without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        assert_eq!(control(&real, &paddock_env::vars().collect()), Ok(()));
    }

    /// CI's job searches with this command, and the version it fetches is the one read here.
    #[test]
    fn the_action_pins_the_version_and_searches_with_this_command() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let action = std::fs::read_to_string(root.join(ACTION)).unwrap();
        assert!(pinned(&action).unwrap().split('.').count() == 3);
        assert!(
            action.contains("./dev check secrets --control --tree --range origin/main..HEAD\n"),
            "the one search"
        );
        assert!(!action.contains("--log-opts"), "no second copy of the search");
        assert!(OPTIONS.contains(&"--redact=100"), "a secret value never reaches a log");
        assert_eq!(pinned("x\n"), None);
    }
}
