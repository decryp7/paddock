use crate::cmd::{Flow, Io};
use crate::next::switch::{FILE, ON, Stands, Whole, read};
use crate::worktree::git::{Repo, canonical};
use paddock_cli::CliError;
use std::collections::HashMap;
use std::path::Path;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Print the settings of Claude Code with the watcher switched on, or with `--without` switched off. Only for a person in a terminal.
///
/// It prints the whole new content of .claude/settings.local.json: everything that stands there now, and three entries that call `./dev next hook`.
/// It writes no file. Type this in the main checkout to use what it prints; only then is the watcher switched on:
///
///   (umask 077; rm -f .claude/new.json; ./dev next settings > .claude/new.json) && mv .claude/new.json .claude/settings.local.json
///
/// The same line with `settings --without` takes the three entries out again and nothing else. A damaged file stops it, and nothing changes.
#[derive(clap::Args)]
#[command(verbatim_doc_comment)]
pub(crate) struct Args {
    /// Take the entries of the watcher out.
    #[arg(long)]
    without: bool,
}

/// Claude Code sets the first for what an agent starts and the second for every program of a session.
const AGENT: [&str; 2] = ["CLAUDECODE", "CLAUDE_PID"];

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let made = std::env::current_dir()
        .map_err(|e| CliError::failure(format!("The current folder can't be read: {e}.")))
        .and_then(|here| new(&here, args.without, &env));
    match made {
        Err(e) => Flow::Report(Err(e)),
        Ok((all, said)) => match write!(io.out, "{}", all.text()).and_then(|()| io.out.flush()) {
            Ok(()) => {
                eprintln!("{said}");
                Flow::Exit(0)
            }
            Err(e) => Flow::Report(Err(CliError::failure(format!("The settings can't be printed: {e}.")))),
        },
    }
}

/// The new content for the main checkout `here`, and what is new in it.
fn new(here: &Path, without: bool, env: &HashMap<String, String>) -> Result<(Whole, String), CliError> {
    if AGENT.iter().any(|name| env.contains_key(*name)) {
        return Err(
            CliError::failure("These settings are a person's: they decide what may wake a session, so no agent changes them.").with_hint(
                format!("Ask the person to type this in a terminal of their own, in the main checkout: {ON}"),
            ),
        );
    }
    let repo = Repo::discover(here).map_err(|e| CliError::failure(e.to_string()))?;
    if canonical(here) != canonical(&repo.primary) {
        return Err(
            CliError::failure("Only a window in the main checkout is watched, and this is another folder.")
                .with_hint(format!("Go to {} and type the line again.", repo.primary.display())),
        );
    }
    let stop = |why: String| {
        CliError::failure(format!("{why}. It stays as it is."))
            .with_hint("Repair that file by hand, or let Claude Code show what is wrong: /doctor.")
    };
    let old = read(&here.join(FILE)).map_err(stop)?;
    let before = old.as_ref().map_or(Stands::Nothing, Whole::stands);
    if without {
        // says-none: the file is not there, or it was read whole.
        let old = old.filter(|_| before != Stands::Nothing).ok_or_else(|| {
            CliError::failure(format!("{FILE} has no entry of the watcher, so there is nothing to take out."))
                .with_hint("Look at the watcher with `./dev next`.")
        })?;
        let all = old.without().map_err(|why| stop(format!("{FILE}: {why}")))?;
        return Ok((all, format!("Taken out: what calls `./dev next hook`. All else in {FILE} stays.")));
    }
    let all = old
        .unwrap_or_else(Whole::empty)
        .with()
        .map_err(|why| stop(format!("{FILE}: {why}")))?;
    let mut said = match before {
        Stands::All => format!("The watcher stands in {FILE} already, so all stays as it is."),
        Stands::Older => format!("Renewed: the entries for the watcher. All else in {FILE} stays."),
        Stands::Nothing => format!("New: three entries for the watcher (Stop, StopFailure, Interrupt). All else in {FILE} stays."),
    };
    if all.all_off() {
        said.push_str(" But `disableAllHooks` there switches every hook off, those of the watcher too.");
    }
    Ok((all, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_checkout() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let made = crate::git_env::git().args(["init", "-q"]).arg(dir.path()).status().unwrap();
        assert!(made.success());
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        dir
    }

    /// The words and the next step of a refusal.
    fn refused(made: Result<(Whole, String), CliError>) -> String {
        made.unwrap_err().text()
    }

    #[test]
    fn only_a_person_in_the_main_checkout_gets_them() {
        let dir = main_checkout();
        let person = HashMap::new();
        for name in AGENT {
            let said = refused(new(dir.path(), false, &HashMap::from([(name.to_string(), "1".to_string())])));
            assert!(said.contains("a person's") && said.contains(ON), "{said}");
        }
        let said = refused(new(&dir.path().join(".claude"), false, &person));
        // As a person types it, on Windows too.
        let main = paddock_env::winpath::real(dir.path()).unwrap();
        assert!(
            said.contains("another folder") && said.contains(&format!("Go to {} and", main.display())),
            "{said}"
        );
        // The same folder may be written in many ways.
        let mut ways = vec![main.clone(), dir.path().to_path_buf(), dir.path().join(".claude/..")];
        if cfg!(windows) {
            ways.push(main.display().to_string().replace('\\', "/").to_uppercase().into());
        }
        for way in ways {
            let (all, said) = new(&way, false, &person).unwrap();
            assert!(
                all.stands() == Stands::All && said.starts_with("New: three entries"),
                "{way:?}: {said}"
            );
        }
    }

    /// Each row: what stands in the file, whether it is switched off, and what is said.
    #[test]
    fn it_says_what_is_new() {
        let dir = main_checkout();
        let file = dir.path().join(FILE);
        let person = HashMap::new();
        let on = Whole::empty().with().unwrap().text();
        let rows = [
            (on.clone(), false, Ok("already")),
            (on.replace("93:", "94:"), false, Ok("Renewed")),
            (r#"{"disableAllHooks": true}"#.into(), false, Ok("switches every hook off")),
            (on, true, Ok("Taken out")),
            ("{}".into(), true, Err("nothing to take out")),
            ("".into(), false, Err("damaged at line 1")),
            (r#"{"env": {"T": "s3cret"}, }"#.into(), false, Err("It stays as it is")),
            (
                r#"{"hooks": {"Stop": "s3cret"}}"#.into(),
                false,
                Err("`hooks.Stop` has another form"),
            ),
        ];
        for (text, without, expected) in rows {
            std::fs::write(&file, &text).unwrap();
            let made = new(dir.path(), without, &person);
            match expected {
                Ok(words) => assert!(made.as_ref().is_ok_and(|(_, said)| said.contains(words)), "{text}: {made:?}"),
                Err(words) => {
                    let said = refused(made);
                    assert!(said.contains(words) && !said.contains("s3cret"), "{text}: {said}");
                }
            }
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "the file itself stays");
        }
        std::fs::remove_file(&file).unwrap();
        assert!(refused(new(dir.path(), true, &person)).contains("nothing to take out"));
    }
}
