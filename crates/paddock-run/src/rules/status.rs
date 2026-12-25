//! `run rules status`: which command rules hold here, and whether what sees to them is in place. For a person and for the live check after the
//! rules were switched on.

use super::copy::{self, Checkout, InForce};
use crate::front::coverage::has_front;
use crate::front::judge::AGENT_VAR;
use paddock_proc::{Limits, run_bounded};
use std::ffi::OsStr;
use std::path::Path;

/// The first Claude Code that takes a hook which fails for a refusal (`onFailure`, <https://code.claude.com/docs/en/hooks>).
const HOOKS_BLOCK: [u32; 3] = [2, 1, 295];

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

/// What was found.
struct Status {
    /// This shell was started by a coding agent.
    agent: bool,
    /// Each tool that is on this machine, with whether its front stands first on `PATH`.
    fronts: Vec<(&'static str, bool)>,
    /// The rules in force, or why there are none.
    copy: Result<InForce, String>,
    /// The version of Claude Code, or why it is not known.
    claude: Result<[u32; 3], String>,
}

impl Status {
    /// For a person; and whether everything is in place.
    fn text(&self, repair: &str) -> (Vec<String>, bool) {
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
            let names = self.fronts.iter().filter(|f| f.1 == front).map(|f| f.0);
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
        out.push(match &self.copy {
            Ok(now) => format!("rules in force: {}, from commit {}", now.rules.len(), now.commit),
            Err(why) => format!(
                "rules in force: NONE: {why}. The hook refuses every call, the fronts let every command run. Next, in a normal terminal: `{repair} <checkout>`"
            ),
        });
        let [a, b, c] = HOOKS_BLOCK;
        let claude = match &self.claude {
            Ok(v @ [x, y, z]) if *v >= HOOKS_BLOCK => {
                out.push(format!(
                    "Claude Code {x}.{y}.{z} refuses a call when the hook fails"
                ));
                true
            }
            Ok([x, y, z]) => {
                out.push(format!(
                    "Claude Code {x}.{y}.{z} lets a call run when the hook fails. Next: update it to {a}.{b}.{c} or later"
                ));
                false
            }
            Err(why) => {
                out.push(format!(
                    "whether Claude Code is {a}.{b}.{c} or later is not known: {why}. An older one lets a call run when the hook fails"
                ));
                false
            }
        };
        out.push("not seen by anybody:".into());
        out.extend(GAPS.iter().map(|gap| format!("  {gap}")));
        (out, claude && bare.is_empty() && self.copy.is_ok())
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
    version(&out.stdout_text()).ok_or_else(|| "`claude --version` says no version".into())
}

/// The rules in force for the folder `dir`.
fn in_force(dir: &Path) -> Result<InForce, String> {
    let here = Checkout::of(dir)?.ok_or("this folder is in no git checkout")?;
    copy::read(&here.copy())?.ok_or_else(|| format!("{} is not there", here.copy().display()))
}

/// What holds in the folder and shell of this process; `repair` puts the rules of a checkout in force. And whether all of it is in place.
pub fn here(repair: &str) -> (Vec<String>, bool) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let status = Status {
        agent: crate::boot::env_get(AGENT_VAR).is_some(),
        fronts: fronts(&path),
        copy: std::env::current_dir()
            .map_err(|e| format!("this folder cannot be read: {e}"))
            .and_then(|dir| in_force(&dir)),
        claude: claude(),
    };
    status.text(repair)
}

fn fronts(path: &OsStr) -> Vec<(&'static str, bool)> {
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
            fronts: vec![("cargo", true)],
            copy: Ok(InForce {
                rules: rules.unwrap(),
                commit: "abc".into(),
            }),
            claude: Ok(HOOKS_BLOCK),
        }
    }

    /// Each fault alone: it is said with its next step, and all is not in place.
    #[test]
    fn whatever_is_missing_is_said_and_makes_it_not_whole() {
        let (said, whole) = status().text("run front install x --rules");
        let said = said.join("\n");
        assert!(whole, "{said}");
        for part in [
            "also when a script starts them: cargo",
            "1, from commit abc",
            "is set",
            "--no-verify",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        let faults: [(Status, &str); 4] = [
            (
                Status {
                    fronts: vec![("cargo", true), ("npm", false)],
                    ..status()
                },
                "NOT judged when a script starts them: npm",
            ),
            (
                Status {
                    copy: Err("it is damaged".into()),
                    ..status()
                },
                "`run front install x --rules <checkout>`",
            ),
            (
                Status {
                    claude: Ok([2, 1, 294]),
                    ..status()
                },
                "Claude Code 2.1.294 lets a call run",
            ),
            (
                Status {
                    claude: Err("`claude`: not found".into()),
                    ..status()
                },
                "is not known: `claude`: not found",
            ),
        ];
        for (status, part) in faults {
            let (said, whole) = status.text("run front install x --rules");
            assert!(!whole && said.join("\n").contains(part), "{part}: {said:?}");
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
    fn a_version_is_compared_by_its_numbers() {
        assert_eq!(version("2.1.295 (Claude Code)\n"), Some(HOOKS_BLOCK));
        assert!(version("2.1.1000 (Claude Code)").unwrap() > HOOKS_BLOCK);
        assert!(version("2.1.99").unwrap() < HOOKS_BLOCK);
        for bad in ["", "2.1", "2.1.x", "no version"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }
}
