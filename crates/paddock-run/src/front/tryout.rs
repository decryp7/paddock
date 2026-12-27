//! Whether a copy of the program works, asked before anything depends on it: it starts as a front, and it judges two calls by the rules it is
//! about to get, one that must pass and one that must be refused. A program that refuses everything, or nothing, stops here.

use super::shim::{CHECK_ARG, CHECK_SAID};
use paddock_proc::{Limits, Outcome, Output, run_bounded, run_bounded_with_input};
use std::path::{Path, PathBuf};

/// A folder of its own for the names it is called by and the rules it is asked with; it goes with this value.
struct Room(PathBuf);

impl Drop for Room {
    fn drop(&mut self) {
        paddock_proc::cleanup::remove_dir_all_warn(&self.0);
    }
}

/// Asks the program at `copy`, with the text of a copy of the command `rules` where some are to hold.
///
/// # Errors
///
/// What it did wrong.
pub fn works(copy: &Path, rules: Option<&str>) -> Result<(), String> {
    let beside = copy.parent().unwrap_or(copy);
    let room = Room(beside.join(format!(".front-check-{}", std::process::id())));
    let said = |e: std::io::Error| e.to_string();
    // The place of a copy of the rules: this folder is a repository for the time of the question.
    let devkit = room.0.join(".git/devkit");
    std::fs::create_dir_all(&devkit).map_err(said)?;
    let called = |name: &str| {
        let at = room
            .0
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        #[cfg(unix)]
        std::os::unix::fs::symlink(copy, &at)?;
        #[cfg(not(unix))]
        paddock_env::program_file::place(copy, &at)?;
        let mut cmd = paddock_proc::command(at);
        cmd.current_dir(&room.0);
        std::io::Result::Ok(cmd)
    };
    let good = |out: Output| match out.success() {
        true => match out.stdout().text() {
            Ok(text) => Ok(text.trim().to_string()),
            Err(cut) => Err(cut.to_string()),
        },
        false => Err(why_not(&out)),
    };
    let mut front = called("git").map_err(said)?;
    front.arg(CHECK_ARG);
    let out = run_bounded(front, Limits::hang_guarded()).map_err(|e| e.to_string())?;
    if good(out)? != CHECK_SAID {
        return Err("it started and did not answer".into());
    }
    let Some(rules) = rules else { return Ok(()) };
    std::fs::write(devkit.join("agent-commands.toml"), rules).map_err(said)?;
    let run = called("run").map_err(said)?;
    for (command, refused) in [("git status", false), (forbidden(rules), true)] {
        let call = serde_json::json!({"tool_name": "Bash", "cwd": room.0.to_string_lossy(), "tool_input": {"command": command}});
        let mut asked = paddock_proc::command(run.get_program());
        asked.args(["hook", "pre-tool-use"]).current_dir(&room.0);
        asked.env("CLAUDE_PROJECT_DIR", &room.0);
        let out =
            run_bounded_with_input(asked, call.to_string().into_bytes(), Limits::hang_guarded())
                .map_err(|e| e.to_string())?;
        let answer = good(out).map_err(|why| format!("asked about `{command}`, {why}"))?;
        let right = match refused {
            true => answer.contains("\"deny\""),
            false => answer.is_empty(),
        };
        if !right {
            let must = if refused { "refuse" } else { "allow" };
            return Err(format!(
                "with the new command rules it must {must} `{command}`, and it says: {answer:?}"
            ));
        }
    }
    Ok(())
}

/// Why a run of the program did not end well.
fn why_not(out: &Output) -> String {
    match (out.outcome, out.not_known()) {
        (Outcome::Exited(status), _) => format!("it ended with {status}"),
        (_, Some(why)) => format!("it was ended, and whether it hung is not known: {why}"),
        (_, None) => "it hung and was ended".into(),
    }
}

/// A line that `rules` forbid: a force push where a rule is about that, else a line that nobody can read, which is refused under any rules.
fn forbidden(rules: &str) -> &'static str {
    // Text that nobody can read is no rule file: then the second line is asked, and the program itself says what is wrong with the text.
    let file: Option<toml::Table> = rules.parse().ok();
    let ids = file.as_ref().and_then(|f| f.get("rule")?.as_array());
    let has = |id: &str| {
        ids.is_some_and(|all| {
            all.iter()
                .any(|r| r.get("id").and_then(|i| i.as_str()) == Some(id))
        })
    };
    if has("no-force-push") {
        "git push --force"
    } else {
        "echo 'not closed"
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const RULES: &str = "# In force. Written from commit abc of x\n[[rule]]\nid='no-force-push'\nkind='built-in'\ninstead='x'\n";

    /// A program that starts well and answers the hook's question with the shell lines `hook`, which find the call in `$call`.
    fn ask(hook: &str) -> Result<(), String> {
        let t = tempfile::tempdir().unwrap();
        let copy = t.path().join("front-x");
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = '{CHECK_ARG}' ] && {{ echo '{CHECK_SAID}'; exit 0; }}\ncall=$(cat)\n{hook}\n"
        );
        paddock_testkit::exe::write_program(&copy, text).unwrap();
        let said = works(&copy, Some(RULES));
        assert_eq!(
            std::fs::read_dir(t.path()).unwrap().count(),
            1,
            "the room is gone"
        );
        assert_eq!(works(&copy, None), Ok(()), "it does start");
        said
    }

    #[test]
    fn a_program_of_which_nobody_knows_whether_it_hung_is_not_said_to_have_hung() {
        let out = || Output::fake(Outcome::TimedOut, "", "");
        assert_eq!(why_not(&out()), "it hung and was ended");
        let unknown = why_not(&out().ended_unknown("nobody could look"));
        assert!(
            unknown.ends_with("whether it hung is not known: nobody could look"),
            "{unknown}"
        );
    }

    #[test]
    fn a_program_that_refuses_everything_or_nothing_or_ends_badly_is_not_taken() {
        let judges = "case $call in *--force*) echo '{\"x\":\"deny\"}' ;; esac";
        assert_eq!(ask(judges), Ok(()));
        for (hook, part) in [
            ("echo '\"deny\"'", "must allow `git status`"),
            ("exit 0", "must refuse `git push --force`"),
            ("exit 3", "asked about `git status`, it ended with"),
            // It refuses, and what it says about that is cut: a hook that reads it would see a broken answer.
            (
                "case $call in *--force*) echo '\"deny\"'; head -c 5000000 /dev/zero ;; esac",
                "asked about `git push --force`, run printed more than",
            ),
            ("kill -9 $$", "asked about `git status`, it ended with"),
        ] {
            let why = ask(hook).unwrap_err();
            assert!(why.contains(part), "{hook}: {why}");
        }
    }

    #[test]
    fn the_forbidden_line_is_one_that_the_file_forbids() {
        assert_eq!(forbidden(RULES), "git push --force");
        assert_eq!(
            forbidden(&RULES.replace("no-force-push", "x")),
            "echo 'not closed"
        );
    }
}
