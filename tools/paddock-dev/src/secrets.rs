//! `./dev check secrets` (roadmap 703): the commits of a branch searched for secrets before they are pushed, with the program, the version and
//! the settings of CI's gitleaks job. `.gitea/actions/gitleaks/action.yml` owns both: the version is read from it, and a test holds the options
//! equal. A machine without that version has not looked (exit 6); nothing is downloaded.
//!
//! CI also searches the whole tree. A push does not: what is new stands in its commits.

use crate::ci_tool::{Ran, ToolCall};
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The action that names the version and the settings.
pub const ACTION: &str = ".gitea/actions/gitleaks/action.yml";
/// The options of each search, as the action has them.
pub const OPTIONS: &[&str] = &[
    "--config",
    ".gitleaks.toml",
    "--redact=100",
    "--no-banner",
    "--exit-code",
    "1",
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
            commit: text(r, "Commit").chars().take(10).collect(),
        })
        .collect())
}

/// What one search came to. gitleaks ends with 0 when it found nothing and with 1 when it did; anything else, or an end that its report
/// does not match, has not looked.
pub fn judge(ran: &Result<Ran, String>, report: Option<&str>) -> Result<Vec<Found>, String> {
    if let Some(why) = crate::ci_tool::probe_failure("gitleaks", ran) {
        let found = report.and_then(|r| parse(r).ok()).unwrap_or_default();
        return if found.is_empty() { Err(why) } else { Ok(found) };
    }
    match report.map(parse) {
        Some(Ok(found)) if found.is_empty() => Ok(found),
        _ => Err("gitleaks ended well without an empty report".into()),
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

/// Searches the commits of `range` (`<base>..<tip>`).
pub fn search(root: &Path, range: &str, env: &HashMap<String, String>) -> Result<Vec<Found>, String> {
    let action = std::fs::read_to_string(root.join(ACTION)).map_err(|e| format!("{ACTION} could not be read: {e}"))?;
    let version = pinned(&action).ok_or_else(|| format!("{ACTION} names no VERSION="))?;
    let mut log = Vec::new();
    let tool = program(root, version, env, &mut log)?;
    let dir = tempfile::tempdir().map_err(|e| format!("no folder for the report: {e}"))?;
    let report = dir.path().join("report.json");
    let ran = ToolCall::new(tool)
        .args(["git", "."])
        .args(OPTIONS.iter().copied())
        .args([
            "-r".to_string(),
            report.to_string_lossy().into_owned(),
            format!("--log-opts={range}"),
        ])
        .cwd(root)
        .run(env, &mut log);
    judge(&ran, std::fs::read_to_string(&report).ok().as_deref())
}

/// `./dev check secrets --range <base>..<tip>`.
pub fn command(root: Option<PathBuf>, range: &str) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let env: HashMap<String, String> = paddock_env::vars().collect();
    let found = search(&root, range, &env).map_err(|why| {
        CliError::new(
            Exit::NotMeasured,
            format!("::error::check secrets: not measured: {why}. Next: put the gitleaks release that {ACTION} pins there (check its SHA-256); it is never downloaded here"),
        )
    })?;
    let rows: Vec<Value> = found
        .iter()
        .map(|f| json!({ "file": f.file, "line": f.line, "rule": f.rule, "commit": f.commit }))
        .collect();
    let json = json!({ "range": range, "found": rows });
    if found.is_empty() {
        return Ok(Report::new(json, format!("gitleaks: nothing in the commits {range}")));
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

    /// The positive control on the real program: a value in a commit is found even after a later commit removes it, and the range
    /// without it is clean. The value is built from parts, so this file holds nothing that looks like one.
    #[test]
    fn the_pinned_gitleaks_finds_a_value_in_the_commits_of_a_range() {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let env: HashMap<String, String> = paddock_env::vars().collect();
        let action = std::fs::read_to_string(real.join(ACTION)).unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| crate::worktree::git::git_at(root).text(args).unwrap().trim().to_string();
        git(&["init", "-q"]);
        let commit = |file: &str, text: &str| {
            std::fs::write(root.join(file), text).unwrap();
            git(&["add", "-A"]);
            git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--no-verify",
                "-m",
                file,
            ]);
            git(&["rev-parse", "HEAD"])
        };
        std::fs::create_dir_all(root.join(ACTION).parent().unwrap()).unwrap();
        std::fs::write(root.join(".gitleaks.toml"), "[extend]\nuseDefault = true\n").unwrap();
        let start = commit(ACTION, &action);
        let version = pinned(&action).unwrap();
        // The kept program of this repository, told to the search in the temp repository, which has no dev-targets folder of its own.
        let mut env_there = env.clone();
        let get = |k: &str| env.get(k).cloned();
        if let Ok(dt) = crate::places::dev_targets(&real, &get) {
            env_there.insert(crate::places::DEV_TARGETS_ENV.into(), dt.display().to_string());
        }
        if let Err(why) = program(root, version, &env_there, &mut Vec::new()) {
            paddock_testkit::not_measured!(&why);
        }
        let clean = commit("a.txt", "nothing here\n");
        let added = commit("token.txt", &format!("token = \"{}{}\"\n", "glpat", "-abcdefghijklmnopqrst"));
        std::fs::remove_file(root.join("token.txt")).unwrap();
        let removed = commit("b.txt", "gone again\n");
        assert_eq!(search(root, &format!("{start}..{clean}"), &env_there), Ok(vec![]));
        let found = search(root, &format!("{start}..{removed}"), &env_there).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].file.as_str(), found[0].rule.as_str()), ("token.txt", "gitlab-pat"));
        assert!(added.starts_with(&found[0].commit), "{found:?} {added}");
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

    /// The push searches with the version and the options of CI's action.
    #[test]
    fn the_version_and_the_options_are_those_of_ci() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let action = std::fs::read_to_string(root.join(ACTION)).unwrap();
        assert!(pinned(&action).unwrap().split('.').count() == 3);
        let line = format!("gitleaks\" \"$@\" {} -r ", OPTIONS.join(" "));
        assert!(action.contains(&line), "{line}");
        assert!(action.contains("scan history git . --log-opts="), "the form of the search");
        assert_eq!(pinned("x\n"), None);
    }
}
