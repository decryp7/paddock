//! `./dev check secrets` (roadmap 703): the one search for secrets with gitleaks, for a push and for CI's gitleaks job (ER-62).
//! `.gitea/actions/gitleaks/action.yml` owns the version: the action fetches that release, this command reads the version from it, and a
//! machine without it has not looked (exit 6); nothing is downloaded here.
//!
//! gitleaks is only ever given commits, because it reads those whole: the files of a tree, and texts from elsewhere, are put into one first.
//!
//! CI and a push search the branch's commits, also what a merge commit adds itself, and the finished files: CI all of them, a push those that its
//! commits changed. Two commits can each add a half that only the finished file shows whole (landing run 15924, roadmap 2170).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{Ran, ToolCall};
use paddock_cli::{CliError, Exit, Report};
// It names the file for what the merge drivers say. In a variable, the path needs no quoting for any shell.
use paddock_ci_config::settings::PADDOCK_MERGE_DRIVER_LOG;
use paddock_run::mask::Secrets;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

mod control;
pub use control::control;

/// The action that names the version.
pub const ACTION: &str = ".gitea/actions/gitleaks/action.yml";
/// The rules of a repository, which each search is given.
const RULES: &str = ".gitleaks.toml";
/// The options of each search. With `-l warn` the program writes to its error output what it did not read, beside what went wrong;
/// with `-l error` it leaves out a file for its rights without a word.
pub const OPTIONS: &[&str] = &[
    "--redact=100",
    "--no-banner",
    "--no-color",
    "--exit-code",
    "1",
    "-l",
    "warn",
    "-f",
    "json",
    // Who writes a line is not who decides about an exception.
    "--ignore-gitleaks-allow",
];

/// How git shows the commits to gitleaks, whatever the settings of the user and of the clone say.
///
/// - `remerge`: what a merge commit holds beyond git's own merge of its parents, which a plain log never shows.
/// - `--text`: what git takes for binary (a zero byte, `.gitattributes`, a large file) is shown too.
/// - `--no-color`: with colours gitleaks understands no line and calls every commit clean.
/// - `--no-textconv`: the file itself, not what another program makes of it.
/// - `--no-renames`: gitleaks leaves out some kinds of files, and a rename shows no lines.
/// - `--root`: the lines of a commit without a parent.
/// - `--format`, `--date`: gitleaks reads the commit's lines in git's own form only; in another one a finding loses its commit.
/// - `--default-prefix`: without `a/` and `b/` gitleaks takes the first folder off the path, and an allow entry names the whole path.
///
/// Known gap: for a file that had a conflict gitleaks names `b/<path>`, so no entry of `.gitleaks.toml` allows a test value there. The way
/// out is `^(b/)?` in that entry, which is the user's to decide. `--no-prefix` is none: it spoils the paths of all other files.
const SHOWN: &str =
    "--diff-merges=remerge --text --no-color --no-textconv --no-renames --root --format=medium --date=default --default-prefix";

/// The objects that a push sends, not what `git replace` shows in their place: an option of git, and the same for the git of gitleaks.
const REAL: &str = "--no-replace-objects";
const REAL_ENV: (&str, &str) = ("GIT_NO_REPLACE_OBJECTS", "1");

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

/// What stands for the commit of a finding that is in the files of now.
const IN_THE_TREE: &str = "none, in the tree";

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
                _ => IN_THE_TREE.to_string(),
            },
        })
        .collect())
}

/// Which finished files are searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    /// None, only commits.
    No,
    /// Those that the commits of the range changed.
    Changed,
    /// Every one: of the range's last commit, or of the commit that is checked out.
    All,
}

/// What is searched.
#[derive(Debug, Clone, Copy)]
pub enum Part<'a> {
    /// The commits `<base>..<tip>`.
    Commits(&'a str),
    /// The one commit of this repository of our own ([`in_one_commit`]).
    Own(&'a Path),
}

/// What one search came to. gitleaks ends with 0 when it found nothing and with 1 when it did; anything else, an end that its report does
/// not match, or anything on its error output has not looked: where git fails or warns, gitleaks stops reading and still ends well with an
/// empty report, and a file that it may not read it only names there. The one line that is no fault is its count of the findings.
pub fn judge(ran: &Result<Ran, String>, report: Result<String, String>) -> Result<Vec<Found>, String> {
    if let Ok(said) = ran.as_ref().map(|r| r.stderr.trim())
        && let Some(line) = said.lines().find(|l| !counts_findings(l))
    {
        return Err(format!("gitleaks did not read all of it: {line}"));
    }
    match (crate::ci_tool::probe_failure("gitleaks", ran), report.and_then(|r| parse(&r))) {
        (Some(_), Ok(found)) if !found.is_empty() => Ok(found),
        (Some(why), Ok(_)) => Err(format!("{why}; its report names nothing")),
        (Some(why), Err(report)) => Err(format!("{why}; its report could not be read: {report}")),
        (None, Ok(found)) if found.is_empty() => Ok(found),
        (None, Ok(_)) => Err("gitleaks ended well, but its report names findings".into()),
        (None, Err(report)) => Err(format!("gitleaks ended well without a report that can be read: {report}")),
    }
}

/// Whether `line` is `<time> WRN leaks found: <n>`, which gitleaks writes beside a report with findings.
fn counts_findings(line: &str) -> bool {
    line.split_once(" WRN leaks found: ")
        .is_some_and(|(_, n)| n.trim().parse::<u64>().is_ok())
}

/// Whether the `git log` that gitleaks read from came to its own good end, by the events that git writes about itself (`GIT_TRACE2_EVENT`,
/// <https://git-scm.com/docs/api-trace2>). gitleaks says nothing about a git that died, and an empty answer looks clean. Its count of commits
/// does not tell either: it leaves out those without a change of text.
fn git_ended(events: &str) -> Result<(), String> {
    // conformance: dropped-error — a line that was cut off counts as not there: without a start or an end the answer is "not read"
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
    let mut answers = Vec::new();
    let mut kept = None;
    // The kept one is looked for only when the first is not it: a CI job has the first and no kept folder, and says so in a warning.
    let of_the_path = std::iter::once("gitleaks".to_string());
    let beside = std::iter::once_with(|| {
        kept = crate::places::local_tool(root, &get, "gitleaks", version).map(|p| p.to_string_lossy().into_owned());
        kept.clone()
    });
    for tool in of_the_path.chain(beside.flatten()) {
        // per-item: at most two programs.
        let ran = ToolCall::new(&tool).args(["version"]).cwd(root).run(env, log);
        match ran {
            Ok(r) if r.success && r.stdout.as_deref().map(str::trim) == Ok(version) => return Ok(tool),
            Ok(r) => answers.push(format!(
                "{tool} answered {:?} ({})",
                r.stdout.unwrap_or_else(|cut| cut).trim(),
                r.how
            )),
            Err(e) => answers.push(format!("{tool}: {e}")),
        }
    }
    Err(format!(
        "no gitleaks {version} on this machine (looked on the PATH and at {}; {})",
        kept.unwrap_or_else(|| "no kept folder: the dev-targets folder is not known".into()),
        answers.join("; ")
    ))
}

/// Whether git can show all of `range`. In two cases it leaves something out and still ends well.
fn shown_whole(root: &Path, range: &str) -> Result<(), String> {
    let git = crate::worktree::git::git_at(root);
    let ask = |args: &[&str]| git.text(args).map_err(|e| format!("the commits {range} could not be read: {e}"));
    if git
        .is_shallow()
        .map_err(|why| format!("the commits {range} could not be read: {why}"))?
    {
        return Err("this clone is shallow, so commits are missing in it: get them with `git fetch --unshallow`".into());
    }
    match ask(&[REAL, "rev-list", "--min-parents=3", range])?.lines().next() {
        Some(merge) => Err(format!(
            "git does not show what the merge {merge:.10} adds itself, because it has more than two parents: merge two branches at a time"
        )),
        None => Ok(()),
    }
}

/// Searches `part` of the repository at `root`. `words` gets what the merge drivers said, also where the search did not look.
///
/// `drivers` is the program of the merge drivers. git makes each merge again to show what the merge commit adds, and starts
/// them for it. The ones a checkout is set to go through its `./dev`, which first builds a tool that is not there and says so on the error
/// output: gitleaks takes that for a fault of git and stops reading.
fn search(
    root: &Path,
    part: Part<'_>,
    env: &HashMap<String, String>,
    drivers: Option<&str>,
    words: &mut Vec<String>,
) -> Result<Vec<Found>, String> {
    let (place, range) = match part {
        Part::Commits(range) => (root, range),
        Part::Own(own) => (own, "HEAD"),
    };
    if let Part::Commits(range) = part {
        shown_whole(root, range)?;
        no_ignore_file(root, tip_of(range))?;
    }
    let action = std::fs::read_to_string(root.join(ACTION)).map_err(|e| format!("{ACTION} could not be read: {e}"))?;
    let version = pinned(&action).ok_or_else(|| format!("{ACTION} names no VERSION="))?;
    let mut log = Vec::new();
    let tool = program(root, version, env, &mut log)?;
    let dir = tempfile::tempdir().map_err(|e| format!("no folder for the report: {e}"))?;
    let report = dir.path().join("report.json");
    let events = dir.path().join("git-events.json");
    let mut call = ToolCall::new(tool)
        .env("GIT_TRACE2_EVENT", events.to_string_lossy())
        .env(REAL_ENV.0, REAL_ENV.1);
    let driver_log = dir.path().join("drivers.log");
    std::fs::write(&driver_log, "").map_err(|e| format!("no file for what the merge drivers say: {e}"))?;
    for (key, value) in drivers.map(|exe| driver_env(exe, &driver_log)).unwrap_or_default() {
        call = call.env(key, value);
    }
    let ran = call
        .args(["git", "."])
        .args(["--config".to_string(), root.join(RULES).to_string_lossy().into_owned()])
        .args(OPTIONS.iter().copied())
        .args(["-r".to_string(), report.to_string_lossy().into_owned()])
        .args([format!("--log-opts={SHOWN} {range}")])
        .cwd(place)
        .run(env, &mut log);
    let said = std::fs::read(&driver_log).map_err(|e| format!("what the merge drivers said could not be read: {e}"))?;
    // What this process knows too: the merge drivers see it, and `env` holds no value that is not Unicode.
    let secrets = Secrets::of(std::env::vars_os().chain(env.iter().map(|(k, v)| (k.into(), v.into()))));
    let (lines, whole) = driver_words(&String::from_utf8_lossy(&said), &secrets);
    words.extend(lines);
    let mut found = judge(&ran, std::fs::read_to_string(&report).map_err(|e| e.to_string()))?;
    let whole = whole.and_then(|()| {
        std::fs::read_to_string(&events)
            .map_err(|e| format!("what git wrote about its own end could not be read: {e}"))
            .and_then(|events| git_ended(&events))
    });
    if let Part::Own(_) = part {
        // Our own commit is nowhere else, so nobody could look it up.
        found.iter_mut().for_each(|f| f.commit = IN_THE_TREE.into());
    }
    match whole {
        Err(why) if found.is_empty() => return Err(why),
        Err(why) => words.push(format!("::warning::check secrets: there may be more than these findings: {why}")),
        Ok(()) => {}
    }
    Ok(found)
}

/// The findings in one commit without a parent, made from `files` (lines of `git fast-import`) in a repository of our own. The commits are the one
/// way in: gitleaks reads each of their lines, whatever a file is called and however it begins.
///
/// The repository lies in a temporary folder, reads the objects of the one at `objects` too and writes none there (ER-14). The folder goes at
/// the end, also after an error or a stop (Ctrl+C, SIGTERM).
fn in_one_commit(root: &Path, files: &[u8], objects: Option<&str>, env: &HashMap<String, String>) -> Result<Vec<Found>, String> {
    in_a_folder(|own| {
        let failed = |e: String| format!("the commit that is searched could not be made: {e}");
        crate::worktree::git::git_at(own)
            .text(&["init", "-q", "-b", "main", "--template="])
            .map_err(|e| failed(e.to_string()))?;
        if let Some(objects) = objects {
            let info = own.join(".git/objects/info");
            std::fs::create_dir_all(&info).map_err(|e| failed(e.to_string()))?;
            std::fs::write(info.join("alternates"), format!("{objects}\n")).map_err(|e| failed(e.to_string()))?;
        }
        let commit = b"commit refs/heads/main\ncommitter search <search@example.invalid> 0 +0000\ndata 0\n";
        let made = ToolCall::new("git")
            .args(["fast-import", "--quiet"])
            .input([commit, files, b"\n"].concat())
            .cwd(own)
            .run(env, &mut Vec::new());
        if let Some(why) = crate::ci_tool::probe_failure("git fast-import", &made) {
            return Err(failed(why));
        }
        search(root, Part::Own(own), env, None, &mut Vec::new())
    })
}

/// Runs `look` with a temporary folder that is gone afterwards, also when a stop came meanwhile. The error is then the stop.
fn in_a_folder<T>(look: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    crate::stop_signals::while_heard(|stop| {
        let dir = tempfile::tempdir().map_err(|e| format!("no folder for the search: {e}"))?;
        let looked = look(dir.path());
        dir.close()
            .map_err(|e| format!("the folder of the search could not be removed: {e}"))?;
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("the search was stopped before its end".into());
        }
        looked
    })
}

/// The last commit of `<base>..<tip>`; as for git, no tip is `HEAD`.
fn tip_of(range: &str) -> &str {
    range.rsplit("..").next().filter(|tip| !tip.is_empty()).unwrap_or("HEAD")
}

/// The two ends of `<base>..<tip>`, for whoever compares them. A lone commit is no range: it would be both ends, and nothing would differ.
fn ends_of(range: &str) -> Result<(&str, &str), CliError> {
    match range.split_once("..") {
        Some((base, tip)) if !base.is_empty() && !tip.starts_with('.') => Ok((base, tip_of(range))),
        _ => Err(CliError::usage(format!("`{range}` is no range; write <base>..<tip>."))),
    }
}

/// What a search of finished files found, and in how many of them it looked.
#[derive(Debug, PartialEq, Eq)]
struct Looked {
    found: Vec<Found>,
    files: usize,
    /// Every file of the commit, not only those that changed.
    all: bool,
}

/// The findings in the files of the commit `tip` of the repository at `root`.
fn in_tree(root: &Path, tip: &str, env: &HashMap<String, String>) -> Result<Looked, String> {
    no_ignore_file(root, tip)?;
    let tree = ask(root, &[REAL, "rev-parse", "--verify", &format!("{tip}^{{tree}}")])?;
    let names = ask(root, &[REAL, "ls-tree", "-r", "-z", "--name-only", tree.trim()])?;
    Ok(Looked {
        found: in_files(root, &format!("M 040000 {} \n", tree.trim()), env)?,
        files: names.split_terminator('\0').count(),
        all: true,
    })
}

/// The findings in the files that differ between `base` and `tip`, each whole, as `tip` holds it. All files instead where the range changes the rules
/// or the version of gitleaks: they decide about every file.
fn in_changed(root: &Path, (base, tip): (&str, &str), env: &HashMap<String, String>) -> Result<Looked, String> {
    no_ignore_file(root, tip)?;
    let changes = ask(root, &[REAL, "diff-tree", "-r", "-z", "--no-renames", "--diff-filter=d", base, tip])?;
    // `:<old mode> <new mode> <old id> <new id> <status>`, then the path.
    let mut words = changes.split_terminator('\0');
    let (mut files, mut count) = (String::new(), 0);
    while let Some(change) = words.next() {
        let of = change.split(' ').collect::<Vec<_>>();
        let (&[_, mode, _, id, _], Some(path)) = (of.as_slice(), words.next()) else {
            return Err(format!(
                "git names the changed files of {base}..{tip} in a form that is not known: {change:?}"
            ));
        };
        if [RULES, ACTION].contains(&path) {
            return in_tree(root, tip, env);
        }
        let path = path.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
        files.push_str(&format!("M {mode} {id} \"{path}\"\n"));
        count += 1;
    }
    Ok(Looked {
        found: if count == 0 { Vec::new() } else { in_files(root, &files, env)? },
        files: count,
        all: false,
    })
}

fn ask(root: &Path, args: &[&str]) -> Result<String, String> {
    let said = crate::worktree::git::git_at(root).text(args);
    said.map_err(|e| format!("the files could not be read: {e}"))
}

/// The findings in `files`, lines of `git fast-import` that name objects of the repository at `root`.
fn in_files(root: &Path, files: &str, env: &HashMap<String, String>) -> Result<Vec<Found>, String> {
    let objects = ask(root, &["rev-parse", "--path-format=absolute", "--git-path", "objects"])?;
    in_one_commit(root, files.as_bytes(), Some(objects.trim_end_matches(['\r', '\n'])), env)
}

/// The findings in `texts` (a name and its text each), by the rules and with the gitleaks of the repository at `root`: the same as for a push and
/// for CI. `file` of a finding is the name of its text.
///
/// Behind each text stands a planted value: a text whose planted value is not found was not read to its end, and nobody knows what it holds.
pub fn in_texts(root: &Path, texts: &[(String, String)], env: &HashMap<String, String>) -> Result<Vec<Found>, String> {
    let mut files = Vec::new();
    for (n, (_, text)) in texts.iter().enumerate() {
        // Numbers as names: gitleaks leaves out some names, and none of them is a number.
        let text = format!("{text}\n{}", control::planted());
        files.extend(format!("M 100644 inline {n}\ndata {}\n{text}\n", text.len()).into_bytes());
    }
    // The line of the planted value, counted from 1.
    let planted_at = |text: &str| text.matches('\n').count() as u64 + 2;
    let mut read = vec![false; texts.len()];
    let mut found = Vec::new();
    for mut f in in_one_commit(root, &files, None, env)? {
        let of = f.file.parse::<usize>().ok().and_then(|n| Some((n, texts.get(n)?)));
        let (n, (name, text)) = of.ok_or_else(|| format!("gitleaks names a finding in {:?}, which is none of the texts", f.file))?;
        if f.line >= planted_at(text) {
            read[n] = true;
            continue;
        }
        f.file.clone_from(name);
        found.push(f);
    }
    let unread = texts.iter().zip(&read).find(|(_, read)| !**read);
    match unread {
        Some(((name, _), _)) => Err(format!("gitleaks did not find the value that was planted at the end of {name}")),
        None => Ok(found),
    }
}

/// The file in which gitleaks looks for findings to leave out.
const IGNORE_FILE: &str = ".gitleaksignore";

/// `Ok` when neither the checkout at `root` nor the commit `tip` has a [`IGNORE_FILE`]: an exception stands in the rules, where it is reviewed.
fn no_ignore_file(root: &Path, tip: &str) -> Result<(), String> {
    let refused = |file: &str| {
        Err(format!(
            "{file} would hide findings from the search. Remove that file; build a test value from parts, or ask the user for an entry in {RULES}"
        ))
    };
    match std::fs::symlink_metadata(root.join(IGNORE_FILE)) {
        Ok(_) => return refused(IGNORE_FILE),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("whether there is a {IGNORE_FILE} is not known: {e}")),
    }
    let names = crate::worktree::git::git_at(root)
        .text(&[REAL, "ls-tree", "-r", "-z", "--name-only", "--full-tree", tip])
        .map_err(|e| format!("the files of {tip} could not be read: {e}"))?;
    match names.split('\0').find(|name| name.rsplit('/').next() == Some(IGNORE_FILE)) {
        Some(file) => refused(file),
        None => Ok(()),
    }
}

/// How many commits `range` has.
fn commits(root: &Path, range: &str) -> Result<String, String> {
    let count = crate::worktree::git::git_at(root).text(&[REAL, "rev-list", "--count", range]);
    count
        .map(|n| n.trim().to_string())
        .map_err(|e| format!("the commits {range} could not be counted: {e}"))
}

/// What begins the lines before and behind the words of one run of a driver: its name and file, and its exit code.
const DRIVER_START: &str = "== driver-start ";
const DRIVER_END: &str = "== driver-end ";

/// The merge drivers of the program `exe`, for the git that gitleaks starts. gitleaks stops reading at any word it gets from git, and a driver
/// that leaves a conflict says so; so what a driver says goes into the file `log`, with its name, the file it merges and its exit code, and
/// [`driver_words`] says it after the search. What git and gitleaks say themselves still arrives.
///
/// Every failure of a driver is a plain conflict for git, and the merge is shown with more lines, not fewer. An exit above 128 would crash git
/// (a segmentation fault in 2.98) before it shows one commit, and gitleaks calls the empty answer clean.
fn driver_env(exe: &str, log: &Path) -> Vec<(String, String)> {
    let log_var = PADDOCK_MERGE_DRIVER_LOG.name;
    let mut env = crate::merge_drivers::config_env(exe);
    for (key, value) in &mut env {
        let number = key.strip_prefix("GIT_CONFIG_VALUE_").and_then(|n| n.parse::<usize>().ok());
        let Some(driver) = number.and_then(|n| crate::merge_drivers::DRIVERS.get(n)) else {
            continue; // Not the value of a driver: a key, or how many there are.
        };
        // git starts it through a shell on every system. Where the file cannot be written, that shell says so to git, and the search stops.
        *value = format!(
            "echo '{DRIVER_START}{}' %P >>\"${log_var}\"; {{ {value}; }} >>\"${log_var}\" 2>&1; code=$?; echo '{DRIVER_END}'$code >>\"${log_var}\"; [ $code = 0 ] || exit 1",
            driver.name
        );
    }
    env.push((log_var.into(), log.to_string_lossy().into_owned()));
    env
}

/// What the merge drivers said, by the file they wrote: a line for the log where one worked or left a conflict, a warning where one did not
/// work. The error is a driver that was stopped before its end: nobody knows what git showed then. Its words stand in the lines.
fn driver_words(log: &str, secrets: &Secrets) -> (Vec<String>, Result<(), String>) {
    let first = |said: &[&str]| {
        let line = said.iter().find(|l| !l.trim().is_empty()).copied().unwrap_or("it said nothing");
        secrets.hide(line).chars().take(300).collect::<String>()
    };
    let mut out = Vec::new();
    let mut running: Option<&str> = None;
    let mut said: Vec<&str> = Vec::new();
    let stopped = |out: &mut Vec<String>, run: &str, said: &[&str]| {
        out.push(format!(
            "::warning::check secrets: the merge driver {run} was stopped before its end: {}",
            first(said)
        ));
        Err("a merge driver was stopped before its end".to_string())
    };
    for line in log.lines() {
        if let Some(run) = line.strip_prefix(DRIVER_START) {
            if let Some(before) = running.replace(run) {
                let whole = stopped(&mut out, before, &said);
                return (out, whole);
            }
        } else if let Some(code) = line.strip_prefix(DRIVER_END) {
            let run = running.take().unwrap_or("without a name");
            match (code, said.is_empty()) {
                ("0", true) => {}
                ("0", false) | ("1", false) => out.push(format!("gitleaks: merge driver {run}, exit {code}: {}", first(&said))),
                _ => out.push(format!(
                    "::warning::check secrets: the merge driver {run} did not work (exit {code}): {}. For git that is a conflict: it shows more of that merge, not less. Next: see all it says with `git log -p --diff-merges=remerge <range> -- <file>` and fix the cause",
                    first(&said)
                )),
            }
            said.clear();
        } else {
            said.push(line);
        }
    }
    let whole = running.map_or(Ok(()), |run| stopped(&mut out, run, &said));
    (out, whole)
}

/// `./dev check secrets [--control] [--tree | --changed-files] [--range <base>..<tip>]`.
pub fn command(root: Option<PathBuf>, files: Files, range: Option<&str>, with_control: bool) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    if files != Files::All && range.is_none() {
        return Err(CliError::new(
            Exit::Usage,
            "check secrets: nothing to search. Next: give --tree, --range <base>..<tip> or both (then --changed-files reads the files of the range whole)",
        ));
    }
    let env: HashMap<String, String> = paddock_env::vars().collect();
    let did = with_control.then(|| control(&root, &env)).transpose().map_err(not_measured)?;
    let mut ran = report(&root, files, range, &env)?;
    if let Some(did) = did {
        ran.text = format!("{did}\n{}", ran.text);
    }
    Ok(ran)
}

fn not_measured(why: String) -> CliError {
    CliError::new(
        Exit::NotMeasured,
        format!(
            "check secrets: not measured: {why}. Next: a missing program: put the gitleaks release that {ACTION} pins there (check its SHA-256; it is never downloaded here); else read the message"
        ),
    )
}

/// The search of the finished files, of `range` or of both, with the exit that says what it came to.
fn report(root: &Path, files: Files, range: Option<&str>, env: &HashMap<String, String>) -> Result<Report, CliError> {
    report_with(root, files, range, env, crate::git::driver_exe().as_deref())
}

fn report_with(
    root: &Path,
    files: Files,
    range: Option<&str>,
    env: &HashMap<String, String>,
    drivers: Option<&str>,
) -> Result<Report, CliError> {
    let (mut found, mut words, mut unread) = (Vec::new(), Vec::new(), Vec::new());
    let of_files = match (files, range) {
        (Files::All, _) => Some(in_tree(root, range.map_or("HEAD", tip_of), env)),
        (Files::Changed, Some(range)) => Some(in_changed(root, ends_of(range)?, env)),
        (Files::Changed, None) | (Files::No, _) => None,
    };
    let looked = of_files.as_ref().and_then(|l| l.as_ref().ok()).map(|l| (l.files, l.all));
    let of_files = of_files.map(|looked| looked.map(|l| l.found));
    let of_range = range.map(|range| search(root, Part::Commits(range), env, drivers, &mut words));
    for looked in of_files.into_iter().chain(of_range) {
        match looked {
            Ok(there) => found.extend(there),
            Err(why) => unread.push(why),
        }
    }
    if found.is_empty() && !unread.is_empty() {
        return Err(not_measured([unread, words].concat().join("; ")));
    }
    let with_words = |last: String| words.iter().cloned().chain([last]).collect::<Vec<_>>().join("\n");
    let rows: Vec<Value> = found
        .iter()
        .map(|f| json!({ "file": f.file, "line": f.line, "rule": f.rule, "commit": f.commit }))
        .collect();
    let json = json!({ "tree": files == Files::All, "changedFiles": files == Files::Changed, "files": looked.map(|(files, _)| files), "range": range, "found": rows, "notMeasured": unread });
    if found.is_empty() {
        let mut what: Vec<String> = match (files, looked) {
            (_, None) => vec![],
            (Files::All, Some((n, _))) => vec![format!("the {n} files of the tree")],
            (_, Some((n, true))) => vec![format!("all {n} finished files (the range changes the rules)")],
            (_, Some((n, false))) => vec![format!("{n} finished files that they changed")],
        };
        if let Some(range) = range {
            what.push(format!(
                "the commits {range} ({} commits)",
                commits(root, range).map_err(not_measured)?
            ));
        }
        return Ok(Report::new(
            json,
            with_words(format!("gitleaks: nothing in {}", what.join(" and "))),
        ));
    }
    let lines: Vec<String> = found
        .iter()
        .map(|f| {
            format!(
                "::error file={},line={}::gitleaks rule {} (commit {}). A real secret: stop, tell the owner, who revokes it first. A test value: build it from parts, also in the commit that brought it",
                f.file, f.line, f.rule, f.commit
            )
        })
        // What was found is said at once, also where the other half of the search did not look.
        .chain(unread.iter().map(|why| format!("::error::check secrets: not measured: {why}")))
        .collect();
    Ok(Report::new(json, with_words(lines.join("\n"))).with_exit(Exit::Findings))
}

#[cfg(test)]
mod tests {
    use super::control::{planted, planted_value};
    use super::*;

    fn ran(success: bool, how: &str) -> Result<Ran, String> {
        Ok(Ran {
            success,
            code: None,
            how: how.into(),
            gave_up: false,
            stdout: Ok(String::new()),
            stderr: String::new(),
        })
    }

    const ONE: &str = r#"[{"File":"a.rs","StartLine":3,"RuleID":"jwt","Commit":"0123456789abcdef","Secret":"REDACTED"}]"#;

    #[test]
    fn only_an_end_that_its_report_matches_has_looked() {
        assert_eq!(judge(&ran(true, "exit 0"), Ok("[]".into())), Ok(vec![]));
        let found = judge(&ran(false, "exit 1"), Ok(ONE.into())).unwrap();
        assert_eq!((found[0].line, found[0].commit.as_str()), (3, "0123456789"));
        for (end, report) in [
            (ran(true, "exit 0"), Err("no such file")),
            (ran(true, "exit 0"), Ok("no json")),
            (ran(true, "exit 0"), Ok(ONE)),
            (ran(false, "exit 1"), Err("no such file")),
            (ran(false, "exit 1"), Ok("[]")),
            (Err("no such file".into()), Err("no such file")),
        ] {
            let report = report.map(str::to_string).map_err(str::to_string);
            assert!(judge(&end, report.clone()).is_err(), "{end:?} {report:?}");
        }
    }

    fn look(s: &Sample, range: &str) -> Result<Vec<Found>, String> {
        search(
            s.root(),
            Part::Commits(range),
            &s.env,
            crate::git::driver_exe().as_deref(),
            &mut Vec::new(),
        )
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
            if let Ok(dt) = crate::places::dev_targets(crate::kept_names::For::Reading("a test hands it to its sample"), &real, &get) {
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
        assert_eq!(look(&s, &format!("{}..{clean}", s.start)), Ok(vec![]));
        let found = look(&s, &format!("{}..{removed}", s.start)).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].file.as_str(), found[0].rule.as_str()), ("token.txt", "gitlab-pat"));
        assert!(added.starts_with(&found[0].commit), "{found:?} {added}");
    }

    /// The texts of the board go out of the repository: they are searched as a push and CI search theirs.
    #[test]
    fn texts_outside_the_repository_are_searched_with_its_program_and_its_rules() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let text = |name: &str, text: String| (name.to_string(), text);
        let allowed = planted().replace('\n', " # gitleaks:allow\n");
        let texts = [
            text("plain.md", "nothing here\n".into()),
            // A name that gitleaks would leave out, and one that leads out of the folder.
            text("picture.svg", format!("one\ntwo\n{}", planted())),
            text("../notes/7.md", allowed),
            text("page-cache.md", format!("SQLite keeps the page cache.\n{}", planted())),
            // Longer than what gitleaks reads at once.
            text("long.md", format!("{}{}", "a line of a long note\n".repeat(20_000), planted())),
            text("own.md", "tide-rule-0815\n".into()),
        ];
        let of = |found: Vec<Found>| -> Vec<(String, u64, String)> {
            let mut of: Vec<_> = found.into_iter().map(|f| (f.file, f.line, f.rule)).collect();
            of.sort();
            of
        };
        let hit = |name: &str, line: u64, rule: &str| (name.to_string(), line, rule.to_string());
        let usual = [
            hit("../notes/7.md", 1, "gitlab-pat"),
            hit("long.md", 20_001, "gitlab-pat"),
            hit("page-cache.md", 2, "gitlab-pat"),
            hit("picture.svg", 3, "gitlab-pat"),
        ];
        assert_eq!(of(in_texts(s.root(), &texts, &s.env).unwrap()), usual);
        assert_eq!(in_texts(s.root(), &texts[..1], &s.env), Ok(vec![]));
        let kinds: Vec<_> = control::like_other_files()
            .into_iter()
            .map(|(name, text)| (name.to_string(), text))
            .collect();
        let mut found: Vec<_> = in_texts(s.root(), &kinds, &s.env).unwrap().into_iter().map(|f| f.file).collect();
        found.sort();
        assert_eq!(found, kinds.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>());

        // A rule of the repository holds for a push and here.
        let rules = "[extend]\nuseDefault = true\n[[rules]]\nid = \"tide\"\nregex = 'tide-rule-[0-9]{4}'\n";
        s.commit(".gitleaks.toml", rules);
        let here = of(in_texts(s.root(), &texts[5..], &s.env).unwrap());
        assert_eq!(here, [hit("own.md", 1, "tide")]);
        let tip = s.commit("own.md", "tide-rule-0815\n");
        assert_eq!(of(look(&s, &format!("{}..{tip}", s.start)).unwrap()), here);
        // Rules that see nothing: that is no clean search.
        s.commit(".gitleaks.toml", "[[rules]]\nid = \"none\"\nregex = 'nowhere-[0-9]{40}'\n");
        assert!(in_texts(s.root(), &texts[..1], &s.env).unwrap_err().contains("planted"));
        // The version is the repository's too.
        let other = std::fs::read_to_string(s.root().join(ACTION)).unwrap();
        let other = other.replace(pinned(&other).unwrap(), "0.0.0");
        s.commit(ACTION, &other);
        assert!(in_texts(s.root(), &texts[..1], &s.env).unwrap_err().contains("no gitleaks 0.0.0"));
    }

    /// The search of the tree reads what is committed, and leaves the repository as it was.
    #[test]
    fn the_tree_is_searched_in_a_repository_of_its_own() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        std::fs::create_dir(s.root().join("folder")).unwrap();
        s.commit(
            "folder/token.txt",
            &format!("one\n{}", planted().replace('\n', " # gitleaks:allow\n")),
        );
        std::fs::write(s.root().join("new.txt"), planted()).unwrap();
        let state = || [&["count-objects", "-v"][..], &["for-each-ref"], &["status", "--short"]].map(|args| s.git(args));
        let before = state();
        let found = in_tree(s.root(), "HEAD", &s.env).unwrap().found;
        let found: Vec<_> = found.iter().map(|f| (f.file.as_str(), f.line, f.commit.as_str())).collect();
        assert_eq!(found, [("folder/token.txt", 2, IN_THE_TREE)]);
        assert_eq!(state(), before);
    }

    /// Landing run 15924: one commit brings the head of a key, a later one its end. Neither shows a whole key, and the finished file does. The
    /// files are those of the range's last commit, also while another one is checked out.
    #[test]
    fn a_value_that_two_commits_make_together_is_found_in_the_finished_file() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let half = format!(
            "{}{}\n{}\n",
            "-----BEGIN ",
            "PRIVATE KEY-----",
            "q7Zk2vXb9Lm4Rt8Wc1Yd5Hf3Jg6Ns0Pa\n".repeat(4)
        );
        s.commit("key.txt", &half);
        let tip = s.commit("key.txt", &format!("{half}{}{}\n", "-----END ", "PRIVATE KEY-----"));
        s.git(&["checkout", "-q", &s.start]);
        let range = format!("{}..{tip}", s.start);
        assert_eq!(look(&s, &range), Ok(vec![]), "the control: no commit alone shows it");
        for files in [Files::Changed, Files::All] {
            let said = report(s.root(), files, Some(&range), &s.env).unwrap();
            assert_eq!(said.exit, Exit::Findings, "{files:?}: {}", said.text);
            assert!(said.text.contains("key.txt") && said.text.contains("private-key"), "{}", said.text);
        }
    }

    /// Only what the range changed is read, whatever its name; a file that is gone at the end is none of it. New rules are asked of every file.
    #[test]
    fn a_push_reads_the_files_that_it_changed_and_all_of_them_when_the_rules_changed() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let names = |range: &str| {
            let found = in_changed(s.root(), ends_of(range).unwrap(), &s.env).unwrap().found;
            let mut names: Vec<_> = found.into_iter().map(|f| f.file).collect();
            names.sort();
            names
        };
        s.commit("gone.txt", &planted());
        let base = s.commit("old.txt", &planted());
        std::fs::create_dir(s.root().join("a folder")).unwrap();
        s.commit("a folder/new ü.txt", &planted());
        std::fs::remove_file(s.root().join("gone.txt")).unwrap();
        let tip = s.commit("b.txt", "nothing here\n");
        assert_eq!(names(&format!("{base}..{tip}")), ["a folder/new ü.txt"]);
        assert_eq!(names(&format!("{tip}..{tip}")), Vec::<String>::new());
        let rules = "# new\n[extend]\nuseDefault = true\n";
        let ruled = s.commit(RULES, rules);
        assert_eq!(names(&format!("{tip}..{ruled}")), ["a folder/new ü.txt", "old.txt"]);
        assert!(
            in_changed(s.root(), ("no-such", "HEAD"), &s.env)
                .unwrap_err()
                .contains("could not be read")
        );
    }

    /// "Nothing found" says how much was looked at, and a range of which nobody can tell the two ends is refused before anything is read.
    #[test]
    fn a_clean_answer_counts_what_was_read_and_a_range_with_one_end_is_refused() {
        let s = Sample::new();
        for no_range in ["HEAD", "..HEAD", "HEAD~1...HEAD"] {
            let refused = report(s.root(), Files::Changed, Some(no_range), &s.env).unwrap_err();
            assert_eq!(refused.exit, Exit::Usage, "{no_range}: {}", refused.message);
            assert!(
                refused.message.contains(no_range) && refused.message.contains("<base>..<tip>"),
                "{}",
                refused.message
            );
        }
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        std::fs::write(s.root().join("b.txt"), "nothing here\n").unwrap();
        s.commit("a.txt", "nothing here\n");
        let said = |files: Files, range: &str| {
            let clean = report(s.root(), files, Some(range), &s.env).unwrap();
            assert_eq!(clean.exit, Exit::Ok, "{}", clean.text);
            clean.text
        };
        let range = format!("{}..", s.start);
        assert!(said(Files::Changed, &range).contains("2 finished files that they changed and the commits"));
        assert!(said(Files::Changed, "HEAD..HEAD").contains("0 finished files that they changed"));
        let tree = s.git(&["ls-files"]).lines().count();
        assert!(said(Files::All, &range).contains(&format!("the {tree} files of the tree and the commits")));
        let ruled = s.commit(RULES, "# new\n[extend]\nuseDefault = true\n");
        assert!(
            said(Files::Changed, &format!("{ruled}~1..{ruled}"))
                .contains(&format!("all {tree} finished files (the range changes the rules)"))
        );
    }

    /// git takes a path with such letters only in quotes. No file system of Windows has them.
    #[cfg(unix)]
    #[test]
    fn a_changed_file_is_read_whatever_letters_its_name_has() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let odd = ["\"quoted\".txt", "back\\slash.txt", "two\nlines.txt"];
        for name in odd {
            s.commit(name, &planted());
        }
        let found = in_changed(s.root(), (&s.start, "HEAD"), &s.env).unwrap().found;
        assert_eq!(found.len(), odd.len(), "{found:?}");
    }

    /// A file that would hide findings: beside the checkout's files, or only in the commit that is searched. Looked for before a gitleaks is.
    #[test]
    fn a_file_that_hides_findings_is_not_measured() {
        let s = Sample::new();
        let range = format!("{}..HEAD", s.start);
        let looked = || [in_tree(s.root(), "HEAD", &s.env).map(|l| l.found), look(&s, &range)].map(|l| l.err().unwrap_or_default());
        s.commit("a.txt", "nothing here\n");
        assert!(looked().iter().all(|why| !why.contains(IGNORE_FILE)), "the control: {:?}", looked());
        let refused = |file: &str| {
            for why in looked() {
                assert!(why.contains(file) && why.contains("Remove that file"), "{why}");
            }
        };
        std::fs::write(s.root().join(IGNORE_FILE), "x\n").unwrap();
        refused(IGNORE_FILE);
        std::fs::remove_file(s.root().join(IGNORE_FILE)).unwrap();
        std::fs::create_dir(s.root().join("sub")).unwrap();
        s.commit("sub/.gitleaksignore", "x\n");
        std::fs::remove_file(s.root().join("sub/.gitleaksignore")).unwrap();
        refused("sub/.gitleaksignore");
    }

    /// The stop goes to this test's own process, which nextest starts for it alone.
    #[cfg(unix)]
    #[test]
    fn a_stopped_search_leaves_no_folder_behind() {
        let mut was = PathBuf::new();
        let looked = in_a_folder(|dir| {
            was = dir.to_path_buf();
            std::fs::write(dir.join("text"), "text").unwrap();
            signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
            Ok(())
        });
        assert_eq!(looked, Err("the search was stopped before its end".into()));
        assert!(
            matches!(paddock_env::there(was.symlink_metadata()), paddock_env::There::No),
            "{was:?}"
        );
    }

    /// git ends a range it cannot read with a message, and gitleaks then ends well with an empty report, having read nothing.
    #[test]
    fn a_range_that_is_not_there_has_not_looked() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let looked = look(&s, "no-such-branch..HEAD");
        assert!(looked.is_err(), "{looked:?}");
    }

    /// git shows neither the commits that a clone does not have nor what a merge of more than two parents adds itself, and ends well. Asked
    /// of git before a gitleaks is looked for, so every system runs this.
    #[test]
    fn a_range_that_git_does_not_show_whole_has_not_looked() {
        let s = Sample::new();
        let tip = s.commit("a.txt", "nothing here\n");
        let range = format!("{}..HEAD", s.start);
        let whole = |range: &str| look(&s, range).err().unwrap_or_default();
        assert!(!whole(&range).contains("shallow"), "the control: {}", whole(&range));
        let shallow = s.root().join(".git/shallow");
        std::fs::write(&shallow, format!("{tip}\n")).unwrap();
        assert!(whole(&range).contains("git fetch --unshallow"), "{}", whole(&range));
        std::fs::remove_file(shallow).unwrap();
        for side in ["one", "two", "three"] {
            s.git(&["checkout", "-q", "-b", side, "main"]);
            s.commit(side, "nothing here\n");
        }
        s.git(&["checkout", "-q", "main"]);
        s.git(&["merge", "-q", "--no-ff", "--no-edit", "one", "two", "three"]);
        let merge = s.git(&["rev-parse", "HEAD"]);
        let why = whole(&range);
        assert!(why.contains(&merge[..10]) && why.contains("two branches at a time"), "{why}");
        assert!(!whole(&format!("{}..{tip}", s.start)).contains("two branches"), "the control");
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
        let found = look(&s, &format!("{}..{merge}", s.start)).unwrap();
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
        paddock_testkit::exe::write_program(&ours, "#!/bin/sh\ncat \"$5\" >> \"$4\"\n").unwrap();
        s.commit(".gitattributes", "notes.md merge=lessons\n");
        let dev = "echo 'dev: building' >&2; cat %B >> %A; true";
        s.git(&["config", "merge.lessons.driver", dev]);
        s.git(&["checkout", "-q", "-b", "side"]);
        s.commit("notes.md", "of the side\n");
        s.git(&["checkout", "-q", "main"]);
        s.commit("notes.md", "of main\n");
        s.git(&["merge", "-q", "--no-edit", "side"]);
        let range = format!("{}..HEAD", s.start);
        let look = |drivers| search(s.root(), Part::Commits(&range), &s.env, drivers, &mut Vec::new());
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
        let log = s.root().join(".git").join("words of the drivers.log");
        let silent = look(driver_env(&exe, &log));
        assert!(silent.success && silent.stderr.is_empty(), "{silent:?}");
        assert!(silent.stdout.as_ref().unwrap().contains("+typed by hand"), "{silent:?}");
        let (said, whole) = driver_words(&std::fs::read_to_string(&log).unwrap(), &Secrets::default());
        assert_eq!(whole, Ok(()));
        assert_eq!(said, ["gitleaks: merge driver lists notes.md, exit 1: lists-driver: 1 conflict(s)"]);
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
        let mut words = Vec::new();
        let looked = search(s.root(), Part::Commits(&range), &s.env, Some(&exe), &mut words);
        assert_eq!(looked, Ok(vec![]));
        assert_eq!(
            words,
            ["gitleaks: merge driver lists notes.md, exit 1: lists-driver: 1 conflict(s)"]
        );
    }

    /// Whatever becomes of the driver, a value that the merge commit adds is found, or the search says that it did not look.
    #[test]
    fn a_value_in_a_merge_is_never_missed_because_of_its_driver() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let (range, merge) = s.merged_by_hand(&planted());
        let look = |exe: &str| {
            let mut words = Vec::new();
            let looked = search(s.root(), Part::Commits(&range), &s.env, Some(exe), &mut words);
            (looked, words.join("\n"))
        };
        for (what, lines, message) in [
            (
                "a conflict",
                CONFLICT,
                "gitleaks: merge driver lists notes.md, exit 1: lists-driver: 1 conflict(s)",
            ),
            ("ends well without a word", "exit 0", ""),
            (
                "half a result, then an error",
                "printf 'of ma' > \"$4\"; echo half >&2; exit 6",
                "did not work (exit 6): half",
            ),
            (
                "an empty result, then an error",
                ": > \"$4\"; exit 2",
                "did not work (exit 2): it said nothing",
            ),
            ("no result at all", "rm \"$4\"; exit 1", "did not work (exit 1): it said nothing"),
            ("ends as by a signal", "kill -9 $$", "did not work (exit 137)"),
            (
                "an exit above 128",
                "echo 'panicked' >&2; exit 200",
                "did not work (exit 200): panicked",
            ),
            ("talks on its standard output", "echo 'took ours'; exit 0", "exit 0: took ours"),
        ] {
            let (looked, words) = look(&s.driver(lines));
            eprintln!("{what}: {looked:?} {words}");
            match looked {
                Ok(found) => {
                    assert_eq!(found.len(), 1, "{what}: {found:?}");
                    assert!(merge.starts_with(&found[0].commit), "{what}: {found:?} {merge}");
                }
                // git misses the file. On macOS it says so; the git of the Linux image and of Windows dies without a word (runs 12671, 12675).
                Err(why) => {
                    let known = ["Could not stat", "died before its end"].iter().any(|k| why.contains(k));
                    assert!(what == "no result at all" && known, "{what}: {why}");
                }
            }
            assert!(words.contains(message) && words.is_empty() == message.is_empty(), "{what}: {words}");
        }
        let gone = s.root().join("no-such-program");
        let (looked, words) = look(gone.to_str().unwrap());
        assert_eq!(looked.map(|f| f.len()), Ok(1), "cannot start");
        assert!(
            words.contains("did not work (exit 127)") && words.contains("no-such-program"),
            "{words}"
        );
    }

    /// The shell of the driver is stopped itself, so no end stands in the file: what git showed of that merge is not known.
    #[test]
    fn a_driver_that_was_stopped_leaves_the_search_not_measured() {
        let secrets = Secrets::default();
        let one = format!("{DRIVER_START}lists a b.md\nhalf\n");
        let stopped = (
            vec!["::warning::check secrets: the merge driver lists a b.md was stopped before its end: half".to_string()],
            Err("a merge driver was stopped before its end".to_string()),
        );
        assert_eq!(driver_words(&one, &secrets), stopped.clone());
        let next = format!("{one}{DRIVER_START}append c.md\n{DRIVER_END}0\n");
        assert_eq!(driver_words(&next, &secrets), stopped);
        let shown = driver_words(&format!("{DRIVER_START}lists a.md\n{}{DRIVER_END}0\n", planted()), &secrets).0;
        assert!(shown.len() == 1 && !shown[0].contains(&planted_value()), "{shown:?}");
    }

    /// The same through the whole search, where the words also stand in the answer that a person gets.
    #[test]
    fn the_answer_says_what_the_drivers_said() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let (range, _) = s.merged_by_hand("both lines\n");
        let answer = |drivers: Option<&str>| report_with(s.root(), Files::No, Some(&range), &s.env, drivers);
        let clean = answer(Some(&s.driver("echo broken >&2; exit 6"))).unwrap();
        assert_eq!(clean.exit, Exit::Ok);
        assert!(
            clean.text.contains("did not work (exit 6): broken") && clean.text.contains("gitleaks: nothing in"),
            "{}",
            clean.text
        );
        let stopped = answer(Some(&s.driver("echo half >&2; kill -9 $PPID"))).unwrap_err();
        assert_eq!(stopped.exit, Exit::NotMeasured, "{}", stopped.message);
        assert!(stopped.message.contains("was stopped before its end: half"), "{}", stopped.message);
        // Where git says nothing about it, the file alone tells: a second start with no end before it.
        let quiet = answer(Some(&s.driver(&format!("echo '{DRIVER_START}lists b.md'")))).unwrap_err();
        assert!(
            quiet.message.contains("not measured: a merge driver was stopped"),
            "{}",
            quiet.message
        );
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
        let looked = search(s.root(), Part::Commits(&range), &s.env, Some(&exe), &mut Vec::new());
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
            let looked = look(&s, &range);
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
        // What `git replace` shows has one commit less; the push sends both.
        s.git(&["replace", "HEAD", &one]);
        for (range, said) in [
            (format!("{}..HEAD", s.start), "(2 commits)"),
            (format!("{one}..{one}"), "(0 commits)"),
        ] {
            let text = report(s.root(), Files::No, Some(&range), &s.env).unwrap().text;
            assert!(text.contains(said), "{text}");
        }
    }

    /// Another version than CI's is not the check: the machine has not looked, and says where the right one belongs.
    #[cfg(unix)]
    #[test]
    fn another_version_of_the_program_has_not_looked() {
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("gitleaks");
        paddock_testkit::exe::write_program(&fake, "#!/bin/sh\necho 8.0.0\n").unwrap();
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
            let judged = judge(&Ok(said), Ok(report.to_string()));
            assert!(judged.as_ref().is_err_and(|why| why.contains("stderr is not empty")), "{judged:?}");
        }
    }

    #[test]
    fn the_count_of_the_findings_is_no_fault_and_every_other_line_is() {
        let judged = |lines: &str| {
            let mut said = ran(false, "exit").unwrap();
            said.stderr = lines.into();
            judge(&Ok(said), Ok(ONE.to_string()))
        };
        assert_eq!(judged("6:12PM WRN leaks found: 1\n").unwrap().len(), 1);
        for other in [
            "6:12PM WRN skipping file: permission denied path=t.txt",
            "6:12PM WRN leaks found: some",
        ] {
            let e = judged(&format!("6:12PM WRN leaks found: 1\n{other}\n")).unwrap_err();
            assert!(e.contains(other), "{e}");
        }
    }

    /// A file that git doesn't have, as in a clone with a blob filter whose server is away, has not been searched, so the tree is not clean.
    #[test]
    fn a_file_that_cannot_be_read_is_not_searched_and_so_not_clean() {
        let s = Sample::new();
        if let Some(why) = s.without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        s.commit("gone.txt", "nothing here\n");
        assert_eq!(
            in_tree(s.root(), "HEAD", &s.env).map(|l| l.found),
            Ok(vec![]),
            "the control: every file can be read"
        );
        let id = s.git(&["rev-parse", "HEAD:gone.txt"]);
        let object = s.root().join(".git/objects").join(&id[..2]).join(&id[2..]);
        // git makes its objects read-only, and Windows removes no such file.
        std::fs::rename(&object, s.root().join(".git/away")).unwrap();
        let why = in_tree(s.root(), "HEAD", &s.env).unwrap_err();
        assert!(why.contains(&id), "{why}");
    }

    /// The control of CI's job passes with the pinned program.
    #[test]
    fn the_control_finds_what_it_planted() {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if let Some(why) = Sample::new().without_the_program() {
            paddock_testkit::not_measured!(&why);
        }
        let did = control(&real, &paddock_env::vars().collect());
        assert!(did.is_ok(), "{did:?}");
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
