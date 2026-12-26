//! `run rules status`: which command rules hold here, and whether what sees to them is in place. For a person and for the live check after the
//! rules were switched on.

use super::copy::{self, Checkout, InForce};
use crate::front::coverage::has_front;
use crate::front::judge::AGENT_VAR;
use crate::front::{install, settings};
use paddock_proc::{Limits, Output, run_bounded};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The first Claude Code whose hooks refuse all that they must: 2.1.295 takes a hook that fails for a refusal (`onFailure`,
/// <https://code.claude.com/docs/en/hooks>), 2.1.314 asks them about its `Monitor` tool too. The README names it, and a test compares.
const HOOKS_BLOCK: [u32; 3] = [2, 1, 314];

/// The tools whose front judges a command. Not git: its front costs too much, so its rules hold in the hook and at the push. Not ng: it has
/// no front unless somebody names it, and what it starts goes through `node`.
const JUDGED: &[&str] = &["cargo", "npm", "npx", "node", "playwright", "rustup"];

/// What nobody sees.
const GAPS: &[&str] = &[
    "`git push --no-verify` in a script, except where the server protects the branch",
    "`git reset --hard`, `git clean` and `git stash` in the main checkout, started by a script",
    "`docker`, `pkill` and `killall` started by a script",
    "a program called by its full path, and what a login shell (`bash -l`) starts",
    "the shell and file tools of an MCP server",
];

/// Stands in a line where nobody knows which checkout to name.
pub(crate) const A_CHECKOUT: &str = "<a checkout of the project>";

/// What all is compared with. Nothing is fetched for it, so the text says so.
const MAIN: &str = "origin's default branch (as fetched last)";

/// The next step for each kind of fault, so that none leads in a circle.
pub struct Ways {
    /// The line that puts back what is missing or damaged, also without a network. It installs what its checkout holds, which can be old.
    pub repair: String,
    /// How the newest of the default branch gets there, where all works and is old: a sentence, for something may have to be done before.
    pub renew: String,
}

/// How something that is installed stands to the default branch of `origin`, as it was fetched last.
#[derive(Debug, PartialEq, Eq)]
pub enum Age {
    /// It is what stands there.
    Newest,
    /// It works and is not that, and how they differ.
    Other(String),
    /// It is missing, damaged or half put in place.
    Broken(String),
    /// Why nobody can say.
    Unknown(String),
}

impl Age {
    /// One line about `what`; and whether it is as it should be.
    pub fn line(&self, what: &str, ways: &Ways) -> (String, bool) {
        let Ways { repair, renew } = ways;
        match self {
            Age::Newest => (format!("{what}: as on {MAIN}"), true),
            Age::Other(is) => (format!("{what}: NOT as on {MAIN}: {is}. {renew}"), false),
            Age::Broken(why) => (
                format!("{what}: NOT as on {MAIN}: {why}. Next, in a normal terminal: `{repair}`"),
                false,
            ),
            Age::Unknown(why) => (
                format!("{what}: whether it is as on {MAIN} is not known: {why}. {renew}"),
                false,
            ),
        }
    }
}

/// What was found.
struct Status {
    /// This shell was started by a coding agent.
    agent: bool,
    /// Each tool that is on this machine, with whether its front stands first on `PATH`.
    fronts: Vec<(&'static str, Result<bool, String>)>,
    /// The rules in force, or why there are none.
    copy: Result<InForce, String>,
    /// Whether they are the newest.
    rules: Age,
    /// The commit that the installed program is from, where that is known, and whether it is the newest.
    program: (Option<String>, Age),
    /// The settings file that calls the hook, or why none does.
    hook: Result<PathBuf, String>,
    /// The version of Claude Code, or why it is not known.
    claude: Result<[u32; 3], String>,
}

impl Status {
    /// For a person; and whether everything is in place.
    fn text(&self, ways: &Ways) -> (Vec<String>, bool) {
        let repair = &ways.repair;
        let mut out = vec![if self.agent {
            format!(
                "this shell: started by a coding agent ({AGENT_VAR} is set), so the rules hold in it"
            )
        } else {
            format!(
                "this shell: a person's ({AGENT_VAR} is not set), so no front refuses anything in it"
            )
        }];
        let of = |front: bool| {
            let names = self.fronts.iter().filter(|f| f.1 == Ok(front)).map(|f| f.0);
            names.collect::<Vec<_>>().join(", ")
        };
        let (judged, bare) = (of(true), of(false));
        if !judged.is_empty() {
            out.push(format!("judged also when a script starts them: {judged}"));
        }
        if !bare.is_empty() {
            out.push(format!(
                "NOT judged when a script starts them: {bare}. Next: put the folder of the fronts first on PATH, in the last line of the shell's start file; a tool that has no front there yet gets one with `run front install <that folder> <tool>`"
            ));
        }
        let mut told = true;
        for (tool, front) in &self.fronts {
            if let Err(why) = front {
                told = false;
                out.push(format!(
                    "whether {tool} is judged when a script starts it is not known: {why}"
                ));
            }
        }
        out.push(match &self.copy {
            Ok(now) => format!("rules in force: {}, from commit {}", now.rules.len(), now.commit),
            Err(why) => format!(
                "rules in force: NONE: {why}. The hook refuses every call, the fronts let every command run. Next, in a normal terminal: `{repair}`"
            ),
        });
        let (from, age) = &self.program;
        let from = from.as_ref().map(|c| format!(" from commit {c}"));
        let what = format!("the installed program{}", from.unwrap_or_default());
        let (program, newest) = age.line(&what, ways);
        out.push(program);
        let (rules, new) = self.rules.line("the rules", ways);
        out.extend(self.copy.is_ok().then_some(rules));
        out.push(match &self.hook {
            Ok(file) => format!("the hook is called by {}", file.display()),
            Err(why) => format!(
                "the hook is NOT called: {why}. So these rules judge no shell line and no file change, only what the fronts stand before. Next: put the hook into the settings (the README of `run` has the entry)"
            ),
        });
        let [a, b, c] = HOOKS_BLOCK;
        let claude = match &self.claude {
            Ok(v @ [x, y, z]) if *v >= HOOKS_BLOCK => {
                out.push(format!(
                    "Claude Code {x}.{y}.{z} asks the hook about every shell line and refuses a call when it fails"
                ));
                true
            }
            Ok([x, y, z]) => {
                out.push(format!(
                    "Claude Code {x}.{y}.{z} is too old: some calls get past the hook. Next: update it to {a}.{b}.{c} or later"
                ));
                false
            }
            Err(why) => {
                out.push(format!(
                    "whether Claude Code is {a}.{b}.{c} or later is not known: {}. With an older one some calls get past the hook",
                    why.trim_end_matches('.')
                ));
                false
            }
        };
        out.push("not seen by anybody:".into());
        out.extend(GAPS.iter().map(|gap| format!("  {gap}")));
        let whole = claude && told && bare.is_empty() && self.copy.is_ok() && newest && new;
        (out, whole && self.hook.is_ok())
    }
}

/// The version in what `claude --version` says: `2.1.295 (Claude Code)`.
fn version(said: &str) -> Option<[u32; 3]> {
    let mut parts = said.split_whitespace().next()?.splitn(3, '.');
    let mut next = || parts.next()?.parse().ok();
    Some([next()?, next()?, next()?])
}

/// The version of the Claude Code that is first on `PATH`.
fn claude() -> Result<[u32; 3], String> {
    let mut cmd = paddock_proc::command("claude");
    cmd.arg("--version");
    let out = run_bounded(cmd, Limits::hang_guarded()).map_err(|e| format!("`claude`: {e}"))?;
    version_said(&out)
}

/// The version in `out`, the answer of `claude --version`.
fn version_said(out: &Output) -> Result<[u32; 3], String> {
    let said = out.stdout().text();
    let said = said.map_err(|cut| format!("`claude --version`: {cut}"))?;
    version(&said).ok_or_else(|| "`claude --version` says no version".into())
}

/// The rules in force for the folder `dir`.
fn in_force(dir: &Path) -> Result<InForce, String> {
    let here = Checkout::of(dir)?.ok_or("this folder is in no git checkout")?;
    copy::read(&here.copy())?.ok_or_else(|| format!("{} is not there", here.copy().display()))
}

/// What git says about the repository of `dir`.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = paddock_proc::command("git");
    cmd.arg("-C").arg(dir).args(args);
    let out = run_bounded(cmd, Limits::hang_guarded()).map_err(|e| e.to_string())?;
    match out.success() {
        true => match out.stdout().text() {
            Ok(text) => Ok(text.trim().to_string()),
            Err(cut) => Err(cut.to_string()),
        },
        false => Err(format!(
            "git {}: {}",
            args.join(" "),
            out.stderr().shown().trim()
        )),
    }
}

/// How the copy in force for `dir` stands to the rules on the default branch: by what they say, for most commits change no rule.
fn age_of_rules(dir: &Path) -> Age {
    // Without its first line, which names the commit.
    let body = |text: &str| text.split_once('\n').map(|(_, rest)| rest.to_string());
    let there = Checkout::of(dir).and_then(|here| {
        let file = here.ok_or("this folder is in no git checkout")?.copy();
        std::fs::read_to_string(file).map_err(|e| e.to_string())
    });
    match (there, copy::next(dir)) {
        (Ok(there), Ok(next)) if body(&there) == body(next.text()) => Age::Newest,
        (Ok(_), Ok(_)) => Age::Other("other rules stand there now".into()),
        (Err(why), _) | (_, Err(why)) => Age::Unknown(why),
    }
}

/// The commit of the program installed in `front`, and how that stands to the default branch of the repository of `dir`.
fn age_of_program(front: Option<&Path>, dir: &Path) -> (Option<String>, Age) {
    let broken = |why: String| (None, Age::Broken(why));
    let Some(front) = front else {
        return broken("none is installed".into());
    };
    let run = front.join(format!("run{}", std::env::consts::EXE_SUFFIX));
    let run = paddock_env::winpath::real_or_given(&run);
    let cut =
        "the last install did not come to its end, so program and rules may not belong together";
    let seen = crate::front::is_installed(front).map_err(|e| e.to_string());
    let left = match seen.and_then(|_| settings::left(front)) {
        Ok(Some(left)) => left,
        Ok(None) => return broken(cut.into()),
        Err(why) => return (None, Age::Unknown(why)),
    };
    match install::is_the_copy(front, &left.program, &run) {
        Ok(true) => {}
        Ok(false) => return broken(cut.into()),
        Err(e) => return (None, Age::Unknown(format!("{}: {e}", run.display()))),
    }
    let age = age_of(left.commit.as_deref(), dir);
    (left.commit, age)
}

/// How a program built from the commit `from` stands to the default branch of the repository of `dir`.
pub fn age_of(from: Option<&str>, dir: &Path) -> Age {
    let Some(from) = from else {
        return Age::Unknown("no commit was written down that it was built from".into());
    };
    let main = "refs/remotes/origin/HEAD";
    let count = |range: String| git(dir, &["rev-list", "--count", &range]);
    let (behind, ahead) = (
        count(format!("{from}..{main}")),
        count(format!("{main}..{from}")),
    );
    match (behind.as_deref(), ahead.as_deref()) {
        (Ok("0"), Ok("0")) => Age::Newest,
        (Ok(n), Ok("0")) => Age::Other(format!("commits since then: {n}")),
        (Ok(_), Ok(_)) => Age::Other("that commit is not on it".into()),
        (Err(why), _) | (_, Err(why)) => Age::Unknown(why.clone()),
    }
}

/// The first of the settings `files` that calls the hook before a shell command and lets nothing through when it fails.
fn hook_of(files: &[PathBuf]) -> Result<PathBuf, String> {
    let (mut said, mut there) = (Vec::new(), Vec::new());
    for file in files {
        let name = file.display();
        let text = match std::fs::read(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                said.push(format!("{name} is not there"));
                continue;
            }
            Err(e) => return Err(format!("{name} cannot be read, so it is not known: {e}")),
        };
        let all: Value = serde_json::from_slice(&text)
            .map_err(|e| format!("{name} is not understood, so it is not known: {e}"))?;
        if all["disableAllHooks"] == true {
            return Err(format!("{name} switches all hooks off"));
        }
        there.push((file, all));
    }
    // Only now: that switch counts in each of the files, wherever the entry stands.
    for (file, all) in there {
        let name = file.display();
        let entries = all["hooks"]["PreToolUse"].as_array().into_iter().flatten();
        let shell = entries.filter(|e| {
            let matcher = e["matcher"].as_str().unwrap_or("*");
            matcher.split('|').any(|m| ["Bash", "*", ""].contains(&m))
        });
        let ours = |h: &&Value| {
            let line = h["command"].as_str();
            line.is_some_and(|line| line.contains("hook pre-tool-use"))
        };
        let mut hooks = shell.flat_map(|e| e["hooks"].as_array().into_iter().flatten());
        match hooks.find(ours) {
            Some(hook) if hook["onFailure"] == "block" => return Ok(file.clone()),
            Some(_) => {
                return Err(format!(
                    "{name} calls it, and lets a call run when it fails (no `\"onFailure\": \"block\"`)"
                ));
            }
            None => said.push(format!("{name} does not call it")),
        }
    }
    Err(said.join(", "))
}

/// What holds in the folder and shell of this process. `front` is the folder that the program is installed in, `ways` the next steps for the
/// repository of a checkout. And whether all of it is in place.
pub fn here(front: Option<&Path>, ways: &dyn Fn(&Path) -> Ways) -> (Vec<String>, bool) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let get = crate::boot::env_get;
    let dir = crate::boot::here();
    // conformance: dropped-error — `in_force` below asks the same and says why it cannot tell
    let root = Checkout::of(&dir).ok().flatten().map(|here| here.root);
    let root = root.unwrap_or_else(|| A_CHECKOUT.into());
    // Claude Code reads the settings of the session's project, and the user's own.
    let project = get("CLAUDE_PROJECT_DIR").map_or_else(|| root.clone(), PathBuf::from);
    let home = get("HOME").or_else(|| get("USERPROFILE"));
    let mut files = vec![
        project.join(".claude/settings.json"),
        project.join(".claude/settings.local.json"),
    ];
    files.extend(home.map(|home| Path::new(&home).join(".claude/settings.json")));
    let status = Status {
        agent: get(AGENT_VAR).is_some(),
        fronts: fronts(&path),
        copy: in_force(&dir),
        rules: age_of_rules(&dir),
        program: age_of_program(front, &dir),
        hook: hook_of(&files),
        claude: claude(),
    };
    status.text(&ways(&root))
}

fn fronts(path: &OsStr) -> Vec<(&'static str, Result<bool, String>)> {
    let known = JUDGED
        .iter()
        .filter_map(|t| Some((*t, has_front(path, t)?)));
    known.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::file::Rules;

    fn status() -> Status {
        let rules =
            Rules::parse("[[rule]]\nid='no-plain-cargo-test'\nkind='built-in'\ninstead='x'\n");
        Status {
            agent: true,
            fronts: vec![("cargo", Ok(true))],
            copy: Ok(InForce {
                rules: rules.unwrap(),
                commit: "abc".into(),
            }),
            rules: Age::Newest,
            program: (Some("def".into()), Age::Newest),
            hook: Ok("s.json".into()),
            claude: Ok(HOOKS_BLOCK),
        }
    }

    fn ways() -> Ways {
        let (repair, renew) = ("run front install x".into(), "Next: fetch.".into());
        Ways { repair, renew }
    }

    /// Each fault alone: it is said with its next step, and all is not in place.
    #[test]
    fn whatever_is_missing_is_said_and_makes_it_not_whole() {
        let (said, whole) = status().text(&ways());
        let said = said.join("\n");
        assert!(whole, "{said}");
        for part in [
            "also when a script starts them: cargo",
            "1, from commit abc",
            "is set",
            "--no-verify",
            "called by s.json",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        let faults: [(Status, &str); 11] = [
            (
                Status {
                    fronts: vec![("cargo", Ok(true)), ("npm", Ok(false))],
                    ..status()
                },
                "NOT judged when a script starts them: npm",
            ),
            (
                Status {
                    fronts: vec![("cargo", Ok(true)), ("npm", Err("no right".into()))],
                    ..status()
                },
                "whether npm is judged when a script starts it is not known: no right",
            ),
            (
                Status {
                    copy: Err("it is damaged".into()),
                    ..status()
                },
                "NONE: it is damaged. The hook refuses every call, the fronts let every command run. Next, in a normal terminal: `run front install x`",
            ),
            (
                Status {
                    rules: Age::Other("others now".into()),
                    ..status()
                },
                "the rules: NOT as on origin's default branch (as fetched last): others now. Next: fetch.",
            ),
            (
                Status {
                    rules: Age::Unknown("no git".into()),
                    ..status()
                },
                "is not known: no git. Next: fetch.",
            ),
            (
                Status {
                    program: (Some("def".into()), Age::Other("3 more".into())),
                    ..status()
                },
                "the installed program from commit def: NOT as on origin's default branch (as fetched last): 3 more. Next: fetch.",
            ),
            (
                Status {
                    program: (None, Age::Broken("cut".into())),
                    ..status()
                },
                "the installed program: NOT as on origin's default branch (as fetched last): cut. Next, in a normal terminal: `run front install x`",
            ),
            (
                Status {
                    program: (None, Age::Unknown("no commit".into())),
                    ..status()
                },
                "is not known: no commit",
            ),
            (
                Status {
                    hook: Err("s.json does not call it".into()),
                    ..status()
                },
                "the hook is NOT called: s.json does not call it",
            ),
            (
                Status {
                    claude: Ok([2, 1, 313]),
                    ..status()
                },
                "Claude Code 2.1.313 is too old",
            ),
            (
                Status {
                    claude: Err("`claude`: not found. Check the PATH.".into()),
                    ..status()
                },
                "is not known: `claude`: not found. Check the PATH. With an older one",
            ),
        ];
        for (status, part) in faults {
            let (said, whole) = status.text(&ways());
            assert!(!whole && said.join("\n").contains(part), "{part}: {said:?}");
        }
    }

    /// The settings are another program's: a hook that stands there in another way than it must is said, and what cannot be read is not "no".
    #[test]
    fn the_hook_is_looked_for_in_the_settings() {
        let t = tempfile::tempdir().unwrap();
        let (one, two) = (t.path().join("one.json"), t.path().join("two.json"));
        let files = [one.clone(), two.clone()];
        let entry = |matcher: &str, more: &str| {
            format!(
                r#"{{"hooks":{{"PreToolUse":[{{"matcher":"{matcher}","hooks":[{{"type":"command","command":"x hook pre-tool-use"{more}}}]}}]}}}}"#
            )
        };
        let block = r#","onFailure":"block""#;
        assert!(hook_of(&files).unwrap_err().contains("is not there"));
        std::fs::write(&one, "{}").unwrap();
        std::fs::write(&two, entry("Bash|Monitor|Write", block)).unwrap();
        assert_eq!(hook_of(&files), Ok(two.clone()));
        for (text, part) in [
            (entry("Bash", ""), "lets a call run when it fails"),
            (entry("Write", block), "does not call it"),
            (
                r#"{"disableAllHooks":true}"#.into(),
                "switches all hooks off",
            ),
            ("{ // a comment".into(), "so it is not known"),
        ] {
            std::fs::write(&two, &text).unwrap();
            let why = hook_of(&files).unwrap_err();
            assert!(why.contains(part), "{text}: {why}");
        }
        // The switch for all hooks counts in whichever file it stands, also behind the one with the entry.
        std::fs::write(&one, entry("Bash", block)).unwrap();
        for (text, part) in [
            (
                r#"{"disableAllHooks":true}"#,
                "two.json switches all hooks off",
            ),
            ("{", "so it is not known"),
        ] {
            std::fs::write(&two, text).unwrap();
            assert!(
                hook_of(&files).is_err_and(|why| why.contains(part)),
                "{text}"
            );
        }
    }

    /// An install without names puts all in place, but for a playwright that is there as a program of its own.
    #[test]
    fn the_usual_install_leaves_no_usual_tool_unjudged() {
        let usual = crate::front::install::DEFAULT_NAMES;
        let more: Vec<_> = JUDGED.iter().filter(|t| !usual.contains(t)).collect();
        assert_eq!(more, [&"playwright"]);
    }

    #[test]
    fn what_git_says_only_in_part_is_an_error() {
        let t = paddock_testkit::tempdir();
        let run = |args: &[&str]| {
            let mut cmd = paddock_testkit::TestCommand::new("git");
            let out = cmd.arg("-C").arg(t.path()).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        run(&["init", "-q"]);
        let big = "x".repeat(paddock_proc::DEFAULT_MAX_OUTPUT + 1);
        std::fs::write(t.path().join("big"), big).unwrap();
        run(&["add", "big"]);
        assert_eq!(git(t.path(), &["ls-files"]), Ok("big".into()));
        let why = git(t.path(), &["show", ":big"]).unwrap_err();
        assert!(why.contains("git printed more than"), "{why}");
    }

    /// `2.1.31` could be the start of `2.1.314`.
    #[test]
    fn a_version_that_came_only_in_part_is_not_known() {
        use paddock_proc::Outcome::Exited;
        let said = |text| Output::fake(Exited(Default::default()), text, "");
        assert_eq!(version_said(&said("2.1.314")), Ok([2, 1, 314]));
        let why = version_said(&said("2.1.31").cut_stdout()).unwrap_err();
        assert!(why.contains("could not be read to its end"), "{why}");
    }

    #[test]
    fn a_version_is_compared_by_its_numbers() {
        assert_eq!(version("2.1.314 (Claude Code)\n"), Some(HOOKS_BLOCK));
        let named = "This entry in the settings of Claude Code (2.1.314 or newer)";
        assert!(include_str!("../../README.md").contains(named));
        assert!(version("2.1.1000 (Claude Code)").unwrap() > HOOKS_BLOCK);
        assert!(version("2.1.99").unwrap() < HOOKS_BLOCK);
        for bad in ["", "2.1", "2.1.x", "no version"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }
}
